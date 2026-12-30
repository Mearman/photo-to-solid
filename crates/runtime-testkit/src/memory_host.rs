//! A host in one thread, on the in-memory store and a clock that moves only when nothing else can.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::future::{Future, poll_fn, ready};
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use artefact_store::digest::{Digest, Sha256};
use artefact_store::lock::{LockGuard, LockProvider};
use artefact_store::memory::{MemoryHost, MemoryLocks, MemoryStorage};
use artefact_store::storage::{AreaId, Publication, StorageHost};
use artefact_store::store::{ArtefactStore, WeightAnchor};
use core_contracts::LocalFuture;
use core_contracts::names::MemoryKind;
use core_contracts::stage::Allocation;
use orchestrator::host::{
    Answer, Assignment, BoundaryId, Ending, Event, Host, Isolation, Message, Work,
};
use orchestrator::pipeline::heap;
use orchestrator::supervisor::Orchestrator;
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::{Link, Memory, Workshop, serve};

use crate::mocks::{Compute, Edge, Mocks, PEAK_AT_MINIMUM};

/// The chunk size of the in-memory stores.
pub const CHUNK: usize = 1 << 16;

/// The time limits of the mock clock, with the values that the project's thresholds give.
pub const LIMITS: TimeLimits = TimeLimits {
    heartbeat: 60_000,
    stage_deadline: 1_800_000,
    exact_export: 120_000,
    tick: 5_000,
};

/// The most that a job may take on the mock clock, far more than any test needs. One that nothing ends fails its test instead of running for ever.
const PATIENCE: u64 = 24 * 60 * 60 * 1000;

/// What the harness does when a line of the log appears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deed {
    /// Ends the whole process.
    KillProcess,
    /// Ends the newest boundary from outside.
    KillWorker,
    /// Asks the job to stop.
    Cancel,
}

/// Makes the stages and the decoder of one process or boundary.
pub type MakeWorkshop = Rc<dyn Fn(Rc<dyn Edge>) -> Workshop>;

/// A machine whose disk and locks outlive the processes on it.
pub struct World {
    /// The disk.
    pub disk: Rc<MemoryHost>,
    /// The locks.
    pub locks: MemoryLocks,
    /// How the hosts of this world isolate stages.
    pub isolation: Cell<Isolation>,
    /// The memory that a heavy stage may use.
    pub budget: Cell<u64>,
    /// The limits of new processes.
    pub limits: Cell<TimeLimits>,
    /// What carries out the act `compute` in new processes.
    pub compute: RefCell<Option<Rc<dyn Compute>>>,
    /// Makes the stages and the decoder of each new process.
    pub workshop: RefCell<MakeWorkshop>,
    /// The size of the store's chunks in new processes. A manifest has to fit in one.
    pub chunk: Cell<usize>,
    processes: Cell<u64>,
}

impl World {
    /// An empty machine.
    #[must_use]
    pub fn new() -> Self {
        Self {
            disk: Rc::new(MemoryHost::new(Publication::Transaction)),
            locks: MemoryLocks::default(),
            isolation: Cell::new(Isolation::Boundary),
            budget: Cell::new(64 * PEAK_AT_MINIMUM),
            limits: Cell::new(LIMITS),
            compute: RefCell::default(),
            workshop: RefCell::new(Rc::new(Mocks::workshop)),
            chunk: Cell::new(CHUNK),
            processes: Cell::new(0),
        }
    }

    /// Starts a process, which ends the one before. Its host records what happens in a log of its own.
    ///
    /// # Errors
    /// Returns what kept the store from opening.
    pub async fn start(
        &self,
        anchors: Vec<WeightAnchor>,
    ) -> Result<(Rc<MockHost>, Orchestrator), String> {
        let host = MockHost::new(self, self.disk.storage())?;
        let orchestrator = self.attach(&host, anchors).await?;
        Ok((host, orchestrator))
    }

    /// Starts a second process beside the one that opened `storage`.
    ///
    /// # Errors
    /// As for [`World::start`].
    pub async fn start_beside(
        &self,
        first: &MockHost,
        anchors: Vec<WeightAnchor>,
    ) -> Result<(Rc<MockHost>, Orchestrator), String> {
        let host = MockHost::new(self, first.storage.clone())?;
        let orchestrator = self.attach(&host, anchors).await?;
        Ok((host, orchestrator))
    }

    async fn attach(
        &self,
        host: &Rc<MockHost>,
        anchors: Vec<WeightAnchor>,
    ) -> Result<Orchestrator, String> {
        let workshop = (host.workshop)(Rc::new(MockEdge(Rc::clone(&host.state))));
        let lock = host.locks.try_acquire(&host.instance.lock()).await?;
        host.lock.replace(lock);
        let opened = Orchestrator::open(
            Rc::clone(host) as Rc<dyn Host>,
            workshop.stages,
            anchors,
            self.limits.get(),
            self.budget.get(),
            self.chunk.get(),
        );
        opened.await.map_err(|error| error.to_string())
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

struct Boundary {
    task: LocalFuture<'static, ()>,
    isolation: Isolation,
    answers: Rc<RefCell<VecDeque<Answer>>>,
    cancelled: Rc<Cell<bool>>,
}

#[derive(Default)]
struct State {
    boundaries: RefCell<BTreeMap<BoundaryId, Boundary>>,
    retired: RefCell<Vec<Boundary>>,
    /// The boundary whose task is being polled.
    current: Cell<Option<BoundaryId>>,
    events: RefCell<VecDeque<Event>>,
    log: RefCell<Vec<String>>,
    triggers: RefCell<Vec<(String, Deed)>>,
    due: RefCell<VecDeque<Deed>>,
    clock: Cell<u64>,
    dead: Cell<bool>,
    next: Cell<u64>,
    held: Cell<u64>,
    compute: Option<Rc<dyn Compute>>,
}

impl State {
    fn note(&self, line: String) {
        let mut triggers = self.triggers.borrow_mut();
        if let Some(index) = triggers
            .iter()
            .position(|(prefix, _)| line.starts_with(prefix))
        {
            self.due.borrow_mut().push_back(triggers.remove(index).1);
        }
        self.log.borrow_mut().push(line);
    }
}

/// One process of a [`World`].
pub struct MockHost {
    storage: MemoryStorage,
    locks: MemoryLocks,
    /// Makes the host report that it has no locks.
    pub without_locks: Cell<bool>,
    isolation: Isolation,
    workshop: MakeWorkshop,
    instance: AreaId,
    /// Held for as long as the process lives.
    lock: RefCell<Option<Box<dyn LockGuard>>>,
    state: Rc<State>,
    step: Cell<u64>,
    /// Makes the clock stand still while a boundary waits for a device outside of this host, whose answer wakes the job.
    pub on_device: Cell<bool>,
    /// The size of the chunks in the stores of its workers, which read what the application stored.
    chunk: usize,
}

impl MockHost {
    fn new(world: &World, storage: MemoryStorage) -> Result<Rc<Self>, String> {
        let number = world.processes.get() + 1;
        world.processes.set(number);
        let instance =
            AreaId::try_from(format!("instance-{number}")).map_err(|error| error.to_string())?;
        Ok(Rc::new(Self {
            storage,
            locks: world.locks.clone(),
            without_locks: Cell::new(false),
            isolation: world.isolation.get(),
            workshop: Rc::clone(&world.workshop.borrow()),
            instance,
            lock: RefCell::default(),
            state: Rc::new(State {
                compute: world.compute.borrow().clone(),
                ..State::default()
            }),
            step: Cell::new(world.limits.get().tick),
            on_device: Cell::new(false),
            chunk: world.chunk.get(),
        }))
    }

    /// Whether the process still holds its instance's lock.
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.lock.borrow().is_some() && !self.state.dead.get()
    }

    /// The milliseconds that have passed on the mock clock.
    #[must_use]
    pub fn waited(&self) -> u64 {
        self.state.clock.get()
    }

    /// Every line of the log so far.
    #[must_use]
    pub fn log(&self) -> Vec<String> {
        self.state.log.borrow().clone()
    }

    /// The lines that start with `prefix`.
    #[must_use]
    pub fn lines(&self, prefix: &str) -> Vec<String> {
        let log = self.state.log.borrow();
        log.iter()
            .filter(|line| line.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// The stages that ran, each with its tiers and backend, in order.
    #[must_use]
    pub fn runs(&self) -> Vec<String> {
        let log = self.state.log.borrow();
        let runs = log.iter().filter_map(|line| line.strip_prefix("run "));
        runs.filter_map(|run| run.split_once(" ["))
            .map(|(run, _)| run.to_owned())
            .collect()
    }

    /// Does `deed` once, when a line that starts with `prefix` appears.
    pub fn when(&self, prefix: &str, deed: Deed) {
        let trigger = (prefix.to_owned(), deed);
        self.state.triggers.borrow_mut().push(trigger);
    }

    /// Runs `work` on this process until it is done, or returns `None` if the process was killed first.
    ///
    /// # Panics
    /// Panics if the work waits for something that can never happen.
    pub fn drive<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut work = pin!(work);
        let mut context = Context::from_waker(Waker::noop());
        match work.as_mut().poll(&mut context) {
            Poll::Ready(value) => Some(value),
            Poll::Pending => {
                assert!(self.state.dead.get(), "stuck after {:?}", self.log());
                None
            }
        }
    }

    fn poll_boundaries(&self, context: &mut Context<'_>) {
        let ids: Vec<_> = self.state.boundaries.borrow().keys().copied().collect();
        for id in ids {
            let boundary = self.state.boundaries.borrow_mut().remove(&id);
            let Some(mut boundary) = boundary else {
                continue;
            };
            self.state.current.set(Some(id));
            let polled = boundary.task.as_mut().poll(context);
            // A trap clears the mark while it runs, since nothing of the boundary may run after it.
            let trapped = self.state.current.take().is_none();
            if self.state.dead.get() {
                return;
            }
            if polled.is_ready() || trapped {
                self.state.events.borrow_mut().push_back(Event::Exited(id));
            } else {
                self.state.boundaries.borrow_mut().insert(id, boundary);
            }
        }
    }

    fn carry_out(&self, deed: Deed) {
        match deed {
            Deed::KillProcess => self.state.dead.set(true),
            Deed::Cancel => self.state.events.borrow_mut().push_back(Event::Cancel),
            Deed::KillWorker => {
                let newest = self.state.boundaries.borrow_mut().pop_last();
                if let Some((id, _)) = newest {
                    self.state.events.borrow_mut().push_back(Event::Exited(id));
                }
            }
        }
    }

    fn poll_event(&self, context: &mut Context<'_>) -> Poll<Event> {
        loop {
            let due = self.state.due.borrow_mut().pop_front();
            if let Some(deed) = due {
                self.carry_out(deed);
            }
            if self.state.dead.get() {
                return Poll::Pending;
            }
            if let Some(event) = self.state.events.borrow_mut().pop_front() {
                return Poll::Ready(event);
            }
            let lines = self.state.log.borrow().len();
            self.poll_boundaries(context);
            let quiet = self.state.events.borrow().is_empty()
                && self.state.due.borrow().is_empty()
                && !self.state.dead.get();
            if quiet && lines == self.state.log.borrow().len() {
                if self.on_device.get() && !self.state.boundaries.borrow().is_empty() {
                    return Poll::Pending;
                }
                let step = self.step.get();
                self.state.clock.set(self.state.clock.get() + step);
                assert!(self.waited() < PATIENCE, "nothing ends the job");
                return Poll::Ready(Event::Tick(step));
            }
        }
    }
}

struct MockLink {
    id: BoundaryId,
    state: Rc<State>,
    answers: Rc<RefCell<VecDeque<Answer>>>,
    cancelled: Rc<Cell<bool>>,
}

impl Link for MockLink {
    fn send(&self, message: Message) {
        let event = Event::Message(self.id, message);
        self.state.events.borrow_mut().push_back(event);
    }

    fn ask(&self, message: Message) -> LocalFuture<'_, Answer> {
        self.send(message);
        Box::pin(poll_fn(|_| {
            let answer = self.answers.borrow_mut().pop_front();
            answer.map_or(Poll::Pending, Poll::Ready)
        }))
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.get()
    }
}

/// An allocation that logs its release.
struct Logged {
    inner: Option<Box<dyn Allocation>>,
    kind: MemoryKind,
    bytes: u64,
    state: Rc<State>,
}

impl Allocation for Logged {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        self.inner.as_mut().and_then(|inner| inner.bytes())
    }
}

impl Drop for Logged {
    fn drop(&mut self) {
        self.state
            .note(format!("release {} {}", self.kind, self.bytes));
    }
}

struct MockMemory(Rc<State>);

impl Memory for MockMemory {
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        let inner = match kind {
            MemoryKind::Heap => Some(heap(kind, bytes)?),
            MemoryKind::NativeLibrary | MemoryKind::Accelerator => None,
        };
        self.0.note(format!("allocate {kind} {bytes}"));
        Some(Box::new(Logged {
            inner,
            kind,
            bytes,
            state: Rc::clone(&self.0),
        }))
    }
}

struct MockEdge(Rc<State>);

impl Edge for MockEdge {
    fn compute(&self) -> Option<Rc<dyn Compute>> {
        self.0.compute.clone()
    }

    fn log(&self, line: &str) {
        self.0.note(line.to_owned());
    }

    fn trap(&self) -> LocalFuture<'_, ()> {
        let id = self.0.current.get();
        let threaded = id.is_some_and(|id| {
            let log = self.0.log.borrow();
            log.iter()
                .any(|line| *line == format!("start {} in a thread", id.0))
        });
        if threaded {
            self.0.dead.set(true);
        }
        self.0.current.set(None);
        Box::pin(std::future::pending())
    }

    fn repeat_progress(&self, units: u64) {
        if let Some(id) = self.0.current.get() {
            let event = Event::Message(id, Message::Progress(units));
            self.0.events.borrow_mut().push_back(event);
        }
    }

    fn hang(&self) -> LocalFuture<'_, ()> {
        Box::pin(std::future::pending())
    }

    fn wait(&self, milliseconds: u64) -> LocalFuture<'_, ()> {
        let until = self.0.clock.get() + milliseconds;
        Box::pin(poll_fn(move |_| {
            if self.0.clock.get() < until {
                return Poll::Pending;
            }
            Poll::Ready(())
        }))
    }
}

impl Host for MockHost {
    fn isolation(&self) -> Isolation {
        self.isolation
    }

    fn decoder_isolation(&self) -> Isolation {
        self.isolation
    }

    fn storage(&self) -> &dyn StorageHost {
        &self.storage
    }

    fn digest(&self) -> Rc<dyn Digest> {
        Rc::new(Sha256)
    }

    fn locks(&self) -> Option<&dyn LockProvider> {
        (!self.without_locks.get()).then_some(&self.locks as &dyn LockProvider)
    }

    fn instance(&self) -> &AreaId {
        &self.instance
    }

    fn launch<'a>(
        &'a self,
        assignment: &'a Assignment,
    ) -> LocalFuture<'a, Result<BoundaryId, String>> {
        let id = BoundaryId(self.state.next.get());
        self.state.next.set(id.0 + 1);
        let place = match assignment.isolation {
            Isolation::Boundary => "a worker",
            Isolation::Thread => "a thread",
        };
        self.state.note(format!("start {} in {place}", id.0));
        if let Work::Stage(input) = &assignment.work {
            let stage = input.kind();
            self.state.note(format!(
                "launch {stage} budget {} on {}",
                assignment.budget, assignment.configuration.backend
            ));
        }
        let (answers, cancelled) = (Rc::default(), Rc::new(Cell::new(false)));
        let link = MockLink {
            id,
            state: Rc::clone(&self.state),
            answers: Rc::clone(&answers),
            cancelled: Rc::clone(&cancelled),
        };
        let (assignment, state) = (assignment.clone(), Rc::clone(&self.state));
        let isolation = assignment.isolation;
        let (storage, make) = (self.storage.clone(), Rc::clone(&self.workshop));
        let chunk = self.chunk;
        let task: LocalFuture<'static, ()> = Box::pin(async move {
            let workshop = make(Rc::new(MockEdge(Rc::clone(&state))));
            let opened = storage.open(&assignment.area).await;
            let Ok(storage) = opened else {
                return;
            };
            let Ok(store) = ArtefactStore::open(storage, Rc::new(Sha256), chunk).await else {
                return;
            };
            serve(&workshop, &assignment, &store, &link, &MockMemory(state)).await;
        });
        let boundary = Boundary {
            task,
            isolation,
            answers,
            cancelled,
        };
        self.state.boundaries.borrow_mut().insert(id, boundary);
        Box::pin(ready(Ok(id)))
    }

    fn answer(&self, boundary: BoundaryId, answer: Answer) {
        if let Some(boundary) = self.state.boundaries.borrow().get(&boundary) {
            boundary.answers.borrow_mut().push_back(answer);
        }
    }

    fn event(&self) -> LocalFuture<'_, Event> {
        Box::pin(poll_fn(|context| self.poll_event(context)))
    }

    fn end(&self, id: BoundaryId) -> LocalFuture<'_, Ending> {
        let boundary = self.state.boundaries.borrow_mut().remove(&id);
        let ending = match boundary {
            Some(boundary) if boundary.isolation == Isolation::Thread => {
                boundary.cancelled.set(true);
                self.state.retired.borrow_mut().push(boundary);
                Ending::Retired
            }
            boundary => {
                drop(boundary);
                Ending::Ended
            }
        };
        self.state.note(format!("end {} {ending:?}", id.0));
        Box::pin(ready(ending))
    }

    fn late(&self, id: BoundaryId) -> Vec<Message> {
        let mut late = Vec::new();
        self.state.events.borrow_mut().retain(|event| match event {
            Event::Message(sender, message) if *sender == id => {
                late.push(message.clone());
                false
            }
            _ => true,
        });
        late
    }

    fn end_orphans(&self) -> LocalFuture<'_, Result<(), String>> {
        Box::pin(ready(Ok(())))
    }

    fn unreclaimed(&self) -> u64 {
        self.state.held.get()
    }
}
