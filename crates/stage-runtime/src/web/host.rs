//! The orchestrator's side of browser workers.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::digest::Digest;
use artefact_store::lock::{LockGuard, LockProvider};
use artefact_store::storage::{AreaId, StorageHost};
use core_contracts::LocalFuture;
use orchestrator::host::{Answer, Assignment, BoundaryId, Ending, Event, Host, Isolation, Message};
use store_web::locks::WebLocks;
use store_web::reason;
use store_web::storage::WebStorage;
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::{MessageEvent, Worker, WorkerGlobalScope, WorkerOptions, WorkerType};

use super::boundary::{FromWorker, ToWorker};
use super::queue::Queue;
use super::{Recorder, life_lock};

/// How one application runs its stages.
pub struct Setup {
    /// The address of the module that starts a boundary's worker. It must call [`super::boundary::run`].
    pub script: String,
    /// The storage.
    pub storage: WebStorage,
    /// The digest.
    pub digest: Rc<dyn Digest>,
    /// Whether the browser's locks may be used. A browser without any reports so by itself.
    pub locks_work: bool,
    /// The time between two ticks of the watchdog's clock in milliseconds, `watchdog_tick`.
    pub tick: u32,
    /// The log.
    pub recorder: Rc<dyn Recorder>,
}

/// What reaches the orchestrator's worker.
enum Mail {
    Event(Event),
    Loaded(BoundaryId),
    Ready(BoundaryId),
    Tick,
}

/// The time that counts.
struct Clock {
    scope: WorkerGlobalScope,
    last: Cell<f64>,
    hidden: Cell<f64>,
    hidden_since: Cell<Option<f64>>,
}

impl Clock {
    fn now(&self) -> f64 {
        self.scope
            .performance()
            .map_or(0.0, |performance| performance.now())
    }

    /// The time since the last tick without the time in the background.
    fn tick(&self) -> u64 {
        let now = self.now();
        let mut hidden = self.hidden.take();
        if let Some(since) = self.hidden_since.get() {
            hidden += now - since;
            self.hidden_since.set(Some(now));
        }
        let elapsed = now - self.last.replace(now) - hidden;
        elapsed.max(0.0) as u64
    }
}

/// Reaches a running orchestrator from the page's messages.
#[derive(Clone)]
pub struct Remote {
    mail: Rc<Queue<Mail>>,
    clock: Rc<Clock>,
}

impl Remote {
    /// Asks the running attempt to stop.
    pub fn cancel(&self) {
        self.mail.push(Mail::Event(Event::Cancel));
    }

    /// Passes on that the page was hidden or is visible again, which only the page itself is told (`A-112`).
    pub fn background(&self, hidden: bool) {
        let clock = &self.clock;
        if hidden {
            clock.hidden_since.set(Some(clock.now()));
        } else if let Some(since) = clock.hidden_since.take() {
            clock.hidden.set(clock.hidden.get() + clock.now() - since);
        }
    }
}

struct Boundary {
    worker: Worker,
}

/// A browser tab.
pub struct WebHost {
    setup: Setup,
    locks: WebLocks,
    instance: AreaId,
    _lock: Option<Box<dyn LockGuard>>,
    mail: Rc<Queue<Mail>>,
    clock: Rc<Clock>,
    boundaries: RefCell<BTreeMap<BoundaryId, Boundary>>,
    next: Cell<u64>,
}

impl WebHost {
    /// Starts an instance under a name that no live one has.
    ///
    /// # Errors
    /// Returns the browser's error.
    pub async fn new(setup: Setup) -> Result<Self, String> {
        let scope = js_sys::global().dyn_into::<WorkerGlobalScope>();
        let scope = scope.map_err(|_| "the orchestrator must run in a worker")?;
        let random = (js_sys::Math::random() * 9e15) as u64;
        let instance = AreaId::try_from(format!("instance-{random:x}"));
        let instance = instance.map_err(|error| error.to_string())?;
        let works = setup.locks_work && WebLocks::exist();
        let lock = if works {
            WebLocks.try_acquire(&instance.lock()).await?
        } else {
            None
        };
        let clock = Rc::new(Clock {
            scope: scope.clone(),
            last: Cell::new(0.0),
            hidden: Cell::new(0.0),
            hidden_since: Cell::new(None),
        });
        clock.last.set(clock.now());
        let mail = Rc::new(Queue::default());
        let ticks = Rc::clone(&mail);
        let beat = Closure::<dyn FnMut()>::new(move || ticks.push(Mail::Tick));
        let interval = i32::try_from(setup.tick).unwrap_or(i32::MAX);
        let beat = beat.into_js_value();
        scope
            .set_interval_with_callback_and_timeout_and_arguments_0(beat.unchecked_ref(), interval)
            .map_err(|error| reason(&error))?;
        Ok(Self {
            locks: WebLocks,
            instance,
            _lock: lock,
            mail,
            clock,
            boundaries: RefCell::default(),
            next: Cell::new(0),
            setup: Setup {
                locks_work: works,
                ..setup
            },
        })
    }

    /// A handle for the worker's message handler.
    #[must_use]
    pub fn remote(&self) -> Remote {
        Remote {
            mail: Rc::clone(&self.mail),
            clock: Rc::clone(&self.clock),
        }
    }

    /// Drops a request to stop that came after the attempt that it was meant for had ended. An application calls this once a call that ran the job has ended, since the request would otherwise stop the next one.
    pub fn forget_cancel(&self) {
        let stale = |mail: &Mail| matches!(mail, Mail::Event(Event::Cancel)).then_some(());
        self.mail.extract(stale);
    }

    /// Terminates the newest worker without a word to the orchestrator, as a browser does that needs its memory. Only for tests.
    pub fn lose_newest(&self) {
        if let Some((_, boundary)) = self.boundaries.borrow().last_key_value() {
            boundary.worker.terminate();
        }
    }

    async fn note(&self, line: String) {
        self.setup.recorder.note(&line).await;
    }

    fn post(worker: &Worker, order: &ToWorker) -> Result<(), String> {
        let text = serde_json::to_string(order).map_err(|error| error.to_string())?;
        worker
            .post_message(&text.into())
            .map_err(|error| reason(&error))
    }

    async fn start(&self, id: BoundaryId, assignment: &Assignment) -> Result<(), String> {
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = Worker::new_with_options(&self.setup.script, &options);
        let worker = worker.map_err(|error| reason(&error))?;
        let mail = Rc::clone(&self.mail);
        let hear = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let text = event.data().as_string().unwrap_or_default();
            match serde_json::from_str(&text) {
                Ok(FromWorker::Loaded) => mail.push(Mail::Loaded(id)),
                Ok(FromWorker::Ready) => mail.push(Mail::Ready(id)),
                Ok(FromWorker::Message(message)) => {
                    mail.push(Mail::Event(Event::Message(id, message)))
                }
                // A line of the application's own, which its script passes on.
                Err(_) => {}
            }
        });
        worker.set_onmessage(Some(hear.into_js_value().unchecked_ref()));
        // A module that does not load, or an error that nobody caught, ends the work without a message.
        let mail = Rc::clone(&self.mail);
        let fail = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            // The error is dealt with here, and would otherwise go on to the page as one of the application's own.
            event.prevent_default();
            mail.push(Mail::Event(Event::Exited(id)));
        });
        worker.set_onerror(Some(fail.into_js_value().unchecked_ref()));
        self.boundaries.borrow_mut().insert(
            id,
            Boundary {
                worker: worker.clone(),
            },
        );
        self.expect(
            id,
            &|mail| matches!(mail, Mail::Loaded(loaded) if *loaded == id),
        )
        .await?;
        let instance = self.instance.to_string();
        let order = ToWorker::Assignment(instance.clone(), id.0, Box::new(assignment.clone()));
        Self::post(&worker, &order)?;
        self.expect(
            id,
            &|mail| matches!(mail, Mail::Ready(ready) if *ready == id),
        )
        .await?;
        if self.setup.locks_work {
            let mail = Rc::clone(&self.mail);
            spawn_local(async move {
                // The lock is free once the worker is gone. An error leaves the watchdog to notice.
                if WebLocks::wait_for_release(&life_lock(&instance, id.0))
                    .await
                    .is_ok()
                {
                    mail.push(Mail::Event(Event::Exited(id)));
                }
            });
        }
        self.note(format!("boundary {} started worker", id.0)).await;
        Self::post(&worker, &ToWorker::Go)
    }

    /// Waits for a step of the start, and puts everything else back in its order.
    async fn expect(&self, id: BoundaryId, wanted: &dyn Fn(&Mail) -> bool) -> Result<(), String> {
        let mut others = Vec::new();
        let result = loop {
            let mail = self.mail.pop().await;
            if wanted(&mail) {
                break Ok(());
            }
            let died = matches!(&mail, Mail::Event(Event::Exited(exited)) if *exited == id);
            let ticks = others
                .iter()
                .filter(|mail| matches!(mail, Mail::Tick))
                .count();
            others.push(mail);
            if died || ticks > START_TICKS {
                break Err("the worker did not start".to_owned());
            }
        };
        self.mail.restore(others);
        result
    }

    async fn next_event(&self) -> Event {
        loop {
            match self.mail.pop().await {
                Mail::Event(event) => return event,
                Mail::Tick => return Event::Tick(self.clock.tick()),
                Mail::Loaded(_) | Mail::Ready(_) => {}
            }
        }
    }
}

/// Lets the browser run every task that is due.
async fn pause(scope: &WorkerGlobalScope) {
    let turn = js_sys::Promise::new(&mut |resolve, reject| {
        if scope.set_timeout_with_callback(&resolve).is_err() {
            drop(reject.call0(&JsValue::UNDEFINED));
        }
    });
    // A browser that gives no timer has no task to wait for either.
    drop(wasm_bindgen_futures::JsFuture::from(turn).await);
}

/// How many ticks a worker may take to load its module, whose size and the network decide.
const START_TICKS: usize = 1200;

impl Host for WebHost {
    /// Every stage gets a worker, a printable export too, for which a browser has no thread.
    fn isolation(&self) -> Isolation {
        Isolation::Boundary
    }

    fn decoder_isolation(&self) -> Isolation {
        Isolation::Boundary
    }

    fn storage(&self) -> &dyn StorageHost {
        &self.setup.storage
    }

    fn digest(&self) -> Rc<dyn Digest> {
        Rc::clone(&self.setup.digest)
    }

    fn locks(&self) -> Option<&dyn LockProvider> {
        self.setup
            .locks_work
            .then_some(&self.locks as &dyn LockProvider)
    }

    fn instance(&self) -> &AreaId {
        &self.instance
    }

    fn launch<'a>(
        &'a self,
        assignment: &'a Assignment,
    ) -> LocalFuture<'a, Result<BoundaryId, String>> {
        Box::pin(async move {
            let id = BoundaryId(self.next.get());
            self.next.set(id.0 + 1);
            self.note(format!("launch {} with {} bytes", id.0, assignment.budget))
                .await;
            if let Err(error) = self.start(id, assignment).await {
                self.end(id).await;
                return Err(error);
            }
            Ok(id)
        })
    }

    fn answer(&self, boundary: BoundaryId, answer: Answer) {
        if let Some(boundary) = self.boundaries.borrow().get(&boundary) {
            // A worker that is gone shows it through its lock.
            drop(Self::post(&boundary.worker, &ToWorker::Answer(answer)));
        }
    }

    fn event(&self) -> LocalFuture<'_, Event> {
        Box::pin(self.next_event())
    }

    /// A browser gives no sign of a worker's end, so the boundary has ended once its termination is issued (`A-021`).
    fn end(&self, id: BoundaryId) -> LocalFuture<'_, Ending> {
        Box::pin(async move {
            let boundary = self.boundaries.borrow_mut().remove(&id);
            if let Some(boundary) = boundary {
                boundary.worker.terminate();
                self.note(format!("boundary {} ended worker", id.0)).await;
                // What the worker had posted before is delivered in the browser's next task.
                pause(&self.clock.scope).await;
                boundary.worker.set_onmessage(None);
                boundary.worker.set_onerror(None);
                drop(boundary);
                self.note(format!("boundary {} handles released", id.0))
                    .await;
            }
            Ending::Ended
        })
    }

    fn late(&self, id: BoundaryId) -> Vec<Message> {
        self.mail.extract(|mail| match mail {
            Mail::Event(Event::Message(sender, message)) if *sender == id => Some(message.clone()),
            _ => None,
        })
    }

    /// The workers of a tab end with it.
    fn end_orphans(&self) -> LocalFuture<'_, Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn unreclaimed(&self) -> u64 {
        0
    }
}
