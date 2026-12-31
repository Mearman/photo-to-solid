//! The helper process: it carries out one assignment and ends.

use std::cell::Cell;
use std::io::{self, BufReader};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};

use artefact_store::store::ArtefactStore;
use core_contracts::LocalFuture;
use orchestrator::host::{Answer, Message};
use orchestrator::worker::{Link, serve};
use store_native::NativeDigest;
use store_native::locks::FileLocks;

use super::Parts;
use super::meter::{MeteredDigest, MeteredStorage, Spent};
use super::wire::{FromHelper, ToHelper, receive, send};

/// How a helper ends when its orchestrator is gone.
const ORPHANED: i32 = 3;

/// The line of a boundary to the orchestrator: a queue of its answers, and a way to send.
pub(crate) struct ChannelLink<S: Fn(Message)> {
    pub(crate) send: S,
    pub(crate) answers: Receiver<Answer>,
    pub(crate) cancelled: Arc<AtomicBool>,
    /// Set once the line is closed, after which nothing is sent.
    pub(crate) closed: Cell<bool>,
}

impl<S: Fn(Message)> Link for ChannelLink<S> {
    fn send(&self, message: Message) {
        if !self.closed.get() {
            (self.send)(message);
        }
    }

    /// Blocks the boundary's own thread, which has nothing else to do.
    fn ask(&self, message: Message) -> LocalFuture<'_, Answer> {
        self.send(message);
        let answer = self.answers.recv().unwrap_or_else(|_| {
            self.closed.set(true);
            Answer::Stop
        });
        Box::pin(std::future::ready(answer))
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Runs this process as the helper that holds the lock `name`. It returns once the work is done, and ends the process itself as soon as the orchestrator's end of the pipe closes.
///
/// # Errors
/// Returns why the helper could not start or report.
pub fn run(
    locks: &FileLocks,
    name: &str,
    chunk_max: usize,
    build: impl FnOnce(Arc<AtomicU64>) -> Parts,
) -> Result<(), String> {
    let text = |error: io::Error| error.to_string();
    let mut lock = locks
        .take(name)
        .map_err(text)?
        .ok_or("another helper holds the lock")?;
    lock.sign().map_err(text)?;
    send(&mut io::stdout().lock(), &FromHelper::Ready).map_err(text)?;

    let mut input = BufReader::new(io::stdin());
    let Some(ToHelper::Assignment(assignment)) = receive(&mut input) else {
        return Err("the orchestrator is gone".to_owned());
    };
    let Some(ToHelper::Go) = receive(&mut input) else {
        return Err("the orchestrator is gone".to_owned());
    };
    let (answer, answers) = channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&cancelled);
    std::thread::spawn(move || {
        while let Some(message) = receive(&mut input) {
            match message {
                ToHelper::Cancel => seen.store(true, Ordering::SeqCst),
                // An answer that nobody waits for any more changes nothing.
                ToHelper::Answer(given) => drop(answer.send(given)),
                ToHelper::Assignment(_) | ToHelper::Go => {}
            }
        }
        // Whatever the stage is doing, it does it for nobody (`A-133`).
        std::process::exit(ORPHANED);
    });

    let parts = build(Arc::default());
    let spent = Arc::new(Spent::default());
    let reported = Arc::clone(&spent);
    let link = ChannelLink {
        send: |message| {
            // A pipe that is closed ends the process through the thread above. The time goes first, since the last message ends the attempt.
            let mut output = io::stdout().lock();
            drop(send(&mut output, &FromHelper::Exchange(reported.take())));
            drop(send(&mut output, &FromHelper::Message(message)));
        },
        answers,
        cancelled,
        closed: Cell::new(false),
    };
    pollster::block_on(async {
        let storage = std::rc::Rc::new(MeteredStorage {
            inner: std::rc::Rc::new(parts.storage.area(&assignment.area)),
            spent: Arc::clone(&spent),
        });
        let digest = std::rc::Rc::new(MeteredDigest {
            inner: NativeDigest,
            spent,
        });
        let store = ArtefactStore::open(storage, digest, chunk_max).await;
        let store = store.map_err(|error| error.to_string())?;
        serve(
            &parts.workshop,
            &assignment,
            &store,
            &link,
            parts.memory.as_ref(),
        )
        .await;
        Ok(())
    })
}
