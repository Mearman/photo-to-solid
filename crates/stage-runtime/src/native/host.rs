//! The orchestrator's side of native boundaries.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::io::BufReader;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use artefact_store::digest::Digest;
use artefact_store::lock::LockProvider;
use artefact_store::storage::{AreaId, StorageHost};
use artefact_store::store::ArtefactStore;
use core_contracts::LocalFuture;
use orchestrator::host::{Answer, Assignment, BoundaryId, Ending, Event, Host, Isolation, Message};
use orchestrator::worker::serve;
use store_native::NativeDigest;
use store_native::locks::{FileLock, FileLocks};
use store_native::storage::{Mapping, NativeStorage};

use super::helper::ChannelLink;
use super::meter::{Exchange, MeteredDigest, MeteredHost, MeteredStorage, Spent};
use super::wire::{FromHelper, ToHelper, receive, send};
use super::{Build, Recorder, os};

/// The start of the name of every helper's lock.
const HELPER: &str = "helper-";
/// How often a wait for a process or a lock looks again.
const POLL: Duration = Duration::from_millis(5);

/// How one application runs its stages.
pub struct Setup {
    /// Builds the storage, stages, and memory of the orchestrator and of each thread.
    pub build: Build,
    /// The program that runs a helper process. It must call [`super::helper::run`] with the name of the lock that it gets as its last argument.
    pub helper: PathBuf,
    /// The arguments before the name of the lock.
    pub helper_arguments: Vec<String>,
    /// The folder of the locks.
    pub locks: PathBuf,
    /// Whether the locks work here. A file system that ignores them must say so (`A-113`).
    pub locks_work: bool,
    /// Where heavy stages and exact exports run.
    pub isolation: Isolation,
    /// Where images are decoded.
    pub decoder_isolation: Isolation,
    /// The chunk size of the store.
    pub chunk_max: usize,
    /// The time between two ticks of the watchdog's clock, `watchdog_tick`.
    pub tick: Duration,
    /// How long a thread may take to see that it is cancelled, `cancel_interval_max`.
    pub cancel_interval: Duration,
    /// How long a killed process may take to end before it is retired, `heartbeat_timeout`.
    pub exit_limit: Duration,
    /// The log.
    pub recorder: Arc<dyn Recorder>,
}

/// What reaches the orchestrator's thread.
enum Mail {
    Event(Event),
    /// The host has put the application into the background, or brought it back (`A-112`).
    Background(bool),
}

/// Reaches a running orchestrator from another thread.
#[derive(Clone)]
pub struct Remote {
    mail: Sender<Mail>,
    recorder: Arc<dyn Recorder>,
}

impl Remote {
    /// Asks the running attempt to stop.
    pub fn cancel(&self) {
        // An orchestrator that is gone has nothing left to cancel.
        drop(self.mail.send(Mail::Event(Event::Cancel)));
    }

    /// Passes on the mobile host's notice that the application went to the background or came back.
    pub fn background(&self, hidden: bool) {
        self.recorder.note(if hidden {
            "background notice"
        } else {
            "foreground notice"
        });
        drop(self.mail.send(Mail::Background(hidden)));
    }
}

enum Boundary {
    Process {
        child: Child,
        input: Rc<RefCell<ChildStdin>>,
        reader: JoinHandle<()>,
    },
    Thread {
        handle: JoinHandle<()>,
        answers: Sender<Answer>,
        cancelled: Arc<AtomicBool>,
        held: Arc<AtomicU64>,
    },
}

/// A boundary that could not be ended, and what it holds.
struct Retired {
    id: BoundaryId,
    boundary: Boundary,
    /// The budget of a process, whose memory nobody can count from outside.
    budget: u64,
}

/// A native host.
pub struct NativeHost {
    setup: Setup,
    storage: MeteredHost<NativeStorage>,
    /// The time in the exchange of artefacts, that of the boundaries included.
    spent: Arc<Spent>,
    locks: FileLocks,
    instance: AreaId,
    _lock: Option<FileLock>,
    mail: Receiver<Mail>,
    sender: Sender<Mail>,
    waiting: RefCell<VecDeque<Event>>,
    boundaries: RefCell<BTreeMap<BoundaryId, (Boundary, u64)>>,
    retired: RefCell<Vec<Retired>>,
    /// What threads that have returned did not release.
    leaked: RefCell<Vec<Arc<AtomicU64>>>,
    next: Cell<u64>,
    last_tick: Cell<Instant>,
    /// Time since the last tick that does not count, and the start of a stay in the background.
    hidden: Cell<Duration>,
    hidden_since: Cell<Option<Instant>>,
}

impl NativeHost {
    /// Starts an instance under a name that no live one has, and holds its lock for as long as the value lives.
    ///
    /// # Errors
    /// Returns the host's error.
    pub fn new(setup: Setup) -> Result<Self, String> {
        let parts = (setup.build)(Arc::default());
        let locks = FileLocks::new(setup.locks.clone());
        let (instance, lock) = if setup.locks_work {
            let (instance, lock) = name_instance(&locks)?;
            (instance, Some(lock))
        } else {
            let name = format!("instance-p{}", std::process::id());
            (
                AreaId::try_from(name).map_err(|error| error.to_string())?,
                None,
            )
        };
        let (sender, mail) = channel();
        let spent = Arc::new(Spent::default());
        let host = Self {
            setup,
            // The orchestrator also reads jobs that another instance owns, so only its boundaries map files (`A-132`).
            storage: MeteredHost {
                inner: parts.storage.mapped(Mapping::Off),
                spent: Arc::clone(&spent),
            },
            spent,
            locks,
            instance,
            _lock: lock,
            mail,
            sender,
            waiting: RefCell::default(),
            boundaries: RefCell::default(),
            retired: RefCell::default(),
            leaked: RefCell::default(),
            next: Cell::new(0),
            last_tick: Cell::new(Instant::now()),
            hidden: Cell::default(),
            hidden_since: Cell::default(),
        };
        // The name was another instance's before, and whatever helper still bears it belongs to nobody.
        let own = format!("{HELPER}{}-", host.instance);
        host.end_helpers(&|name| Ok(name.starts_with(&own)))?;
        Ok(host)
    }

    /// A handle for the application's other threads.
    #[must_use]
    pub fn remote(&self) -> Remote {
        Remote {
            mail: self.sender.clone(),
            recorder: Arc::clone(&self.setup.recorder),
        }
    }

    /// Drops a request to stop that came after the attempt that it was meant for had ended. An application calls this once a call that ran the job has ended, since the request would otherwise stop the next one.
    pub fn forget_cancel(&self) {
        while let Ok(mail) = self.mail.try_recv() {
            self.take(mail);
        }
        self.waiting
            .borrow_mut()
            .retain(|event| *event != Event::Cancel);
    }

    /// The time that the exchange of artefacts has taken so far, in the orchestrator and in every boundary that has reported.
    #[must_use]
    pub fn exchange(&self) -> Exchange {
        self.spent.so_far()
    }

    fn note(&self, line: &str) {
        self.setup.recorder.note(line);
    }

    // ---- Processes

    fn helper_lock(&self, id: BoundaryId) -> String {
        format!("{HELPER}{}-{}", self.instance, id.0)
    }

    fn launch_process(&self, id: BoundaryId, assignment: &Assignment) -> Result<Boundary, String> {
        let name = self.helper_lock(id);
        let text = |error: std::io::Error| error.to_string();
        let mut command = Command::new(&self.setup.helper);
        command.args(&self.setup.helper_arguments).arg(&name);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().map_err(text)?;
        let started = self.greet(id, &mut child, assignment);
        started.map(|(input, reader)| Boundary::Process {
            child,
            input,
            reader,
        })
    }

    /// Waits until the helper holds its lock, and only then lets it work.
    #[allow(clippy::type_complexity)]
    fn greet(
        &self,
        id: BoundaryId,
        child: &mut Child,
        assignment: &Assignment,
    ) -> Result<(Rc<RefCell<ChildStdin>>, JoinHandle<()>), String> {
        let text = |error: std::io::Error| error.to_string();
        let mut input = child.stdin.take().ok_or("the helper has no input")?;
        let output = child.stdout.take().ok_or("the helper has no output")?;
        let mut output = BufReader::new(output);
        if !matches!(receive(&mut output), Some(FromHelper::Ready)) {
            // It ended, or is no helper. Nothing has been handed to it yet.
            drop(child.kill());
            drop(child.wait());
            return Err("the helper process did not start".to_owned());
        }
        send(
            &mut input,
            &ToHelper::Assignment(Box::new(assignment.clone())),
        )
        .map_err(text)?;
        self.note(&format!("boundary {} started process {}", id.0, child.id()));
        send(&mut input, &ToHelper::Go).map_err(text)?;
        let (mail, spent) = (self.sender.clone(), Arc::clone(&self.spent));
        let reader = std::thread::spawn(move || {
            while let Some(message) = receive(&mut output) {
                match message {
                    FromHelper::Message(message) => {
                        drop(mail.send(Mail::Event(Event::Message(id, message))));
                    }
                    FromHelper::Exchange(exchange) => spent.add(exchange),
                    FromHelper::Ready => {}
                }
            }
            drop(mail.send(Mail::Event(Event::Exited(id))));
        });
        Ok((Rc::new(RefCell::new(input)), reader))
    }

    fn end_process(&self, id: BoundaryId, boundary: Boundary, budget: u64) -> Ending {
        let Boundary::Process {
            mut child,
            input,
            reader,
        } = boundary
        else {
            return Ending::Ended;
        };
        // A process that has ended already cannot be killed, and that is no fault.
        drop(child.kill());
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                _ if started.elapsed() > self.setup.exit_limit => {
                    self.note(&format!("boundary {} retired", id.0));
                    let boundary = Boundary::Process {
                        child,
                        input,
                        reader,
                    };
                    self.retired.borrow_mut().push(Retired {
                        id,
                        boundary,
                        budget,
                    });
                    return Ending::Retired;
                }
                _ => std::thread::sleep(POLL),
            }
        }
        self.note(&format!("boundary {} ended process {}", id.0, child.id()));
        // The pipe ends with the process, so the reader does too, and every late message is then in the mail.
        drop(reader.join());
        drop((child, input));
        // A lock file that stays is taken for an orphan's by the next instance, which finds it free.
        drop(self.locks.forget(&self.helper_lock(id)));
        self.note(&format!("boundary {} handles released", id.0));
        Ending::Ended
    }

    // ---- Threads

    fn launch_thread(&self, id: BoundaryId, assignment: &Assignment) -> Result<Boundary, String> {
        let (answer, answers) = channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicU64::new(0));
        let (build, chunk_max) = (Arc::clone(&self.setup.build), self.setup.chunk_max);
        let (mail, seen, ledger) = (
            self.sender.clone(),
            Arc::clone(&cancelled),
            Arc::clone(&held),
        );
        let (assignment, recorder) = (assignment.clone(), Arc::clone(&self.setup.recorder));
        let spent = Arc::clone(&self.spent);
        self.note(&format!("boundary {} started thread", id.0));
        let thread = std::thread::Builder::new().name(format!("boundary-{}", id.0));
        let handle = thread.spawn(move || {
            // Sent also when the stage panics.
            let _exit = Exit {
                id,
                mail: mail.clone(),
                recorder,
            };
            let parts = build(ledger);
            let link = ChannelLink {
                send: move |message| drop(mail.send(Mail::Event(Event::Message(id, message)))),
                answers,
                cancelled: seen,
                closed: Cell::new(false),
            };
            pollster::block_on(async {
                let storage = Rc::new(MeteredStorage {
                    inner: Rc::new(parts.storage.area(&assignment.area)),
                    spent: Arc::clone(&spent),
                });
                let digest = Rc::new(MeteredDigest {
                    inner: NativeDigest,
                    spent,
                });
                // A store that does not open leaves the attempt without a reply, which counts as the boundary's death.
                if let Ok(store) = ArtefactStore::open(storage, digest, chunk_max).await {
                    let memory = parts.memory.as_ref();
                    serve(&parts.workshop, &assignment, &store, &link, memory).await;
                }
            });
        });
        Ok(Boundary::Thread {
            handle: handle.map_err(|error| error.to_string())?,
            answers: answer,
            cancelled,
            held,
        })
    }

    fn end_thread(&self, id: BoundaryId, boundary: Boundary) -> Ending {
        let Boundary::Thread {
            handle,
            answers,
            cancelled,
            held,
        } = boundary
        else {
            return Ending::Ended;
        };
        cancelled.store(true, Ordering::SeqCst);
        // A thread that waits for an answer learns from the closed line that none will come.
        drop(answers);
        let started = Instant::now();
        while !handle.is_finished() {
            if started.elapsed() > self.setup.cancel_interval {
                self.note(&format!("boundary {} retired", id.0));
                let (answers, _) = channel();
                let boundary = Boundary::Thread {
                    handle,
                    answers,
                    cancelled,
                    held,
                };
                self.retired.borrow_mut().push(Retired {
                    id,
                    boundary,
                    budget: 0,
                });
                return Ending::Retired;
            }
            std::thread::sleep(POLL);
        }
        drop(handle.join());
        if held.load(Ordering::SeqCst) > 0 {
            self.leaked.borrow_mut().push(held);
        }
        self.note(&format!("boundary {} handles released", id.0));
        Ending::Ended
    }

    /// Lets go of every retired boundary that has ended since.
    fn reclaim_retired(&self) {
        self.retired.borrow_mut().retain_mut(|retired| {
            let ended = match &mut retired.boundary {
                Boundary::Process { child, .. } => matches!(child.try_wait(), Ok(Some(_))),
                Boundary::Thread { handle, held, .. } => {
                    let ended = handle.is_finished();
                    if ended && held.load(Ordering::SeqCst) > 0 {
                        self.leaked.borrow_mut().push(Arc::clone(held));
                    }
                    ended
                }
            };
            if ended {
                self.note(&format!("boundary {} reclaimed", retired.id.0));
            }
            !ended
        });
        self.leaked
            .borrow_mut()
            .retain(|held| held.load(Ordering::SeqCst) > 0);
    }

    // ---- Events

    /// Turns the time since the last tick into the time that counts.
    fn tick(&self) -> Event {
        let now = Instant::now();
        let mut hidden = self.hidden.take();
        if let Some(since) = self.hidden_since.get() {
            hidden += now - since;
            self.hidden_since.set(Some(now));
        }
        let elapsed = (now - self.last_tick.replace(now)).saturating_sub(hidden);
        // A gap that does not fit into the number would be millions of years long.
        Event::Tick(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
    }

    fn take(&self, mail: Mail) {
        match mail {
            Mail::Event(event) => self.waiting.borrow_mut().push_back(event),
            Mail::Background(true) => self.hidden_since.set(Some(Instant::now())),
            Mail::Background(false) => {
                if let Some(since) = self.hidden_since.take() {
                    self.hidden.set(self.hidden.get() + since.elapsed());
                }
            }
        }
    }

    /// Blocks the orchestrator's own thread until something happens. Every stage runs elsewhere, so nothing else waits for it.
    fn wait(&self) -> Event {
        loop {
            let since = self.last_tick.get().elapsed();
            if since >= self.setup.tick {
                return self.tick();
            }
            if let Some(event) = self.waiting.borrow_mut().pop_front() {
                return event;
            }
            match self.mail.recv_timeout(self.setup.tick - since) {
                Ok(mail) => self.take(mail),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
            }
        }
    }

    /// Waits for each helper that `is_orphan` accepts to end, and ends it if it does not.
    fn end_helpers(&self, is_orphan: &dyn Fn(&str) -> Result<bool, String>) -> Result<(), String> {
        let text = |error: std::io::Error| error.to_string();
        let listed = match std::fs::read_dir(&self.setup.locks) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            listed => listed.map_err(text)?,
        };
        for entry in listed {
            let path = entry.map_err(text)?.path();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let is_lock = name.starts_with(HELPER) && path.extension().is_none();
            if !is_lock || !is_orphan(&name)? {
                continue;
            }
            let started = Instant::now();
            let lock = loop {
                if let Some(lock) = self.locks.take(&name).map_err(text)? {
                    break lock;
                }
                // It ends by itself as soon as it sees its pipe close. One that does not is ended by the number that it signed with, which is right for as long as the lock is held.
                if started.elapsed() > self.setup.cancel_interval
                    && let Some(process) = self.locks.holder(&name).map_err(text)?
                {
                    self.note(&format!("ending orphan {process}"));
                    os::kill(process);
                }
                if started.elapsed() > self.setup.cancel_interval + self.setup.exit_limit {
                    return Err(format!("{name} does not end"));
                }
                std::thread::sleep(POLL);
            };
            self.note(&format!("orphan {name} ended"));
            drop(lock);
            self.locks.forget(&name).map_err(text)?;
        }
        Ok(())
    }

    /// Whether the instance that started a helper is gone, so that the helper is nobody's.
    fn is_orphan(&self, name: &str) -> Result<bool, String> {
        let instance = name
            .strip_prefix(HELPER)
            .and_then(|rest| rest.rsplit_once('-'));
        let Some((instance, _)) = instance else {
            return Ok(true);
        };
        let lock = self.locks.take(&format!("area-{instance}"));
        Ok(lock.map_err(|error| error.to_string())?.is_some())
    }
}

/// Tells the orchestrator that a thread has returned, and destroys nothing before the stage's own values are gone.
struct Exit {
    id: BoundaryId,
    mail: Sender<Mail>,
    recorder: Arc<dyn Recorder>,
}

impl Drop for Exit {
    fn drop(&mut self) {
        self.recorder
            .note(&format!("boundary {} ended thread", self.id.0));
        drop(self.mail.send(Mail::Event(Event::Exited(self.id))));
    }
}

/// Finds the first instance name whose lock is free.
fn name_instance(locks: &FileLocks) -> Result<(AreaId, FileLock), String> {
    for number in 1_u64.. {
        let area = AreaId::try_from(format!("instance-{number}"));
        let area = area.map_err(|error| error.to_string())?;
        if let Some(lock) = locks
            .take(&area.lock())
            .map_err(|error| error.to_string())?
        {
            return Ok((area, lock));
        }
    }
    Err("every instance name is taken".to_owned())
}

impl Host for NativeHost {
    fn isolation(&self) -> Isolation {
        self.setup.isolation
    }

    fn decoder_isolation(&self) -> Isolation {
        self.setup.decoder_isolation
    }

    fn storage(&self) -> &dyn StorageHost {
        &self.storage
    }

    fn digest(&self) -> Rc<dyn Digest> {
        Rc::new(MeteredDigest {
            inner: NativeDigest,
            spent: Arc::clone(&self.spent),
        })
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
        self.reclaim_retired();
        let id = BoundaryId(self.next.get());
        self.next.set(id.0 + 1);
        self.note(&format!("launch {} with {} bytes", id.0, assignment.budget));
        let launched = match assignment.isolation {
            Isolation::Boundary => self.launch_process(id, assignment),
            Isolation::Thread => self.launch_thread(id, assignment),
        };
        let launched = launched.map(|boundary| {
            let kept = (boundary, assignment.budget);
            self.boundaries.borrow_mut().insert(id, kept);
            id
        });
        Box::pin(std::future::ready(launched))
    }

    fn answer(&self, boundary: BoundaryId, answer: Answer) {
        match self.boundaries.borrow().get(&boundary) {
            Some((Boundary::Process { input, .. }, _)) => {
                // A helper that has ended shows it through its own event.
                drop(send(&mut *input.borrow_mut(), &ToHelper::Answer(answer)));
            }
            Some((Boundary::Thread { answers, .. }, _)) => drop(answers.send(answer)),
            None => {}
        }
    }

    fn event(&self) -> LocalFuture<'_, Event> {
        Box::pin(async { self.wait() })
    }

    fn end(&self, id: BoundaryId) -> LocalFuture<'_, Ending> {
        let boundary = self.boundaries.borrow_mut().remove(&id);
        let ending = match boundary {
            None => Ending::Ended,
            Some((boundary @ Boundary::Process { .. }, budget)) => {
                self.end_process(id, boundary, budget)
            }
            Some((boundary @ Boundary::Thread { .. }, _)) => self.end_thread(id, boundary),
        };
        Box::pin(std::future::ready(ending))
    }

    fn late(&self, id: BoundaryId) -> Vec<Message> {
        while let Ok(mail) = self.mail.try_recv() {
            self.take(mail);
        }
        let mut late = Vec::new();
        self.waiting.borrow_mut().retain(|event| match event {
            Event::Message(sender, message) if *sender == id => {
                late.push(message.clone());
                false
            }
            Event::Exited(sender) => *sender != id,
            _ => true,
        });
        late
    }

    fn end_orphans(&self) -> LocalFuture<'_, Result<(), String>> {
        let own = format!("{HELPER}{}-", self.instance);
        let ended = self.end_helpers(&|name| Ok(!name.starts_with(&own) && self.is_orphan(name)?));
        Box::pin(std::future::ready(ended))
    }

    fn unreclaimed(&self) -> u64 {
        self.reclaim_retired();
        let retired = self.retired.borrow();
        let retired = retired.iter().map(|retired| match &retired.boundary {
            Boundary::Process { .. } => retired.budget,
            Boundary::Thread { held, .. } => held.load(Ordering::SeqCst),
        });
        let leaked = self.leaked.borrow();
        let leaked = leaked.iter().map(|held| held.load(Ordering::SeqCst));
        retired.chain(leaked).sum()
    }
}

impl Drop for NativeHost {
    /// A host that goes takes its processes with it.
    fn drop(&mut self) {
        let left = std::mem::take(&mut *self.boundaries.borrow_mut());
        for (id, (boundary, budget)) in left {
            if matches!(boundary, Boundary::Process { .. }) {
                self.end_process(id, boundary, budget);
            }
        }
    }
}
