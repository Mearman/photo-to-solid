//! The part that runs in a stage's worker.

use std::cell::Cell;
use std::rc::Rc;

use artefact_store::digest::Digest;
use artefact_store::lock::LockProvider as _;
use artefact_store::storage::StorageHost as _;
use artefact_store::store::ArtefactStore;
use core_contracts::LocalFuture;
use orchestrator::host::{Answer, Assignment, Message};
use orchestrator::worker::{Link, serve};
use serde::{Deserialize, Serialize};
use store_web::locks::WebLocks;
use store_web::reason;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{DedicatedWorkerGlobalScope, MessageEvent};

use super::queue::Queue;
use super::{Parts, life_lock};

/// What the orchestrator sends to a boundary's worker.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum ToWorker {
    /// The work, with the instance and number that name the worker's lock.
    Assignment(String, u64, Box<Assignment>),
    /// The orchestrator watches the worker's lock, so the work may start.
    Go,
    /// An answer to the message that the worker waits on.
    Answer(Answer),
}

/// What a boundary's worker sends to the orchestrator.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum FromWorker {
    /// The module is loaded and listens.
    Loaded,
    /// The worker holds its lock.
    Ready,
    /// A message of the work.
    Message(Message),
}

fn worker() -> Result<DedicatedWorkerGlobalScope, String> {
    let scope = js_sys::global().dyn_into::<DedicatedWorkerGlobalScope>();
    scope.map_err(|_| "this is no dedicated worker".to_owned())
}

fn send(scope: &DedicatedWorkerGlobalScope, message: &FromWorker) -> Result<(), String> {
    let text = serde_json::to_string(message).map_err(|error| error.to_string())?;
    scope
        .post_message(&text.into())
        .map_err(|error| reason(&error))
}

struct WebLink {
    scope: DedicatedWorkerGlobalScope,
    answers: Rc<Queue<Answer>>,
    stopped: Cell<bool>,
}

impl Link for WebLink {
    fn send(&self, message: Message) {
        // A worker whose orchestrator is gone is terminated with it, so nobody misses the message.
        drop(send(&self.scope, &FromWorker::Message(message)));
    }

    fn ask(&self, message: Message) -> LocalFuture<'_, Answer> {
        self.send(message);
        Box::pin(async move {
            let answer = self.answers.pop().await;
            self.stopped.set(answer == Answer::Stop);
            answer
        })
    }

    /// The orchestrator terminates a worker and does not ask it to stop.
    fn is_cancelled(&self) -> bool {
        self.stopped.get()
    }
}

/// Carries out the one assignment that this worker gets. The worker's script calls this once, and the orchestrator terminates the worker afterwards.
///
/// # Errors
/// Returns why the worker could not start.
pub async fn run(
    build: impl AsyncFnOnce(&Assignment) -> Result<Parts, String>,
    digest: Rc<dyn Digest>,
    chunk_max: usize,
) -> Result<(), String> {
    let scope = worker()?;
    let (orders, answers) = (Rc::new(Queue::default()), Rc::new(Queue::default()));
    let (ordered, answered) = (Rc::clone(&orders), Rc::clone(&answers));
    let listen = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
        let text = event.data().as_string().unwrap_or_default();
        match serde_json::from_str(&text) {
            Ok(ToWorker::Answer(answer)) => answered.push(answer),
            Ok(order) => ordered.push(order),
            // A message of the application's own script, which this part does not read.
            Err(_) => {}
        }
    });
    let listener = listen.into_js_value();
    scope
        .add_event_listener_with_callback("message", listener.unchecked_ref())
        .map_err(|error| reason(&error))?;
    send(&scope, &FromWorker::Loaded)?;
    let ToWorker::Assignment(instance, number, assignment) = orders.pop().await else {
        return Err("the first order is no assignment".to_owned());
    };
    let locks = WebLocks;
    let life = life_lock(&instance, number);
    let _alive = locks
        .try_acquire(&life)
        .await?
        .ok_or("another worker holds the lock")?;
    send(&scope, &FromWorker::Ready)?;
    let ToWorker::Go = orders.pop().await else {
        return Err("the second order does not start the work".to_owned());
    };
    let parts = build(&assignment).await?;
    let storage = parts.storage.open(&assignment.area).await;
    let storage = storage.map_err(|error| error.to_string())?;
    let store = ArtefactStore::open(storage, digest, chunk_max).await;
    let store = store.map_err(|error| error.to_string())?;
    let link = WebLink {
        scope,
        answers,
        stopped: Cell::new(false),
    };
    serve(
        &parts.workshop,
        &assignment,
        &store,
        &link,
        parts.memory.as_ref(),
    )
    .await;
    // The worker lives on until it is terminated, so that its end is always the orchestrator's doing or a death.
    let forever = js_sys::Promise::new(&mut |_, _| {});
    drop(wasm_bindgen_futures::JsFuture::from(forever).await);
    Ok(())
}
