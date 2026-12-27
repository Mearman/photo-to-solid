//! The application side.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use artefact_store::conformance::Outcome;
use artefact_store::probe::{Probe, Refusal};
use artefact_store::storage::Key;
use core_contracts::LocalFuture;
use core_contracts::names::MemoryKind;
use core_contracts::stage::Allocation;
use js_sys::{Array, Function, Promise};
use orchestrator::bundle::{Sink, Source};
use orchestrator::host::Host;
use orchestrator::worker::Memory;
use runtime_testkit::mocks::{Compute, Edge};
use runtime_testkit::scenario::{
    Action, Place, Platform, Rule, Scenario, boundary_rules, run as run_scenario,
};
use stage_runtime::web::host::{Remote, Setup, WebHost};
use stage_runtime::web::memory::WebMemory;
use stage_runtime::web::page::{Persistence, request_persistence};
use stage_runtime::web::{Parts, Recorder, boundary};
use store_web::delivery::Download;
use store_web::digest::WebDigest;
use store_web::storage::WebStorage;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::compute::{Surrounding, WebCompute};

// ---- Memory of the worker

struct Counted;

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

/// Starts to measure the memory of this worker's module.
pub fn reset_peak() {
    let used = USED.load(Ordering::SeqCst);
    BASE.store(used, Ordering::SeqCst);
    MOST.store(used, Ordering::SeqCst);
}

/// The most bytes that the module held since [`reset_peak`], above what it held then.
pub fn peak() -> u64 {
    let most = MOST.load(Ordering::SeqCst);
    most.saturating_sub(BASE.load(Ordering::SeqCst)) as u64
}

/// Runs a kernel worker of the CPU backend.
///
/// # Errors
/// Returns the browser's error.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub fn kernel_main() -> Result<(), JsValue> {
    compute_backend::cpu::web::kernel_worker()
}

#[global_allocator]
static ALLOCATOR: Counted = Counted;

// ---- What the worker's script gives

#[wasm_bindgen]
extern "C" {
    /// The worker's script, which owns the channel to the harness.
    pub type Script;

    /// Adds a line to the log, with the time at which it was written.
    #[wasm_bindgen(method)]
    fn log(this: &Script, line: &str);

    /// Resolves once the harness has let the application go on.
    #[wasm_bindgen(method)]
    fn go(this: &Script) -> Promise;

    /// Whether every injected error has ended.
    #[wasm_bindgen(method)]
    fn healed(this: &Script) -> bool;

    /// Ends every injected error in every worker.
    #[wasm_bindgen(method)]
    fn heal(this: &Script);

    /// Blocks the worker's thread for good.
    #[wasm_bindgen(method)]
    fn block(this: &Script);

    /// Hands a file to the page, which downloads it.
    #[wasm_bindgen(method)]
    fn download(this: &Script, name: &str, blob: &web_sys::Blob);

    /// The address of the module that starts a boundary's worker of this application.
    #[wasm_bindgen(method, getter)]
    fn boundary(this: &Script) -> String;

    /// The address of the script that starts a kernel worker of this application.
    #[wasm_bindgen(method, getter)]
    fn kernels(this: &Script) -> String;

    /// The touch points that the page has seen.
    #[wasm_bindgen(method, getter)]
    fn touches(this: &Script) -> u32;

    /// Whether a desktop engine is made to count as mobile.
    #[wasm_bindgen(method, getter, js_name = countsAsMobile)]
    fn counts_as_mobile(this: &Script) -> bool;

    /// Calls the function with each word of the harness: `cancel`, `lose`, `hidden`, or `visible`.
    #[wasm_bindgen(method)]
    fn listen(this: &Script, heard: &Function);

    /// Opens the file in which bundles are kept, for reading or for writing.
    #[wasm_bindgen(method)]
    fn bundle(this: &Script, write: bool) -> Promise;
}

/// The recorder of one worker.
struct Recording {
    script: Script,
    rules: RefCell<Vec<(Rule, u64)>>,
    reserve_spent: Cell<bool>,
    piece: usize,
}

impl Recording {
    fn new(script: Script, scenario: &Scenario, rules: Vec<Rule>) -> Rc<Self> {
        let recording = Rc::new(Self {
            script,
            rules: RefCell::default(),
            reserve_spent: Cell::new(false),
            piece: scenario.piece.unwrap_or(usize::MAX),
        });
        recording.arm(rules);
        recording
    }

    fn arm(&self, rules: Vec<Rule>) {
        self.rules
            .replace(rules.into_iter().map(|rule| (rule, 0)).collect());
    }

    fn action(&self, call: &str, item: &str) -> Option<Action> {
        let mut found = None;
        for (rule, seen) in self.rules.borrow_mut().iter_mut() {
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
        found.filter(|_| !self.script.healed())
    }

    async fn strike(&self, call: &str, item: &str) -> Result<(), Refusal> {
        let refusal = match self.action(call, item) {
            None => return Ok(()),
            Some(Action::Pause) => {
                self.script.log(&format!("paused {call} {item}"));
                drop(JsFuture::from(self.script.go()).await);
                return Ok(());
            }
            Some(Action::Refuse(refusal)) => refusal,
            Some(Action::FullButForReserve) if self.reserve_spent.get() => return Ok(()),
            Some(Action::FullButForReserve) => Refusal::Full,
        };
        self.script.log(&format!("refused {call} {item}"));
        Err(refusal)
    }
}

/// The recorder behind the traits that want one.
#[derive(Clone)]
struct Shared(Rc<Recording>);

impl Probe for Shared {
    fn before<'a>(&'a self, call: &'a str, item: &'a str) -> LocalFuture<'a, Result<(), Refusal>> {
        self.0.script.log(&format!("call {call} {item}"));
        if call == "reserve" {
            self.0.reserve_spent.set(item == "0");
        }
        Box::pin(self.0.strike(call, item))
    }

    fn note(&self, line: &str) {
        self.0.script.log(line);
    }

    fn piece(&self) -> usize {
        self.0.piece
    }
}

impl Recorder for Shared {
    fn note<'a>(&'a self, line: &'a str) -> LocalFuture<'a, ()> {
        self.0.script.log(line);
        Box::pin(async move {
            let _: Result<(), Refusal> = self.0.strike(line, "").await;
        })
    }
}

impl Edge for Shared {
    fn healed(&self) -> bool {
        self.0.script.healed()
    }

    fn compute(&self) -> Option<Rc<dyn Compute>> {
        Some(Rc::new(WebCompute(Surrounding {
            kernels: self.0.script.kernels(),
            touch_points: self.0.script.touches(),
            counts_as_mobile: self.0.script.counts_as_mobile(),
        })))
    }

    fn log(&self, line: &str) {
        self.0.script.log(line);
        for (rule, _) in self.0.rules.borrow_mut().iter_mut() {
            rule.after.take_if(|after| line.starts_with(after.as_str()));
        }
    }

    fn reached<'a>(&'a self, line: &'a str) -> LocalFuture<'a, ()> {
        Edge::log(self, line);
        Box::pin(async move {
            let _: Result<(), Refusal> = self.0.strike(line, "").await;
        })
    }

    /// A trap of the module, as native code compiled to it makes.
    fn trap(&self) -> LocalFuture<'_, ()> {
        core::arch::wasm32::unreachable()
    }

    fn repeat_progress(&self, _: u64) {}

    fn hang(&self) -> LocalFuture<'_, ()> {
        self.0.script.block();
        Box::pin(std::future::ready(()))
    }

    fn wait(&self, milliseconds: u64) -> LocalFuture<'_, ()> {
        Box::pin(async move { sleep(milliseconds).await })
    }
}

/// Lets time pass without blocking the worker.
pub async fn sleep(milliseconds: u64) {
    let turn = Promise::new(&mut |resolve, _| {
        let global = js_sys::global();
        let timer = js_sys::Reflect::get(&global, &"setTimeout".into());
        if let Ok(timer) = timer.and_then(JsCast::dyn_into::<Function>) {
            drop(timer.call2(&global, &resolve, &(milliseconds as f64).into()));
        }
    });
    drop(JsFuture::from(turn).await);
}

struct MockMemory {
    recording: Shared,
}

struct MockBlock {
    inner: Option<Box<dyn Allocation>>,
    kind: MemoryKind,
    bytes: u64,
    recording: Shared,
}

impl Memory for MockMemory {
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        // A rule can refuse memory, as a browser does that is slow to take it back.
        let item = format!("{kind} {bytes}");
        if self.recording.0.action("memory", &item).is_some() {
            Probe::note(&self.recording, &format!("refused memory {item}"));
            return None;
        }
        let inner = match kind {
            MemoryKind::Heap => Some(WebMemory.allocate(kind, bytes)?),
            _ => None,
        };
        Probe::note(&self.recording, &format!("allocate {kind} {bytes}"));
        Some(Box::new(MockBlock {
            inner,
            kind,
            bytes,
            recording: self.recording.clone(),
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
        let line = format!("release {} {}", self.kind, self.bytes);
        Probe::note(&self.recording, &line);
    }
}

// ---- The entry points

fn load(scenario: &str) -> Result<Scenario, JsValue> {
    serde_json::from_str(scenario).map_err(|error| error.to_string().into())
}

/// What the page does before it starts the application's worker: asks for persistent storage, and returns the event that the shell would show, if any.
///
/// # Errors
/// Returns the browser's error.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn prepare_page() -> Result<Option<String>, JsValue> {
    let asked = request_persistence().await.map_err(JsValue::from)?;
    Ok((asked == Persistence::Refused).then(|| "persistence-refused".to_owned()))
}

/// Runs a stage's worker.
///
/// # Errors
/// Returns why the worker could not start.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn boundary_main(script: Script, scenario: String) -> Result<(), JsValue> {
    let scenario = load(&scenario)?;
    let recording = Shared(Recording::new(script, &scenario, boundary_rules(&scenario)));
    let digest = Rc::new(WebDigest::watched(Rc::new(recording.clone())));
    let build = async |_: &orchestrator::host::Assignment| {
        let storage = WebStorage::open(Some(Rc::new(recording.clone()))).await;
        Ok(Parts {
            storage: storage.map_err(|error| error.to_string())?,
            workshop: scenario.workshop(Rc::new(recording.clone())),
            memory: Rc::new(MockMemory {
                recording: recording.clone(),
            }),
        })
    };
    boundary::run(build, digest, scenario.chunk)
        .await
        .map_err(JsValue::from)
}

/// Runs the application.
///
/// # Errors
/// Returns why it could not start.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn app_main(script: Script, scenario: String) -> Result<(), JsValue> {
    let scenario = load(&scenario)?;
    let recording = Shared(Recording::new(script, &scenario, Vec::new()));
    // The refusal of the trial file strikes while the storage opens, before the scenario's first step.
    let early = scenario
        .rules
        .iter()
        .filter(|rule| rule.call == "try handle");
    recording.0.arm(early.cloned().collect());
    let storage = WebStorage::open(Some(Rc::new(recording.clone()))).await;
    let storage = storage.map_err(|error| error.to_string())?;
    if storage
        .is_empty()
        .await
        .map_err(|error| error.to_string())?
    {
        // The shell offers to import a bundle on this event, since a cleared origin looks like a first launch.
        recording.0.script.log("event bundle-import");
    }
    let tick = u32::try_from(scenario.limits[3]).unwrap_or(u32::MAX);
    let host = WebHost::new(Setup {
        script: recording.0.script.boundary(),
        storage: storage.clone(),
        digest: Rc::new(WebDigest::watched(Rc::new(recording.clone()))),
        locks_work: scenario.locks,
        tick,
        recorder: Rc::new(recording.clone()),
    });
    let host = Rc::new(host.await?);
    listen(&recording, host.remote(), Rc::clone(&host));
    let downloads = {
        let sender = recording.clone();
        Download::new(Box::new(move |name, blob| {
            sender.0.script.download(name, blob)
        }))
        .await?
    };
    let platform = Browser {
        downloads: Rc::new(downloads.watched(Rc::new(recording.clone()))),
        recording,
        host,
    };
    run_scenario(&platform, &scenario).await;
    Ok(())
}

fn listen(recording: &Shared, remote: Remote, host: Rc<WebHost>) {
    let log = recording.clone();
    let heard = Closure::<dyn FnMut(String)>::new(move |word: String| match word.as_str() {
        "cancel" => remote.cancel(),
        "lose" => host.lose_newest(),
        "hidden" => {
            log.0.script.log("background notice");
            remote.background(true);
        }
        "visible" => {
            log.0.script.log("foreground notice");
            remote.background(false);
        }
        _ => {}
    });
    recording
        .0
        .script
        .listen(heard.into_js_value().unchecked_ref());
}

struct Browser {
    recording: Shared,
    host: Rc<WebHost>,
    downloads: Rc<Download>,
}

/// The harness's file for bundles, as an object of the worker's script with `write`, `read`, and `ended`.
struct BundleFile(Result<JsValue, String>);

impl BundleFile {
    async fn call(&self, method: &str, argument: &JsValue) -> Result<JsValue, String> {
        let file = self.0.as_ref().map_err(Clone::clone)?;
        let text = |error: JsValue| store_web::reason(&error);
        let method = js_sys::Reflect::get(file, &method.into()).map_err(text)?;
        let method: Function = method.dyn_into().map_err(text)?;
        method.call1(file, argument).map_err(text)
    }
}

/// Opens the bundle's file at the first use, since a platform makes its sink without waiting.
struct LazyFile {
    recording: Shared,
    write: bool,
    file: Option<BundleFile>,
}

impl LazyFile {
    async fn open(&mut self) -> &BundleFile {
        if self.file.is_none() {
            let opened = JsFuture::from(self.recording.0.script.bundle(self.write)).await;
            self.file = Some(BundleFile(
                opened.map_err(|error| store_web::reason(&error)),
            ));
        }
        self.file
            .get_or_insert_with(|| BundleFile(Err("no file".to_owned())))
    }
}

impl Sink for LazyFile {
    fn write<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let copy = js_sys::Uint8Array::from(bytes);
            self.open().await.call("write", &copy).await.map(drop)
        })
    }
}

impl Source for LazyFile {
    fn read(&mut self, length: usize) -> LocalFuture<'_, Result<Vec<u8>, String>> {
        Box::pin(async move {
            let read = self
                .open()
                .await
                .call("read", &(length as f64).into())
                .await?;
            let read = js_sys::Uint8Array::new(&read).to_vec();
            if read.len() == length {
                Ok(read)
            } else {
                Err("the stream ends too early".to_owned())
            }
        })
    }

    fn at_end(&mut self) -> LocalFuture<'_, Result<bool, String>> {
        Box::pin(async move {
            let ended = self.open().await.call("ended", &JsValue::UNDEFINED).await?;
            Ok(ended.is_truthy())
        })
    }
}

impl Platform for Browser {
    fn host(&self) -> Rc<dyn Host> {
        Rc::clone(&self.host) as Rc<dyn Host>
    }

    fn edge(&self) -> Rc<dyn Edge> {
        Rc::new(self.recording.clone())
    }

    /// A browser has no folder in which a file can be renamed.
    fn destination(&self, _: bool) -> Place {
        Place::HandOver(Rc::clone(&self.downloads) as _)
    }

    fn sink(&self) -> Box<dyn Sink> {
        Box::new(LazyFile {
            recording: self.recording.clone(),
            write: true,
            file: None,
        })
    }

    fn source(&self) -> Box<dyn Source> {
        Box::new(LazyFile {
            recording: self.recording.clone(),
            write: false,
            file: None,
        })
    }

    fn heal(&self) {
        self.recording.0.script.heal();
    }

    fn arm(&self, rules: Vec<Rule>) {
        self.recording.0.arm(rules);
    }

    /// The browser's own tests drive whole applications from outside.
    fn own_case<'a>(&'a self, case: &'a str) -> LocalFuture<'a, Outcome> {
        Box::pin(std::future::ready(Err(format!("no case {case}"))))
    }

    fn flip<'a>(&'a self, key: &'a Key, byte: usize) -> LocalFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let arguments = Array::of2(&key.as_str().into(), &(byte as f64).into());
            let global = js_sys::global();
            let text = |error: JsValue| store_web::reason(&error);
            let flip = js_sys::Reflect::get(&global, &"flipStored".into()).map_err(text)?;
            let flip: Function = flip.dyn_into().map_err(text)?;
            let flipped: Promise = flip
                .apply(&global, &arguments)
                .map_err(text)?
                .unchecked_into();
            JsFuture::from(flipped).await.map(drop).map_err(text)
        })
    }

    fn reset_peak(&self) {
        let used = USED.load(Ordering::SeqCst);
        BASE.store(used, Ordering::SeqCst);
        MOST.store(used, Ordering::SeqCst);
        let _: u64 = store_web::take_held_peak();
    }

    /// Memory of the module and bytes that the browser holds for it. The two peaks need not coincide, so their sum is an upper bound.
    fn peak(&self) -> u64 {
        let own = MOST
            .load(Ordering::SeqCst)
            .saturating_sub(BASE.load(Ordering::SeqCst));
        own as u64 + store_web::take_held_peak()
    }

    fn hold(&self) -> LocalFuture<'_, ()> {
        Box::pin(async move { drop(JsFuture::from(self.recording.0.script.go()).await) })
    }
}
