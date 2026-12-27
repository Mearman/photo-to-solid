//! The application side: the process that the harness starts, its helper processes, and the recorder beneath them.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use artefact_store::delivery::{DestinationFuture, HandOver};
use artefact_store::probe::{Probe, Refusal};
use artefact_store::storage::{AreaId, Key, Storage as _, StorageError};
use core_contracts::LocalFuture;
use core_contracts::names::MemoryKind;
use core_contracts::stage::Allocation;
use orchestrator::bundle::{Sink, Source};
use orchestrator::host::{Host, Isolation};
use orchestrator::worker::Memory;
use runtime_testkit::mocks::{Compute, Edge};
use runtime_testkit::scenario::{
    Action, Place, Platform, Rule, Scenario, boundary_rules, run as run_scenario,
};
use stage_runtime::native::host::{NativeHost, Setup};
use stage_runtime::native::memory::HostMemory;
use stage_runtime::native::{Parts, Recorder, helper};
use store_native::delivery::UserFolder;
use store_native::locks::FileLocks;
use store_native::storage::{Folders, Mapping, NativeStorage, StorageClass};

/// How often a held call looks whether it may go on.
const POLL: Duration = Duration::from_millis(5);
/// `cancel_interval_max` of the project's thresholds.
pub const CANCEL_INTERVAL: Duration = Duration::from_secs(1);

// ---- Memory of the process

/// The system's allocator with a count of what is in use.
pub struct Counted;

static USED: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);

#[allow(unsafe_code)]
// SAFETY: every call is handed on unchanged to the system's allocator, and the counters hold no pointer.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let used = USED.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        MOST.fetch_max(used, Ordering::Relaxed);
        // SAFETY: the caller keeps the contract of `alloc`, which is the system's too.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        USED.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `pointer` came from the system's allocator through `alloc` with this layout.
        unsafe { System.dealloc(pointer, layout) }
    }
}

// ---- The recorder

/// The paths of one test's application.
#[derive(Clone, Debug)]
pub struct Root(pub PathBuf);

impl Root {
    pub fn durable(&self) -> PathBuf {
        self.0.join("private/store")
    }

    pub fn cache(&self) -> PathBuf {
        self.0.join("private/cache")
    }

    pub fn locks(&self) -> PathBuf {
        self.0.join("private/locks")
    }

    pub fn log(&self) -> PathBuf {
        self.0.join("log")
    }

    pub fn destination(&self) -> PathBuf {
        self.0.join("destination")
    }

    pub fn control(&self, name: &str) -> PathBuf {
        self.0.join("control").join(name)
    }

    pub fn bundle(&self) -> PathBuf {
        self.0.join("bundle")
    }
}

/// Writes the log that all processes of a test share, and carries out the harness's rules.
pub struct Recording {
    root: Root,
    log: File,
    /// Each rule with the number of calls that it has matched.
    rules: Mutex<Vec<(Rule, u64)>>,
    reserve_spent: AtomicBool,
    piece: usize,
}

impl Recording {
    fn new(root: Root, piece: Option<usize>) -> std::io::Result<Self> {
        let log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(root.log())?;
        Ok(Self {
            root,
            log,
            rules: Mutex::default(),
            reserve_spent: AtomicBool::new(false),
            piece: piece.unwrap_or(usize::MAX),
        })
    }

    fn write(&self, line: &str) {
        // One write call for each line, which the system appends as a whole.
        let line = format!("{line}\n");
        drop((&self.log).write_all(line.as_bytes()));
    }

    fn arm(&self, rules: Vec<Rule>) {
        if let Ok(mut held) = self.rules.lock() {
            *held = rules.into_iter().map(|rule| (rule, 0)).collect();
        }
    }

    /// Holds the caller until the harness lets it go.
    fn hold(&self) {
        while !self.root.control("go").exists() {
            std::thread::sleep(POLL);
        }
    }

    /// The action that a rule gives for this call, if any.
    fn action(&self, call: &str, item: &str) -> Option<Action> {
        let mut rules = self.rules.lock().ok()?;
        let mut found = None;
        for (rule, seen) in rules.iter_mut() {
            let waits = rule.after.is_some();
            if waits || !call.starts_with(&rule.call) || !item.contains(&rule.item) {
                continue;
            }
            *seen += 1;
            let strikes = *seen > rule.skip && *seen - rule.skip <= rule.times;
            if strikes && found.is_none() {
                found = Some(rule.action);
            }
        }
        drop(rules);
        found.filter(|_| !self.root.control("healed").exists())
    }

    fn strike(&self, call: &str, item: &str) -> Result<(), Refusal> {
        let refusal = match self.action(call, item) {
            None => return Ok(()),
            Some(Action::Pause) => {
                self.write(&format!("paused {call} {item}"));
                self.hold();
                return Ok(());
            }
            Some(Action::Refuse(refusal)) => refusal,
            Some(Action::FullButForReserve) if self.reserve_spent.load(Ordering::SeqCst) => {
                return Ok(());
            }
            Some(Action::FullButForReserve) => Refusal::Full,
        };
        self.write(&format!("refused {call} {item}"));
        Err(refusal)
    }
}

impl Probe for Recording {
    fn before<'a>(&'a self, call: &'a str, item: &'a str) -> LocalFuture<'a, Result<(), Refusal>> {
        self.write(&format!("call {call} {item}"));
        if call == "reserve" {
            self.reserve_spent.store(item == "0", Ordering::SeqCst);
        }
        Box::pin(std::future::ready(self.strike(call, item)))
    }

    fn note(&self, line: &str) {
        self.write(line);
    }

    fn piece(&self) -> usize {
        self.piece
    }
}

impl Recorder for Recording {
    fn note(&self, line: &str) {
        self.write(line);
        // A rule can hold the runtime at a line of its own, such as inside a launch.
        let _: Result<(), Refusal> = self.strike(line, "");
    }
}

impl Edge for Recording {
    fn log(&self, line: &str) {
        Recorder::note(self, line);
        if let Ok(mut rules) = self.rules.lock() {
            for (rule, _) in rules.iter_mut() {
                rule.after.take_if(|after| line.starts_with(after.as_str()));
            }
        }
    }

    fn trap(&self) -> LocalFuture<'_, ()> {
        std::process::abort()
    }

    fn repeat_progress(&self, _: u64) {}

    fn hang(&self) -> LocalFuture<'_, ()> {
        self.hold();
        Box::pin(std::future::ready(()))
    }

    fn wait(&self, milliseconds: u64) -> LocalFuture<'_, ()> {
        std::thread::sleep(Duration::from_millis(milliseconds));
        Box::pin(std::future::ready(()))
    }
}

/// Shares one recording between the traits that want it behind an `Rc`.
struct Shared(Arc<Recording>);

impl Probe for Shared {
    fn before<'a>(&'a self, call: &'a str, item: &'a str) -> LocalFuture<'a, Result<(), Refusal>> {
        self.0.before(call, item)
    }

    fn note(&self, line: &str) {
        Probe::note(self.0.as_ref(), line);
    }

    fn piece(&self) -> usize {
        self.0.piece()
    }
}

/// Makes what carries out the act `compute`, in every process of a test program that sets it.
pub static COMPUTE: std::sync::OnceLock<fn() -> Rc<dyn Compute>> = std::sync::OnceLock::new();

impl Edge for Shared {
    fn healed(&self) -> bool {
        self.0.root.control("healed").exists()
    }

    fn compute(&self) -> Option<Rc<dyn Compute>> {
        COMPUTE.get().map(|make| make())
    }

    fn log(&self, line: &str) {
        self.0.log(line);
    }

    fn trap(&self) -> LocalFuture<'_, ()> {
        self.0.trap()
    }

    fn repeat_progress(&self, units: u64) {
        self.0.repeat_progress(units);
    }

    fn hang(&self) -> LocalFuture<'_, ()> {
        self.0.hang()
    }

    fn wait(&self, milliseconds: u64) -> LocalFuture<'_, ()> {
        self.0.wait(milliseconds)
    }
}

// ---- Mock memory

/// Heap memory from the runtime, and a mock native library and accelerator that keep what the harness withholds.
struct MockMemory {
    heap: HostMemory,
    held: Arc<AtomicU64>,
    withheld: Vec<MemoryKind>,
    recording: Arc<Recording>,
}

struct MockBlock {
    inner: Option<Box<dyn Allocation>>,
    kind: MemoryKind,
    bytes: u64,
    held: Arc<AtomicU64>,
    withheld: bool,
    recording: Arc<Recording>,
}

impl Memory for MockMemory {
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        // A rule can refuse memory, as a host does that is slow to take it back.
        let item = format!("{kind} {bytes}");
        self.recording.strike("memory", &item).ok()?;
        let inner = if kind == MemoryKind::Heap {
            let mut block = self.heap.allocate(kind, bytes)?;
            if let Some(bytes) = block.bytes() {
                bytes.fill(1);
            }
            Some(block)
        } else {
            self.held.fetch_add(bytes, Ordering::SeqCst);
            None
        };
        self.recording.write(&format!("allocate {kind} {bytes}"));
        Some(Box::new(MockBlock {
            inner,
            kind,
            bytes,
            held: Arc::clone(&self.held),
            withheld: self.withheld.contains(&kind),
            recording: Arc::clone(&self.recording),
        }))
    }
}

impl Allocation for MockBlock {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        self.inner.as_mut().and_then(|inner| inner.bytes())
    }
}

impl Drop for MockBlock {
    fn drop(&mut self) {
        let (kind, bytes) = (self.kind, self.bytes);
        if self.withheld {
            self.recording.write(&format!("withhold {kind} {bytes}"));
            return;
        }
        if self.inner.take().is_none() {
            self.held.fetch_sub(bytes, Ordering::SeqCst);
        }
        self.recording.write(&format!("release {kind} {bytes}"));
    }
}

// ---- The application

/// The arguments that turn this program into the application, a helper, or a measuring process.
pub const APP: &str = "--app";
pub const HELPER: &str = "--helper";
pub const MEASURE: &str = "--measure";

/// The folder in which the application of a mobile host passes on the system's notices, if one started this program (`hosted.rs`).
pub fn notices() -> Option<PathBuf> {
    std::env::var_os("PHOTO_TO_SOLID_NOTICES").map(PathBuf::from)
}

pub fn load(path: &Path) -> Result<Scenario, String> {
    let text = fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&text).map_err(|error| error.to_string())
}

/// The storage of a test, with a recorder beneath it.
fn storage(root: &Root, recording: &Arc<Recording>) -> NativeStorage {
    let folders = Folders {
        durable: root.durable(),
        purgeable: root.cache(),
        user_visible: false,
    };
    NativeStorage::new(folders).watched(Rc::new(Shared(Arc::clone(recording))))
}

fn parts(
    root: &Root,
    scenario: &Scenario,
    recording: &Arc<Recording>,
    held: Arc<AtomicU64>,
) -> Parts {
    let mapping = if scenario.mapping {
        Mapping::On
    } else {
        Mapping::Off
    };
    Parts {
        storage: storage(root, recording).mapped(mapping),
        workshop: scenario.workshop(Rc::new(Shared(Arc::clone(recording)))),
        memory: Rc::new(MockMemory {
            heap: HostMemory::new(Arc::clone(&held)),
            held,
            withheld: scenario.withheld.clone(),
            recording: Arc::clone(recording),
        }),
    }
}

/// Runs a helper process: `--helper <root> <scenario> <lock>`.
pub fn helper_main(root: Root, path: &Path, lock: &str) -> Result<(), String> {
    let scenario = load(path)?;
    let recording =
        Recording::new(root.clone(), scenario.piece).map_err(|error| error.to_string())?;
    let recording = Arc::new(recording);
    recording.arm(boundary_rules(&scenario));
    let locks = FileLocks::new(root.locks());
    helper::run(&locks, lock, scenario.chunk, |held| {
        parts(&root, &scenario, &recording, held)
    })
}

/// The host's own isolation: a process, except on iOS.
const fn native_isolation() -> Isolation {
    if cfg!(target_os = "ios") {
        Isolation::Thread
    } else {
        Isolation::Boundary
    }
}

/// Runs the application: `--app <root> <scenario> <number>`.
pub fn app_main(root: Root, path: &Path, number: &str) -> Result<(), String> {
    let text = |error: std::io::Error| error.to_string();
    let scenario = load(path)?;
    let recording = Arc::new(Recording::new(root.clone(), scenario.piece).map_err(text)?);
    let build = {
        let (root, scenario) = (root.clone(), scenario.clone());
        let recording = Arc::clone(&recording);
        Arc::new(move |held| parts(&root, &scenario, &recording, held))
    };
    let [heartbeat, _, _, tick] = scenario.limits;
    let isolation = scenario.isolation.unwrap_or(native_isolation());
    let host = NativeHost::new(Setup {
        build,
        helper: std::env::current_exe().map_err(text)?,
        helper_arguments: vec![
            HELPER.to_owned(),
            root.0.display().to_string(),
            path.display().to_string(),
        ],
        locks: root.locks(),
        locks_work: scenario.locks,
        isolation,
        decoder_isolation: scenario.decoder.unwrap_or(isolation),
        chunk_max: scenario.chunk,
        tick: Duration::from_millis(tick),
        cancel_interval: CANCEL_INTERVAL,
        exit_limit: Duration::from_millis(heartbeat),
        recorder: Arc::clone(&recording) as Arc<dyn Recorder>,
    })?;
    let remote = host.remote();
    let cancel = root.control(&format!("cancel-{number}"));
    let background = notices().map(|folder| folder.join("hidden"));
    std::thread::spawn(move || {
        let mut hidden = false;
        loop {
            if cancel.exists() && fs::remove_file(&cancel).is_ok() {
                remote.cancel();
            }
            if background.as_ref().is_some_and(|flag| flag.exists()) != hidden {
                hidden = !hidden;
                remote.background(hidden);
            }
            std::thread::sleep(POLL);
        }
    });
    // Without a helper process the boundaries are threads of this one, so their rules are armed here with the orchestrator's.
    let threaded = if matches!(isolation, Isolation::Thread) {
        boundary_rules(&scenario)
    } else {
        Vec::new()
    };
    let platform = Native {
        root,
        recording,
        threaded,
        host: Rc::new(host),
    };
    pollster::block_on(run_scenario(&platform, &scenario));
    Ok(())
}

struct Native {
    root: Root,
    recording: Arc<Recording>,
    host: Rc<NativeHost>,
    /// The rules of the scenario for its boundaries, where these are threads of this process.
    threaded: Vec<Rule>,
}

/// A hand-over destination that keeps what it is given for the harness to look at.
struct Picker {
    root: Root,
    recording: Arc<Recording>,
}

impl Picker {
    fn step(
        &self,
        call: &str,
        name: &str,
        act: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<(), String> {
        let call = format!("hand over {call}");
        self.recording.write(&format!("call {call} {name}"));
        let refused = self.recording.strike(&call, name);
        let shown = |error: &dyn std::fmt::Display| {
            format!("{}: {error}", self.root.destination().display())
        };
        refused.map_err(|refusal| shown(&format!("{refusal:?}")))?;
        act().map_err(|error| shown(&error))
    }
}

impl HandOver for Picker {
    fn begin<'a>(&'a self, name: &'a str, _: u64) -> DestinationFuture<'a, ()> {
        let path = self.root.destination().join(name);
        Box::pin(async move { self.step("begin", name, || File::create(path).map(drop)) })
    }

    fn append<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> DestinationFuture<'a, ()> {
        let path = self.root.destination().join(name);
        Box::pin(async move {
            self.step("append", name, || {
                OpenOptions::new().append(true).open(path)?.write_all(bytes)
            })
        })
    }

    fn finish<'a>(&'a self, name: &'a str) -> DestinationFuture<'a, ()> {
        Box::pin(async move { self.step("finish", name, || Ok(())) })
    }
}

struct FileSink(File);

impl Sink for FileSink {
    fn write<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), String>> {
        let written = self.0.write_all(bytes).map_err(|error| error.to_string());
        Box::pin(std::future::ready(written))
    }
}

struct FileSource(Result<File, String>);

impl Source for FileSource {
    fn read(&mut self, length: usize) -> LocalFuture<'_, Result<Vec<u8>, String>> {
        let read = self
            .0
            .as_mut()
            .map_err(|error| error.clone())
            .and_then(|file| {
                let mut bytes = vec![0; length];
                file.read_exact(&mut bytes)
                    .map_err(|error| error.to_string())?;
                Ok(bytes)
            });
        Box::pin(std::future::ready(read))
    }

    fn at_end(&mut self) -> LocalFuture<'_, Result<bool, String>> {
        let read = self
            .0
            .as_mut()
            .map_err(|error| error.clone())
            .and_then(|file| {
                let read = file.read(&mut [0]).map_err(|error| error.to_string())?;
                Ok(read == 0)
            });
        Box::pin(std::future::ready(read))
    }
}

impl Platform for Native {
    fn host(&self) -> Rc<dyn Host> {
        Rc::clone(&self.host) as Rc<dyn Host>
    }

    fn edge(&self) -> Rc<dyn Edge> {
        Rc::new(Shared(Arc::clone(&self.recording)))
    }

    fn destination(&self, by_hand_over: bool) -> Place {
        if by_hand_over {
            return Place::HandOver(Rc::new(Picker {
                root: self.root.clone(),
                recording: Arc::clone(&self.recording),
            }));
        }
        let probe = Rc::new(Shared(Arc::clone(&self.recording)));
        Place::Folder(Rc::new(
            UserFolder::new(self.root.destination()).watched(probe),
        ))
    }

    fn sink(&self) -> Box<dyn Sink> {
        match File::create(self.root.bundle()) {
            Ok(file) => Box::new(FileSink(file)),
            Err(error) => Box::new(NoSink(error.to_string())),
        }
    }

    fn source(&self) -> Box<dyn Source> {
        Box::new(FileSource(
            File::open(self.root.bundle()).map_err(|error| error.to_string()),
        ))
    }

    fn heal(&self) {
        drop(fs::write(self.root.control("healed"), ""));
    }

    fn arm(&self, mut rules: Vec<Rule>) {
        rules.extend(self.threaded.iter().cloned());
        self.recording.arm(rules);
    }

    fn flip<'a>(&'a self, key: &'a Key, byte: usize) -> LocalFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(flip(
            &path_of(&self.root, key.as_str()),
            Some(byte),
        )))
    }

    fn reset_peak(&self) {
        let used = USED.load(Ordering::SeqCst);
        BASE.store(used, Ordering::SeqCst);
        MOST.store(used, Ordering::SeqCst);
    }

    fn peak(&self) -> u64 {
        MOST.load(Ordering::SeqCst)
            .saturating_sub(BASE.load(Ordering::SeqCst)) as u64
    }

    fn own_case<'a>(&'a self, case: &'a str) -> LocalFuture<'a, Result<(), String>> {
        Box::pin(async move {
            match case {
                "mapping" => self.mapping().await,
                "mapping_policy" => self.mapping_policy().await,
                "too_large" => self.too_large().await,
                "allocated" => self.allocated().await,
                case => Err(format!("no case {case}")),
            }
        })
    }

    fn hold(&self) -> LocalFuture<'_, ()> {
        self.recording.hold();
        Box::pin(std::future::ready(()))
    }
}

/// A bundle file that could not be created, which its first write reports.
struct NoSink(String);

impl Sink for NoSink {
    fn write<'a>(&'a mut self, _: &'a [u8]) -> LocalFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Err(self.0.clone())))
    }
}

/// The path of a stored item.
pub fn path_of(root: &Root, key: &str) -> PathBuf {
    if key.starts_with("weights/") {
        root.cache().join(key)
    } else {
        root.durable().join(key)
    }
}

/// Changes one bit of a file, in the middle unless a byte is named.
pub fn flip(path: &Path, byte: Option<usize>) -> Result<(), String> {
    let mut bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let byte = byte.unwrap_or(bytes.len() / 2);
    let slot = bytes
        .get_mut(byte)
        .ok_or_else(|| format!("no byte {byte}"))?;
    *slot ^= 1;
    fs::write(path, bytes).map_err(|error| error.to_string())
}

// ---- Cases that only native hosts have

fn shown(error: impl ToString) -> String {
    error.to_string()
}

impl Native {
    fn area() -> Result<AreaId, String> {
        AreaId::try_from("case".to_owned()).map_err(shown)
    }

    /// Stores `bytes` as a blob and returns its key.
    async fn publish(&self, storage: &NativeStorage, bytes: &[u8]) -> Result<Key, String> {
        let area = storage.area(&Self::area()?);
        let digest = self.host.digest().digest(bytes).await?;
        let key = Key::blob(core_contracts::artefact::ContentAddress::from_digest(
            digest,
        ));
        let staged = area.stage(&key, bytes.len() as u64).await.map_err(shown)?;
        area.append(staged, bytes).await.map_err(shown)?;
        area.flush(staged).await.map_err(shown)?;
        area.publish(&[staged]).await.map_err(shown)?;
        Ok(key)
    }

    /// The same item read as mapped and unmapped.
    async fn mapping(&self) -> Result<(), String> {
        let storage = storage(&self.root, &self.recording);
        for length in [1_usize, 4095, 4096, 4097, 1 << 20] {
            let bytes: Vec<u8> = (0..length).map(|index| (index * 31 % 251) as u8).collect();
            let key = self.publish(&storage, &bytes).await?;
            let area = Self::area()?;
            let mapped = storage
                .clone()
                .mapped(Mapping::On)
                .area(&area)
                .map(&key)
                .await;
            let mapped = mapped.map_err(shown)?.ok_or("the item was not mapped")?;
            let unmapped = storage.area(&area).read(&key).await.map_err(shown)?;
            if unmapped.as_deref() != Some(&*mapped) || *mapped != bytes[..] {
                return Err(format!("{length} bytes differ"));
            }
        }
        Ok(())
    }

    async fn is_mapped(&self, storage: &NativeStorage, key: &Key) -> Result<bool, String> {
        let area = storage.clone().mapped(Mapping::On).area(&Self::area()?);
        area.map(key)
            .await
            .map(|chunk| chunk.is_some())
            .map_err(shown)
    }

    async fn mapping_policy(&self) -> Result<(), String> {
        let base = storage(&self.root, &self.recording);
        let key = self.publish(&base, b"a committed artefact").await?;
        let path = path_of(&self.root, key.as_str());
        if !self.is_mapped(&base, &key).await? {
            return Err("a private committed artefact is not mapped".to_owned());
        }
        for class in [
            StorageClass::Removable,
            StorageClass::Networked,
            StorageClass::Unknown,
        ] {
            if self.is_mapped(&base.clone().taken_for(class), &key).await? {
                return Err(format!("mapped on {class:?} storage"));
            }
        }
        let mut folders = base.folders().clone();
        folders.user_visible = true;
        let visible = NativeStorage::new(folders);
        if self.is_mapped(&visible, &key).await? {
            return Err("mapped on user-visible storage".to_owned());
        }
        // An uncommitted item has no key that could be mapped.
        let area = base.clone().mapped(Mapping::On).area(&Self::area()?);
        let address = self.host.digest().digest(b"uncommitted").await?;
        let unborn = Key::blob(core_contracts::artefact::ContentAddress::from_digest(
            address,
        ));
        let staged = area.stage(&unborn, 11).await.map_err(shown)?;
        area.append(staged, b"uncommitted").await.map_err(shown)?;
        if area.map(&unborn).await.map_err(shown)?.is_some() {
            return Err("an uncommitted item was mapped".to_owned());
        }
        if area.read_staged(staged).await.map_err(shown)? != b"uncommitted" {
            return Err("an uncommitted item does not read back".to_owned());
        }
        let mapped = store_native::mapping::map_read_only(&path).map_err(shown)?;
        if mapped.make_mut().is_ok() {
            return Err("a mapping became writable".to_owned());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode =
                |path: &Path| fs::metadata(path).map(|found| found.permissions().mode() & 0o777);
            let folder = path.parent().ok_or("no folder")?;
            if mode(&path).map_err(shown)? != 0o600 || mode(folder).map_err(shown)? != 0o700 {
                return Err("the store made an item that others can open".to_owned());
            }
            for (opened, wide, narrow) in [(path.as_path(), 0o644, 0o600), (folder, 0o755, 0o700)] {
                fs::set_permissions(opened, fs::Permissions::from_mode(wide)).map_err(shown)?;
                if self.is_mapped(&base, &key).await? {
                    return Err(format!(
                        "mapped although others can open {}",
                        opened.display()
                    ));
                }
                fs::set_permissions(opened, fs::Permissions::from_mode(narrow)).map_err(shown)?;
            }
        }
        #[cfg(windows)]
        {
            let elsewhere = Path::new("C:\\Users\\Public\\photo-to-solid-test");
            let folders = Folders {
                durable: elsewhere.to_owned(),
                purgeable: elsewhere.to_owned(),
                user_visible: false,
            };
            let open = NativeStorage::new(folders);
            let key = self.publish(&open, b"a public artefact").await?;
            let mapped = self.is_mapped(&open, &key).await?;
            fs::remove_dir_all(elsewhere).map_err(shown)?;
            if mapped {
                return Err("mapped outside the user's profile".to_owned());
            }
        }
        Ok(())
    }

    /// More than the disk can hold is refused before the first write.
    async fn too_large(&self) -> Result<(), String> {
        let area = storage(&self.root, &self.recording).area(&Self::area()?);
        let key = Key::blob(core_contracts::artefact::ContentAddress::from_digest(
            [9; 32],
        ));
        // No file system that a test runs on has an exbibyte free.
        match area.stage(&key, 1 << 60).await {
            Err(StorageError::Exhausted) => Ok(()),
            other => Err(format!("a full disk gave {other:?}")),
        }
    }

    async fn allocated(&self) -> Result<(), String> {
        let storage = storage(&self.root, &self.recording);
        self.publish(&storage, &vec![5; 3 << 20]).await.map(drop)
    }
}
