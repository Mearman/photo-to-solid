//! The tests.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use compute_backend::cpu::CpuBackend;
use compute_backend::kernel::{Kernel, Operator, WeightPrecision};
use compute_backend::measure::{self, Workbench};
use compute_backend::meter::Meter;
use compute_backend::neural::providers::{Catalogue, Provider, Readiness, Registered, register};
use compute_backend::testing::{Faulty, Script, tile_bytes};
use compute_backend::weights::{Header, VERSION, WeightError};
use compute_backend::workload::{Case, Workload, weight_file};
use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, BackendRank, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall,
    KernelOutput,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::names::StageKind;
use core_contracts::version::ContractVersion;
use orchestrator::compute::TileBounds;
use orchestrator::dispatch::{Dispatcher, Permission};
use orchestrator::gate::{Gate, HostKey, Measured, Subject, Verdict};
use orchestrator::governor::{Bounds, EstimateBook, HostProbe, MemoryTelemetry};
use probe_native::{MonotonicClock, NativeProbe, operating_system};
use runtime_testkit::fixture::Order;
use runtime_testkit::rig::{Rig as _, complete, outcomes, stored_manifest};
use runtime_testkit::scenario::{Action, Rule, Scenario, Step};
use stage_runtime::native::measure::{FileJournal, ProcessMeasurer, finished, unit_done};

use crate::app::MEASURE;
use crate::common::{TILE_MIN, reference, run, text, tolerance, workload};
use crate::devices::{all, environment, gpus, may_lack_gpu, neural, open, portable, required};
use crate::rig::NativeRig;

/// Every test with its name.
pub const TESTS: &[(&str, fn())] = &[
    ("cpu_fallback_triggers", cpu_fallback_triggers),
    ("live_probes", live_probes),
    ("context_loss", context_loss),
    ("override_parity", override_parity),
    ("every_registered_kernel", every_registered_kernel),
    ("measured_peak", measured_peak),
    ("override_ratio", override_ratio),
    ("multicore_ratio", multicore_ratio),
    ("inflight_cap", inflight_cap),
    ("required_backends", required_backends),
    ("neural_paths", neural_paths),
    ("neural_path_used", neural_path_used),
    ("onnx_graphs", onnx_graphs),
    ("missing_runtime", missing_runtime),
    ("weight_version", weight_version),
    (ADDED, every_added_kernel),
];

/// The one test of the workload that [`ADDED_WORKLOAD`] holds. Every other one reads the named workload of `T-003`.
pub const ADDED: &str = "every_added_kernel";
/// The workload of the kernels that `T-008` adds.
pub const ADDED_WORKLOAD: &str = "tests/fixtures/compute/operators.json";

const LOWEST: &str = "computed geometry-reconstruction on cpu at minimum minimum";

fn limits() -> Limits {
    Limits::parse(&text("configs/limits.json")).unwrap()
}

/// A folder of a test, which goes with it.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let own = format!("photo-to-solid-native-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(own);
        drop(std::fs::remove_dir_all(&path));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// Runs a job in an application of its own, with the stages in helper processes or, on iOS, in threads. Returns its log and the outcome of its run.
fn job(name: &str, order: Order, heartbeat: u64) -> (Vec<String>, String) {
    let folder = Folder::new(name);
    let rig = NativeRig::new(folder.0.join("app")).unwrap();
    let mut scenario = Scenario::job(order, vec![Step::Run]);
    scenario.limits[0] = heartbeat;
    let log = pollster::block_on(complete(&rig, &scenario)).unwrap();
    let outcome = outcomes(&log).pop().unwrap_or_default();
    (log, outcome)
}

/// Longer than a device takes to start and to compute a tile on a loaded computer.
const PATIENT: u64 = 60_000;
/// Short enough to wait for, for a device that never answers.
const HASTY: u64 = 20_000;

fn scripted(name: &str, script: &str, heartbeat: u64) -> (Vec<String>, String) {
    let command = format!("compute:{script}");
    let order = Order::new().told(StageKind::Reconstruction, &command);
    job(name, order, heartbeat)
}

fn has(log: &[String], start: &str) -> bool {
    log.iter().any(|line| line.starts_with(start))
}

fn count(log: &[String], start: &str) -> usize {
    log.iter().filter(|line| line.starts_with(start)).count()
}

/// The script's device for a backend. A neural path has no convolution, so a GPU stand-in takes those.
fn device(name: &str) -> String {
    if neural().contains(&name) {
        format!("{name}+cpu")
    } else {
        name.to_owned()
    }
}

/// The backends that open here. Only an environment that assures no device may lack one.
fn present() -> Vec<&'static str> {
    let mut present = all();
    if may_lack_gpu() {
        present.retain(|name| neural().contains(name) || open(name, &Meter::new()).is_ok());
    }
    present
}

fn cpu_fallback_triggers() {
    for name in present() {
        let triggers = ["unavailable", "limits", "pipeline=1", "validation=1"];
        for trigger in triggers {
            let script = format!("{};{trigger}", device(name));
            let (log, outcome) = scripted("fallback", &script, PATIENT);
            assert_eq!(outcome, "completed", "{script}: {log:#?}");
            assert!(has(&log, LOWEST), "{script}: {log:#?}");
        }
    }
    if let Some(gpu) = gpus().first().filter(|gpu| present().contains(*gpu)) {
        let script = format!("{gpu};without=matmul-int8");
        let (log, outcome) = scripted("fallback", &script, PATIENT);
        assert_eq!(outcome, "completed", "{log:#?}");
        assert!(has(&log, LOWEST), "{log:#?}");
    }
}

/// The multiply-accumulate operations per second of a backend on one of the timing cases.
fn throughput(backend: &dyn ComputeBackend, case: &Case) -> u64 {
    let clock = MonotonicClock::new();
    let reduced = Workload {
        cases: Vec::new(),
        networks: Vec::new(),
        timing: vec![case.clone()],
    };
    let bench = Workbench {
        workload: &reduced,
        tolerance: &tolerance,
        clock: &clock,
        unit: &|| {},
    };
    pollster::block_on(bench.throughput(backend, case)).unwrap()
}

fn live_probes() {
    let case = workload().timing[3].clone();
    let own = case.clone();
    let rate = Rc::new(move || {
        let measured = throughput(&CpuBackend::new(), &own);
        Box::pin(std::future::ready(Some(measured))) as LocalFuture<'static, _>
    });
    #[cfg(not(target_os = "android"))]
    let probe = NativeProbe::new(rate);
    #[cfg(target_os = "android")]
    let probe = NativeProbe::new(crate::devices::application::manager(), rate);
    let free = || probe.free_memory();
    #[cfg(target_os = "android")]
    {
        // The harness makes the same call beside the probe. Other programs may take memory between the two, but seldom in each of several tries.
        let apart = (0..5).map(|_| {
            let own = crate::devices::application::available();
            own.abs_diff(free().expect("no figure came from ActivityManager"))
        });
        let apart = apart.min().unwrap();
        assert!(apart < 16 << 20, "the probe is {apart} bytes from the call");
    }
    let lacks_figure = cfg!(target_os = "ios") && free().is_none_or(|bytes| bytes == 0);
    if !lacks_figure {
        // The figure is that of the whole machine, and memory that other programs give back during a try hides part of its fall. The allocation is large for that, and a busy machine has many tries.
        let size = if cfg!(target_os = "android") {
            // The system ends an application that takes most of the emulator's memory.
            512 << 20
        } else {
            2usize << 30
        };
        let enough = size as u64 / 2;
        let mut fell = 0;
        for _ in 0..20 {
            let before = free().unwrap();
            let mut taken: Vec<u8> = Vec::with_capacity(size);
            // Every page is written with other bytes, so that the system can neither share nor compress it away.
            let mut number = 1u64;
            while taken.len() < size {
                number = number
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                taken.extend_from_slice(&number.to_le_bytes());
            }
            let after = free().unwrap();
            drop(std::hint::black_box(taken));
            fell = fell.max(before.saturating_sub(after));
            if fell >= enough {
                break;
            }
        }
        assert!(fell >= enough, "the figure fell by {fell} bytes");
    }

    let alone = pollster::block_on(probe.throughput()).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let cores = std::thread::available_parallelism().unwrap().get();
    let loaded = std::thread::scope(|scope| {
        for _ in 0..4 * cores {
            scope.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let loaded = throughput(&CpuBackend::new(), &case);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        loaded
    });
    println!("{loaded} operations a second under load, {alone} alone");
    assert!(loaded * 4 < alone * 3);

    // The budgets follow the probes, and whatever figures the harness gives in their place.
    let bounds = Bounds::read(&limits()).unwrap();
    let given = Rc::new(Cell::new(None));
    let seen = Rc::clone(&given);
    let own = probe.clone();
    let memory = Rc::new(move || {
        let free = own.free_memory();
        seen.set(free);
        free
    });
    let rate = Rc::new(|| Box::pin(std::future::ready(Some(12_345u64))) as LocalFuture<'static, _>);
    let live = NativeProbe::with(memory, rate);
    let budgets = pollster::block_on(bounds.measure(&live, &MemoryTelemetry::default()));
    let share = limits().scalar("memory_share_max", "ratio").unwrap();
    match given.get().filter(|bytes| *bytes > 0) {
        Some(bytes) => assert_eq!(budgets.memory, (bytes as f64 * share) as u64),
        None => assert_eq!(budgets.memory, bounds.inflight_cap),
    }
    let seconds = limits().scalar("stage_time_target", "seconds").unwrap();
    assert_eq!(budgets.work, (12_345.0 * seconds) as u64);
    for (free, rate) in [(1u64 << 30, 1u64 << 20), (1 << 34, 1 << 30)] {
        let rate_probe =
            Rc::new(move || Box::pin(std::future::ready(Some(rate))) as LocalFuture<'static, _>);
        let probe = NativeProbe::with(Rc::new(move || Some(free)), rate_probe);
        let budgets = pollster::block_on(bounds.measure(&probe, &MemoryTelemetry::default()));
        assert_eq!(budgets.memory, (free as f64 * share) as u64);
        assert_eq!(budgets.work, (rate as f64 * seconds) as u64);
    }
}

fn context_loss() {
    // A heavy stage that shares the application's process starts one memory tier lower.
    let (first, second) = if cfg!(target_os = "ios") {
        ("reduced", "minimum")
    } else {
        ("balanced", "reduced")
    };
    let mut devices: Vec<_> = present().into_iter().map(device).collect();
    devices.push("cpu".to_owned());
    for device in devices {
        let run = |faults: &str, heartbeat| {
            let script = format!("{device};{faults}");
            let (log, outcome) = scripted("loss", &script, heartbeat);
            assert_eq!(outcome, "completed", "{script}: {log:#?}");
            (log, script)
        };
        let (log, script) = run("lose=2", PATIENT);
        assert_eq!(count(&log, "reacquired"), 1, "{script}: {log:#?}");
        assert!(
            has(
                &log,
                &format!("computed geometry-reconstruction on gpu at {first} balanced")
            ),
            "{script}: {log:#?}"
        );
        let tiles: Vec<_> = log
            .iter()
            .filter(|line| line.starts_with("tile "))
            .collect();
        let once: BTreeSet<_> = tiles.iter().collect();
        assert_eq!(
            tiles.len(),
            once.len(),
            "{script}: a committed tile was computed again"
        );

        for faults in ["lose=2;reacquire=fail", "lose=1;lose=2"] {
            let (log, script) = run(faults, PATIENT);
            assert!(has(&log, LOWEST), "{script}: {log:#?}");
            assert!(!has(&log, "reused"), "{script}");
        }
        for (faults, heartbeat) in [("opaque=2", PATIENT), ("hang=2", HASTY)] {
            let (log, script) = run(faults, heartbeat);
            assert!(has(&log, LOWEST), "{script}: {log:#?}");
            // The first worker of the stage is gone before the stage runs again.
            let runs: Vec<_> = log
                .iter()
                .enumerate()
                .filter(|(_, line)| line.starts_with("run geometry-reconstruction"))
                .map(|(index, _)| index)
                .collect();
            let [first, second] = runs.as_slice() else {
                panic!("{script}: {log:#?}");
            };
            let between = &log[*first..*second];
            // A thread that returns with the error has ended, and only one that hangs is retired.
            let ended = match faults {
                _ if !cfg!(target_os = "ios") => "ended process",
                "hang=2" => "retired",
                _ => "ended thread",
            };
            assert!(
                between.iter().any(|line| line.contains(ended)),
                "{script}: {between:#?}"
            );
        }
    }
    // The marker names the CPU and both lowest tiers before anything runs there.
    let folder = Folder::new("marker");
    let rig = NativeRig::new(folder.0.join("app")).unwrap();
    let order = Order::new().told(StageKind::Reconstruction, "compute:cpu;lose=1;lose=2");
    let scenario = Scenario::job(order, vec![Step::Run]);
    let pause = Rule::new("on cpu", "", Action::Pause);
    let scenario = scenario.with(pause.clone()).with(pause.in_boundary());
    pollster::block_on(async {
        let app = rig.start(&scenario).await.unwrap();
        rig.wait(app, "paused on cpu", 0).await.unwrap();
        let marker = stored_manifest(&rig).await.unwrap().marker.unwrap();
        assert_eq!(marker.backend, "cpu");
        assert_eq!(marker.memory_tier, MemoryTier::Minimum);
        assert_eq!(marker.quality_tier, QualityTier::Minimum);
        rig.release().await.unwrap();
        rig.ended(app).await.unwrap();
    });
    // A re-acquisition that never settles counts as failed.
    let (log, outcome) = scripted("loss", "cpu;lose=2;reacquire=hang", HASTY);
    assert_eq!(outcome, "completed", "{log:#?}");
    assert!(has(&log, LOWEST) && !has(&log, "reacquired"), "{log:#?}");

    let (log, outcome) = scripted("loss", "cpu;stage-hang=2@gpu", HASTY);
    assert_eq!(outcome, "timed-out", "{log:#?}");
    let order = Order::new()
        .told(StageKind::Reconstruction, "compute:cpu;lose=2")
        .told(StageKind::Solidification, "compute:cpu;lose=2");
    let (log, outcome) = job("loss", order, PATIENT);
    assert_eq!(outcome, "completed", "{log:#?}");
    assert_eq!(count(&log, "reacquired"), 2);
    // A retry at a lower memory tier has no attempt left.
    let command = format!("compute:cpu;lose=1;oom=3@{first},compute:cpu;lose=1@{second}");
    let order = Order::new().told(StageKind::Reconstruction, &command);
    let (log, outcome) = job("loss", order, PATIENT);
    assert_eq!(outcome, "completed", "{log:#?}");
    assert_eq!(count(&log, "reacquired"), 1, "{log:#?}");
}

/// Runs every case that a backend registers and returns how far each kernel is at most from a reference, as a share of its tolerance.
fn shares(
    backend: &dyn ComputeBackend,
    reference: impl Fn(&Case) -> Vec<u8>,
) -> BTreeMap<String, f64> {
    let registered = backend.kernels();
    let workload = workload();
    let mut shares = BTreeMap::new();
    for case in workload
        .cases
        .iter()
        .filter(|case| registered.contains(&case.kernel))
    {
        let far = case.deviation(&run(backend, case), &reference(case));
        let bound = tolerance(case.kernel().unwrap().precision);
        let share: &mut f64 = shares.entry(case.kernel.clone()).or_default();
        *share = share.max(far / bound);
    }
    shares
}

/// The kernels that a verdict leaves on.
fn allowed(verdict: &Verdict) -> BTreeSet<String> {
    match verdict {
        Verdict::On(Permission::Only(kernels)) => kernels.clone(),
        Verdict::On(Permission::All) => panic!("the gate never allows what it has not compared"),
        Verdict::Off(_) => BTreeSet::new(),
    }
}

fn key(backend: &dyn ComputeBackend) -> HostKey {
    let device = backend.device();
    HostKey {
        build: env!("CARGO_PKG_VERSION").to_owned(),
        operating_system: operating_system().unwrap(),
        device: device.device,
        version: device.version,
    }
}

fn override_parity() {
    let portable = portable(&Meter::new());
    for name in present() {
        let native = required(name, &Meter::new());
        let by_cpu = shares(native.backend.as_ref(), |case| {
            run(&CpuBackend::new(), case)
        });
        assert!(
            by_cpu.values().all(|share| *share <= 1.0),
            "{name}: {by_cpu:?}"
        );
        if let Some(portable) = &portable {
            let by_portable = shares(native.backend.as_ref(), |case| {
                run(portable.backend.as_ref(), case)
            });
            assert!(
                by_portable.values().all(|share| *share <= 1.0),
                "{name}: {by_portable:?}"
            );
        }
    }

    // The gate keeps off what is made to leave its tolerance, against either reference, and what has no comparison inputs.
    let clock = MonotonicClock::new();
    let mut workload = workload();
    workload.timing.clear();
    let without = workload.cases.pop().unwrap().kernel;
    let bench = Workbench {
        workload: &workload,
        tolerance: &tolerance,
        clock: &clock,
        unit: &|| {},
    };
    let limits = limits();
    let mut names = present();
    if portable.is_some() {
        names.push("wgpu");
    }
    for name in names {
        let native = required(name, &Meter::new());
        let subject = match name {
            "wgpu" => Subject::Portable(name.to_owned()),
            _ => Subject::Native(name.to_owned()),
        };
        let cpu: Rc<dyn ComputeBackend> = Rc::new(CpuBackend::new());
        let quiet: Rc<dyn Fn(&str)> = Rc::new(|_: &str| {});
        let far = Script::parse("x;distort=1100").unwrap();
        let far: Rc<dyn ComputeBackend> = Rc::new(Faulty::new(
            Rc::clone(&native.backend),
            &far,
            Rc::clone(&quiet),
        ));
        // A portable backend that is off by itself, beside which a correct override is too far.
        let skewed = Script::parse("x;distort=900").unwrap();
        let skewed: Rc<dyn ComputeBackend> = Rc::new(Faulty::new(cpu, &skewed, quiet));
        let verdict = |backend: &Rc<dyn ComputeBackend>,
                       beside: Option<&Rc<dyn ComputeBackend>>| {
            let folder = Folder::new("parity");
            let journal = FileJournal(folder.0.clone());
            let gate = Gate::new(&journal, &limits).unwrap();
            let measured = bench.measure(backend.as_ref(), None, beside.map(AsRef::as_ref));
            let mut measured = pollster::block_on(measured).unwrap();
            // Speed is not what this test judges.
            measured.ratio = Some(0.0);
            let found = Found(measured);
            pollster::block_on(gate.admit(&subject, &key(backend.as_ref()), &found))
        };
        let on = allowed(&verdict(&native.backend, None));
        assert!(!on.is_empty(), "{name}");
        assert!(
            !on.contains(&without),
            "{name}: {without} was never compared"
        );
        assert!(allowed(&verdict(&far, None)).is_empty(), "{name}");
        assert!(
            allowed(&verdict(&native.backend, Some(&skewed))).is_empty(),
            "{name}"
        );
    }
}

struct Found(Measured);

impl orchestrator::gate::Measurer for Found {
    fn measure<'a>(&'a self, _: &'a Subject) -> LocalFuture<'a, Result<Measured, String>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

/// The kernels that a backend must register at least.
fn least(name: &str) -> Vec<String> {
    let all = Kernel::all();
    if !neural().contains(&name) {
        return all.map(Kernel::name).collect();
    }
    let least = all.filter(|kernel| {
        let plain = kernel.precision == WeightPrecision::Fp16;
        kernel.operator == Operator::Attention
            || kernel.operator == Operator::MatrixProduct && plain
    });
    least.map(Kernel::name).collect()
}

fn every_registered_kernel() {
    for name in present() {
        let native = required(name, &Meter::new());
        let id = native.backend.info().id;
        let registered = native.backend.kernels();
        for kernel in least(name) {
            assert!(registered.contains(&kernel), "{name} lacks {kernel}");
        }
        let dispatcher = Dispatcher::default();
        dispatcher.add(Rc::new(CpuBackend::new()), &Permission::All);
        dispatcher.add(Rc::clone(&native.backend), &Permission::All);
        drop((native.ran)());
        for case in workload().cases {
            if !registered.contains(&case.kernel) {
                continue;
            }
            let backend = dispatcher.route(&case.kernel).unwrap();
            assert_eq!(backend.info().id, id);
            let output = run(backend.as_ref(), &case);
            let far = case.deviation(&output, &reference("cpu_reference", &case.kernel));
            assert!(
                far <= tolerance(case.kernel().unwrap().precision),
                "{name} {}: {far}",
                case.kernel
            );
            let ran = (native.ran)();
            assert_eq!(ran.len(), 1, "{name} {}", case.kernel);
            assert_eq!(ran[0].0, case.kernel);
            println!("{name} {}: {far:.1e} {:?}", case.kernel, ran[0].1);
        }
    }
}

/// Dispatches every kernel that `T-008` adds on each backend of this host, the portable one included (`A-056`).
fn every_added_kernel() {
    let added: BTreeSet<_> = Kernel::added().map(Kernel::name).collect();
    let workload = workload();
    let named: BTreeSet<_> = workload
        .cases
        .iter()
        .map(|case| case.kernel.clone())
        .collect();
    assert_eq!(named, added);
    let opened = |name| (name, required(name, &Meter::new()));
    let mut backends: Vec<_> = present().into_iter().map(opened).collect();
    backends.extend(portable(&Meter::new()).map(|portable| ("wgpu", portable)));
    assert!(
        !backends.is_empty(),
        "this host has no backend beside the CPU"
    );
    let cpu: Rc<dyn ComputeBackend> = Rc::new(CpuBackend::new());
    for (name, native) in backends {
        let id = native.backend.info().id;
        let registered: BTreeSet<_> = native.backend.kernels().into_iter().collect();
        let least: BTreeSet<_> = if neural().contains(&name) {
            // Of the operators with stored weights, each runtime has this one itself. The others compute with single numbers and have no FP16 form.
            [format!("{}-fp16", Operator::Convolution.name())].into()
        } else {
            added.clone()
        };
        let lacks: Vec<_> = least.difference(&registered).collect();
        assert!(lacks.is_empty(), "{name} lacks {lacks:?}");
        let dispatcher = Dispatcher::default();
        dispatcher.add(Rc::clone(&cpu), &Permission::All);
        dispatcher.add(Rc::clone(&native.backend), &Permission::All);
        drop((native.ran)());
        let mut wrong = Vec::new();
        for case in &workload.cases {
            if !registered.contains(&case.kernel) {
                continue;
            }
            let backend = dispatcher.route(&case.kernel).unwrap();
            assert_eq!(backend.info().id, id);
            let far = case.deviation(&run(backend.as_ref(), case), &run(cpu.as_ref(), case));
            let bound = tolerance(case.kernel().unwrap().precision);
            if far.is_nan() || far > bound {
                wrong.push(format!("{} {:?}: {far:.1e}", case.kernel, case.shape));
            }
            let ran = (native.ran)();
            assert_eq!(ran.len(), 1, "{name} {}", case.kernel);
            assert_eq!(ran[0].0, case.kernel);
            println!(
                "{name} {} {:?}: {far:.1e} {:?}",
                case.kernel, case.shape, ran[0].1
            );
        }
        assert!(wrong.is_empty(), "{name}: {wrong:#?}");
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("PHOTO_TO_SOLID_ONNXRUNTIME").is_some() || environment("linux-ci") {
        // The runtime of Windows ML, which computes the same graphs here.
        let far = shares(&onnx(None), |case| run(cpu.as_ref(), case));
        println!("onnx: {far:?}");
        assert!(far.contains_key("conv2d-fp16"), "{far:?}");
        assert!(far.values().all(|share| *share <= 1.0), "{far:?}");
    }
}

fn measured_peak() {
    let mut raised = 0;
    for name in present() {
        let meter = Meter::new();
        let native = required(name, &meter);
        let registered = native.backend.kernels();
        for tier in MemoryTier::ALL {
            for case in workload()
                .timing
                .iter()
                .filter(|case| registered.contains(&case.kernel))
            {
                // The rows of one tile of this tier, at a size at which the four tiers differ.
                let bounds = TileBounds {
                    tile_bytes: tile_bytes(*tier) << 6,
                    largest_buffer: native.backend.largest_buffer(),
                    chunk_max: None,
                };
                let tiles = case.layer().unwrap().tiles(bounds).unwrap();
                let rows = tiles[0].end;
                let tile = Case {
                    rows,
                    ..case.clone()
                };
                let planned = tile
                    .with_call(1, |call| native.backend.footprint(&call))
                    .unwrap();
                meter.reset();
                run(native.backend.as_ref(), &tile);
                let peak = meter.peak();
                assert!(
                    peak > 0 && peak <= planned,
                    "{name} {} {tier:?}: {peak} of {planned}",
                    case.kernel
                );
                assert_eq!(meter.live(), 0, "{name} {}: a buffer is left", case.kernel);

                // An estimate made too low is corrected for the next selection, and only for the part that overran.
                let mut book = EstimateBook::default();
                for part in [case.kernel.as_str(), "decode"] {
                    assert!(book.record(part, peak / 2, peak));
                    assert_eq!(book.estimate(part, peak / 2), peak);
                    assert_eq!(book.estimate("another part", peak / 2), peak / 2);
                    assert!(!book.record(part, peak / 2, peak));
                    raised += 1;
                }
            }
        }
    }
    assert!(raised > 0 || present().is_empty());
}

/// A backend that does the work of its baseline twice before its own, so it is slower than any baseline. A pause alone is short beside a baseline that computes on a software adapter.
struct Behind {
    inner: Faulty,
    baseline: Rc<dyn ComputeBackend>,
}

impl Component for Behind {
    fn info(&self) -> ComponentInfo {
        self.inner.info()
    }
}

impl ComputeBackend for Behind {
    fn kernels(&self) -> Vec<String> {
        self.inner.kernels()
    }

    fn device(&self) -> DeviceReport {
        self.inner.device()
    }

    fn largest_buffer(&self) -> Option<u64> {
        self.inner.largest_buffer()
    }

    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        self.inner.footprint(call)
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        self.inner.reacquire()
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        Box::pin(async move {
            for _ in 0..2 {
                self.baseline.dispatch(call).await?;
            }
            self.inner.dispatch(call).await
        })
    }
}

/// Runs a measuring process: `--measure <backend> <how>`. It prints what the workbench found.
pub fn measure_main(name: &str, how: &str) -> Result<(), String> {
    let clock = MonotonicClock::new();
    let workload = workload();
    let bench = Workbench {
        workload: &workload,
        tolerance: &tolerance,
        clock: &clock,
        unit: &unit_done,
    };
    if name == "multicore" {
        let (measured, steals) = pollster::block_on(bench.multicore())?;
        eprintln!("{steals} steals");
        let text = serde_json::to_string(&measured).map_err(|error| error.to_string())?;
        return finished(&text).map_err(|error| error.to_string());
    }
    let native = open(name, &Meter::new()).map_err(|error| error.to_string())?;
    let script = Script::parse(&format!("{name};{how}"))?;
    if how.starts_with("hang") {
        // An application that does not end a hanging measurement would wait for ever. This one then ends by itself, without the reason that the test expects.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(4 * HASTY));
            std::process::exit(1);
        });
    }
    let quiet: Rc<dyn Fn(&str)> = Rc::new(|_: &str| {});
    let backend = Faulty::new(native.backend, &script, quiet);
    let portable = portable(&Meter::new()).map(|portable| portable.backend);
    let baseline = portable
        .clone()
        .unwrap_or_else(|| Rc::new(CpuBackend::new()));
    let backend: Rc<dyn ComputeBackend> = if how.starts_with("slow") {
        Rc::new(Behind {
            inner: backend,
            baseline: Rc::clone(&baseline),
        })
    } else {
        Rc::new(backend)
    };
    let measured = bench.measure(
        backend.as_ref(),
        Some(baseline.as_ref()),
        portable.as_deref(),
    );
    let measured = pollster::block_on(measured)?;
    let text = serde_json::to_string(&measured).map_err(|error| error.to_string())?;
    finished(&text).map_err(|error| error.to_string())
}

fn measurer(how: &'static str, heartbeat: u64, started: &Rc<Cell<u32>>) -> ProcessMeasurer {
    let started = Rc::clone(started);
    ProcessMeasurer {
        command: Box::new(move |subject| {
            started.set(started.get() + 1);
            let name = match subject {
                Subject::Native(name) | Subject::Portable(name) => name.as_str(),
                Subject::Multicore => "multicore",
            };
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args([MEASURE, name, how]);
            command
        }),
        heartbeat: Duration::from_millis(heartbeat),
    }
}

fn override_ratio() {
    let limits = limits();
    let bar = limits.scalar("override_ratio_max", "number").unwrap();
    for name in present() {
        let native = required(name, &Meter::new());
        let (subject, key) = (
            Subject::Native(name.to_owned()),
            key(native.backend.as_ref()),
        );
        let started = Rc::new(Cell::new(0));
        let folder = Folder::new("ratio");
        let journal = FileJournal(folder.0.clone());
        let gate = Gate::new(&journal, &limits).unwrap();
        let own = measurer("precision=int8", PATIENT, &started);
        let verdict = gate.admit(&subject, &key, &own);
        let verdict = pollster::block_on(verdict);
        let measured = pollster::block_on(gate.measured(&subject, &key)).unwrap();
        let ratio = measured.ratio.unwrap();
        println!("{name}: a ratio of {ratio:.3}, {verdict:?}");
        // The named workload has no case for the kernels that `T-008` adds.
        let named: BTreeSet<_> = workload()
            .cases
            .into_iter()
            .map(|case| case.kernel)
            .collect();
        let registered: BTreeSet<_> = native
            .backend
            .kernels()
            .into_iter()
            .filter(|kernel| named.contains(kernel))
            .collect();
        assert_eq!(
            measured.kernels.keys().cloned().collect::<BTreeSet<_>>(),
            registered
        );
        assert_eq!(matches!(verdict, Verdict::On(_)), ratio <= bar, "{name}");

        // Each of the others is judged once: slowed on purpose, hanging, and ending its process.
        for how in ["slow=300", "hang=2", "kill=2"] {
            let folder = Folder::new("ratio");
            let journal = FileJournal(folder.0.clone());
            let gate = Gate::new(&journal, &limits).unwrap();
            let started = Rc::new(Cell::new(0));
            let heartbeat = if how == "hang=2" { HASTY } else { PATIENT };
            let own = measurer(how, heartbeat, &started);
            let verdict = pollster::block_on(gate.admit(&subject, &key, &own));
            assert!(
                matches!(verdict, Verdict::Off(_)),
                "{name} {how}: {verdict:?}"
            );
            if how == "hang=2" {
                let Verdict::Off(reason) = &verdict else {
                    unreachable!()
                };
                assert!(reason.contains("the measurement hangs"), "{name}: {reason}");
            }
            // A relaunched application finds the record and does not measure again.
            let gate = Gate::new(&journal, &limits).unwrap();
            let healthy = measurer("precision=int8", PATIENT, &started);
            let verdict = pollster::block_on(gate.admit(&subject, &key, &healthy));
            assert!(
                matches!(verdict, Verdict::Off(_)),
                "{name} {how}: {verdict:?}"
            );
            assert_eq!(started.get(), 1, "{name} {how}: it was measured again");
            // The workload completes without it.
            let dispatcher = Dispatcher::default();
            dispatcher.add(Rc::new(CpuBackend::new()), &Permission::All);
            let only = Permission::Only(allowed(&verdict));
            dispatcher.add(Rc::clone(&native.backend), &only);
            for case in workload().cases {
                let backend = dispatcher.route(&case.kernel).unwrap();
                assert_eq!(backend.device().rank, BackendRank::Cpu);
                run(backend.as_ref(), &case);
            }
        }
    }
}

fn multicore_ratio() {
    let limits = limits();
    let bar = limits.scalar("multicore_ratio_min", "number").unwrap();
    let backend = CpuBackend::new();
    let key = key(&backend);
    let folder = Folder::new("multicore");
    let journal = FileJournal(folder.0.clone());
    let gate = Gate::new(&journal, &limits).unwrap();
    let started = Rc::new(Cell::new(0));
    let own = measurer("", PATIENT, &started);
    let verdict = pollster::block_on(gate.admit(&Subject::Multicore, &key, &own));
    let measured = pollster::block_on(gate.measured(&Subject::Multicore, &key))
        .unwrap_or_else(|| panic!("{verdict:?}"));
    let ratio = measured.ratio.unwrap();
    println!("four workers reach {ratio:.2} times the throughput of one");
    let workers = measure::workers(&verdict);
    assert_eq!(workers, if ratio >= bar { measure::WORKERS } else { 1 });
    if environment("mac-local") || environment("slurm-gpu") {
        assert!(ratio >= bar, "{ratio}");
    }
    backend.set_workers(workers);
    for case in &workload().timing {
        run(&backend, case);
    }
    // How often the workload's own tiles are stolen depends on the load of the host.
    println!("{} steals", backend.steals());
    assert!(crate::common::steals_from_a_busy_worker(measure::WORKERS) > Some(0));
    let slow = Found(Measured {
        ratio: Some(bar * 0.99),
        ..measured
    });
    let folder = Folder::new("multicore");
    let journal = FileJournal(folder.0.clone());
    let gate = Gate::new(&journal, &limits).unwrap();
    let verdict = pollster::block_on(gate.admit(&Subject::Multicore, &key, &slow));
    assert_eq!(measure::workers(&verdict), 1);
}

fn inflight_cap() {
    // The memory call is made to give no figure on a mobile profile, so the attempt's budget is the cap.
    let bounds = Bounds::read(&limits()).unwrap();
    let cap = bounds.allocation_cap(None, true).unwrap();
    assert_eq!(
        cap,
        limits().scalar("inflight_cap", "bytes").unwrap() as u64
    );
    let folder = Folder::new("cap");
    let rig = NativeRig::new(folder.0.join("app")).unwrap();
    let held = 3u64 << 20;
    for (bytes, outcome) in [(cap - held, "completed"), (cap - held + 1, "halted")] {
        let command = format!("allocate:{bytes}");
        let order = Order::new()
            .on(MemoryTier::Minimum, "cpu")
            .told(StageKind::Reconstruction, &command);
        let mut scenario = Scenario::job(order, vec![Step::Run]);
        scenario.budget = cap;
        pollster::block_on(rig.fresh()).unwrap();
        let log = pollster::block_on(complete(&rig, &scenario)).unwrap();
        assert_eq!(outcomes(&log).pop().unwrap(), outcome, "{log:#?}");
        let asked = has(&log, &format!("allocate heap {bytes}"));
        assert_eq!(
            asked,
            outcome == "completed",
            "the host was asked for {bytes} bytes"
        );
    }

    // Weights larger than the headroom are read tile by tile, so the network completes in less than they take.
    let network = &workload().networks[2].layers;
    let file = weight_file(network, VERSION).unwrap();
    let order = Order::new().told(
        StageKind::Reconstruction,
        "compute:cpu;unavailable;precision=int4",
    );
    let (log, outcome) = job("cap", order, PATIENT);
    assert_eq!(outcome, "completed", "{log:#?}");
    let start = log
        .iter()
        .position(|line| line.starts_with("on cpu"))
        .unwrap();
    let mut sizes = log[start..]
        .iter()
        .filter_map(|line| line.strip_prefix("allocate heap "));
    let first: usize = sizes.next().unwrap().parse().unwrap();
    assert!(
        first * 4 < file.len(),
        "{first} of {} bytes at once",
        file.len()
    );
}

fn required_backends() {
    for name in gpus() {
        let native = match open(name, &Meter::new()) {
            Ok(native) => native,
            Err(BackendError::Unavailable(reason)) if may_lack_gpu() => {
                // The harness asks the same driver itself and must get the same answer.
                let again = open(name, &Meter::new()).err();
                assert_eq!(again, Some(BackendError::Unavailable(reason.clone())));
                let named = ["dll", "lib", "returned", "found no device"];
                assert!(
                    named.iter().any(|word| reason.contains(word)),
                    "{name}: {reason}"
                );
                continue;
            }
            Err(error) => panic!("{name}: {error}"),
        };
        let report = native.backend.device();
        println!("{name}: {report:?}");
        assert!(!report.device.is_empty() && report.version.is_some());
        let expected = match name {
            "cuda" => BackendRank::VendorGpu,
            _ => BackendRank::NativeGpu,
        };
        assert_eq!(report.rank, expected);
        // The emulator's own driver decides what it computes on.
        let software =
            name == "vulkan-software" || (cfg!(target_os = "android") && report.software);
        assert_eq!(report.software, software, "{report:?}");
        drop((native.ran)());
        let mut matrix = BTreeSet::new();
        for case in workload().cases {
            run(native.backend.as_ref(), &case);
            let (kernel, pipelines) = (native.ran)().pop().unwrap();
            let operator = case.kernel().unwrap().operator;
            if name == "metal" {
                assert!(report.device.contains("MPS"));
                let library = pipelines.iter().any(|name| name.starts_with("MPS"));
                assert_eq!(library, operator == Operator::DenseConvolution, "{kernel}");
            }
            if matches!(operator, Operator::Attention | Operator::MatrixProduct) {
                matrix.extend(
                    pipelines
                        .into_iter()
                        .filter(|name| name.starts_with("multiply")),
                );
            }
        }
        let expected: &[&str] = match name {
            "cuda" => &["multiply-mma"],
            "vulkan" => &["multiply-cooperative"],
            // Some releases of the software driver offer cooperative matrices and others do not.
            "vulkan-software" => &["multiply", "multiply-cooperative"],
            "metal" if metal::has_neural_accelerators() => &["multiply-tensor"],
            "metal" => &["multiply-simd-group"],
            _ => &["multiply"],
        };
        if !may_lack_gpu() && !cfg!(target_os = "android") {
            // One device computes every product in the same way.
            let one = matrix.len() == 1;
            let known = matrix.iter().all(|used| expected.contains(&used.as_str()));
            assert!(
                one && known,
                "{name}: {matrix:?} where {expected:?} is right"
            );
        }
    }
    #[cfg(any(target_os = "linux", windows))]
    drivers();
    metal::both_paths();
    linked();
}

/// No file of NVIDIA is linked: the program names the driver's library only in the text that it loads it by.
fn linked() {
    let program = std::env::current_exe().unwrap();
    let (tool, arguments): (&str, &[&str]) = if cfg!(target_vendor = "apple") {
        ("otool", &["-L"])
    } else if cfg!(target_os = "android") {
        ("readelf", &["-d"])
    } else {
        ("ldd", &[])
    };
    let listed = if cfg!(windows) {
        // Windows has no tool for this, and a search of the whole file would find the text that the backend loads the driver by.
        imports(&std::fs::read(&program).unwrap()).join("\n")
    } else if let Ok(listed) = Command::new(tool).args(arguments).arg(&program).output() {
        String::from_utf8_lossy(&listed.stdout).into_owned()
    } else {
        return;
    };
    let listed = listed.to_lowercase();
    assert!(!listed.is_empty());
    for vendor in ["cuda", "nvidia", "nvrtc", "cudart"] {
        assert!(!listed.contains(vendor), "{listed}");
    }
}

/// The libraries that a 64-bit Windows program names in its tables of imports and of delayed imports.
fn imports(image: &[u8]) -> Vec<String> {
    let half = |at: usize| usize::from(u16::from_le_bytes([image[at], image[at + 1]]));
    let word = |at: usize| half(at) | (half(at + 2) << 16);
    let header = word(0x3c);
    let optional = header + 24;
    assert_eq!(half(optional), 0x20b, "not a 64-bit program");
    let sections = optional + half(header + 20);
    // Where the file holds what Windows loads at an address.
    let place = |address: usize| {
        (0..half(header + 6)).find_map(|index| {
            let section = sections + 40 * index;
            let offset = address.checked_sub(word(section + 12))?;
            (offset < word(section + 16)).then(|| word(section + 20) + offset)
        })
    };
    let mut names = Vec::new();
    // For each table: what holds its address, the length of a row, and where a row holds the address of a name.
    for (table, row, name) in [(optional + 120, 20, 12), (optional + 216, 32, 4)] {
        // A program without such a table gives the address 0, which no section holds.
        let rows = place(word(table))
            .into_iter()
            .flat_map(|start| (start..).step_by(row));
        for at in rows.map_while(|start| place(word(start + name))) {
            let text = image[at..].iter().take_while(|byte| **byte != 0);
            names.push(text.map(|byte| char::from(*byte)).collect());
        }
    }
    names
}

/// Gives the backends drivers that the harness builds, and one that does not exist, so that a backend which never asks a driver cannot pass.
#[cfg(any(target_os = "linux", windows))]
fn drivers() {
    use compute_backend::gpu::{cuda, vulkan};
    let reasons = |library: &str| {
        let cuda = cuda::backend(library, TILE_MIN, Meter::new());
        let choice = vulkan::DeviceChoice::Any;
        let vulkan = vulkan::backend(library, choice, TILE_MIN, Meter::new());
        [cuda.err(), vulkan.err()].map(|error| match error {
            Some(BackendError::Unavailable(reason)) => reason,
            other => panic!("{library}: {other:?}"),
        })
    };
    let absent = "photo-to-solid-no-driver";
    #[allow(unsafe_code)]
    // SAFETY: there is no such library, so no code of one runs.
    let own = unsafe { libloading::Library::new(absent) };
    let own = own.err().unwrap().to_string();
    for reason in reasons(absent) {
        assert!(reason.contains(absent) && reason.contains(&own), "{reason}");
    }
    let folder = Folder::new("drivers");
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/native/stand_in_driver.rs");
    for (devices, [cuda, vulkan]) in [
        (
            "-1",
            [
                "cuInit returned 4242",
                "vkCreateInstance returned Unable to find a Vulkan driver",
            ],
        ),
        (
            "0",
            [
                "cuDeviceGetCount found no device",
                "vkEnumeratePhysicalDevices found no device",
            ],
        ),
        (
            "1",
            [
                "cuCtxCreate returned 4242",
                "the device does not compute with FP16",
            ],
        ),
    ] {
        // Windows adds an ending to a name without one before it looks for the file.
        let suffix = std::env::consts::DLL_SUFFIX;
        let library = folder.0.join(format!("driver{devices}{suffix}"));
        let mut compiler = Command::new("rustc");
        compiler.args(["--edition", "2024", "--crate-type", "cdylib", "-o"]);
        compiler.arg(&library).arg(&source);
        let built = compiler.env("STAND_IN_DEVICES", devices).status();
        assert!(built.unwrap().success());
        let found = reasons(library.to_str().unwrap());
        println!("{devices} devices: {found:?}");
        assert!(found[0].starts_with(cuda), "{found:?}");
        assert!(found[1].starts_with(vulkan), "{found:?}");
    }
}

#[cfg(target_vendor = "apple")]
mod metal {
    pub use compute_backend::gpu::metal::has_neural_accelerators;
    use compute_backend::gpu::metal::{MatrixPath, backend, supports_tensors};
    use compute_backend::kernel::Kernel;
    use compute_backend::meter::Meter;

    use super::shares;
    use crate::common::{TILE_MIN, reference};
    use crate::devices::environment;

    pub fn both_paths() {
        assert_eq!(MatrixPath::for_generation(true), MatrixPath::Tensor);
        assert_eq!(MatrixPath::for_generation(false), MatrixPath::SimdGroup);
        let chosen = backend(None, TILE_MIN, Meter::new());
        if let Ok(chosen) = chosen {
            let own = chosen.with_machine(|machine| machine.path());
            assert_eq!(own, MatrixPath::for_generation(has_neural_accelerators()));
        }
        if !cfg!(target_os = "macos") {
            return;
        }
        assert!(
            supports_tensors() || !environment("mac-local"),
            "the GPU does not support Metal 4"
        );
        for path in [MatrixPath::SimdGroup, MatrixPath::Tensor] {
            let forced = backend(Some(path), TILE_MIN, Meter::new());
            let forced = forced.unwrap_or_else(|error| panic!("{path:?}: {error}"));
            let far = shares(&forced, |case| reference("cpu_reference", &case.kernel));
            assert_eq!(far.len(), Kernel::all().count());
            assert!(far.values().all(|share| *share <= 1.0), "{path:?}: {far:?}");
            let expected = format!("multiply-{}", path.name());
            let ran = forced.take_dispatched();
            assert!(
                ran.iter().any(|one| one.pipelines.contains(&expected)),
                "{path:?}"
            );
        }
    }
}

#[cfg(not(target_vendor = "apple"))]
mod metal {
    pub const fn has_neural_accelerators() -> bool {
        false
    }

    pub const fn both_paths() {}
}

fn neural_paths() {
    for name in neural() {
        let native = required(name, &Meter::new());
        let report = native.backend.device();
        println!("{name}: {report:?}");
        assert_eq!(report.rank, BackendRank::Neural);
        assert!(report.version.is_some());
        let far = shares(native.backend.as_ref(), |case| {
            reference("cpu_reference", &case.kernel)
        });
        for kernel in least(name) {
            assert!(far[&kernel] <= 1.0, "{name} {kernel}: {}", far[&kernel]);
        }
        let ran = (native.ran)();
        assert_eq!(ran.len(), far.len());
        for (kernel, devices) in ran {
            println!("{name} {kernel}: {devices:?}");
            let known = ["Neural Engine", "CPU", "NPU", "GPU"];
            assert!(
                devices
                    .iter()
                    .all(|device| known.iter().any(|name| device.contains(name)))
            );
        }
    }
}

fn neural_path_used() {
    if neural().is_empty() {
        return;
    }
    #[cfg(target_vendor = "apple")]
    {
        let native = required("core-ml", &Meter::new());
        shares(native.backend.as_ref(), |case| {
            reference("cpu_reference", &case.kernel)
        });
        // The system keeps small kernels on the processor, so these are as large as those of a real model.
        for (kernel, rows, columns, positions, size) in [
            ("matmul-fp16", 1024, 1024, 1024, 0),
            ("attention-fp16", 768, 768, 256, 64),
        ] {
            let case = Case {
                kernel: kernel.to_owned(),
                seed: 7,
                rows,
                columns,
                positions,
                shape: [size, 0, 0],
            };
            let output = run(native.backend.as_ref(), &case);
            let far =
                compute_backend::workload::deviation(&output, &run(&CpuBackend::new(), &case));
            println!("{kernel}: {far:.1e}");
            assert!(far <= tolerance(WeightPrecision::Fp16), "{kernel}: {far}");
        }
        let ran = (native.ran)();
        println!("{ran:#?}");
        let engine = |(_, devices): &(String, Vec<String>)| devices[0].contains("Neural Engine: ");
        assert!(environment("macos-ci") || ran.iter().any(engine), "{ran:?}");
    }
    #[cfg(target_os = "linux")]
    {
        use compute_backend::neural::openvino::backend;
        let library = crate::devices::openvino_library();
        chooses(|listed| backend(&library, listed.map(stand_in), Meter::new()).unwrap());
    }
    #[cfg(windows)]
    {
        use compute_backend::neural::windows_ml::{PACKAGE, backend};
        chooses(|listed| backend(PACKAGE, listed.map(stand_in), Meter::new()).unwrap());
    }
    #[cfg(target_os = "android")]
    {
        use crate::devices::{PLUG_IN, litert_library, plug_in};
        use compute_backend::neural::litert::backend;
        chooses(|listed| {
            let mut plug_ins = vec![plug_in(PLUG_IN, false)];
            plug_ins.extend(listed.map(|(name, works)| plug_in(name, !works)));
            backend(&litert_library(), plug_ins, Meter::new()).unwrap()
        });
    }
    let (list, added, registered) = registered();
    let names: Vec<_> = registered.present.iter().map(|own| &*own.name).collect();
    assert_eq!(names, ["Loaded", "Installed"]);
    let paths = ["Loaded", "Installed"].map(|name| (name.to_owned(), format!("{name}.dll")));
    assert_eq!(added, paths);
    assert_eq!(*list.asked.borrow(), ["Loaded", "Installed", "Broken"]);
}

/// A device that is the processor, or one that the runtime does not have.
#[cfg(any(windows, target_os = "linux"))]
fn stand_in((name, works): (&str, bool)) -> compute_backend::neural::StandIn {
    let device = if works { "CPU" } else { "NO_SUCH_DEVICE" };
    compute_backend::neural::StandIn {
        name: name.to_owned(),
        device: device.to_owned(),
    }
}

/// Checks that a path chooses an accelerator that the harness adds to its list, and reports it only if it ran. `open` takes the name of one and whether it can run anything.
#[cfg(not(target_vendor = "apple"))]
fn chooses<R: compute_backend::neural::Runtime>(
    open: impl Fn(Option<(&str, bool)>) -> compute_backend::neural::NeuralBackend<R>,
) {
    let case = &workload().cases[3];
    let plain = open(None).device();
    assert!(plain.software || plain.device.starts_with("NPU"));
    let chosen = open(Some(("NPU.stand-in", true)));
    assert!(chosen.device().device.starts_with("NPU"));
    run(&chosen, case);
    assert!(chosen.take_ran()[0].1.starts_with("NPU"));
    let broken = open(Some(("NPU.false", false)));
    let ended = case.with_call(1, |call| pollster::block_on(broken.dispatch(call)));
    // A computer with an accelerator of its own chooses that one.
    if plain.software {
        assert!(ended.unwrap().is_err() && broken.take_ran().is_empty());
    }
}

/// A catalogue with a provider in each state, which notes what it is asked for.
#[derive(Default)]
struct Listed {
    asked: std::cell::RefCell<Vec<String>>,
}

impl Catalogue for Listed {
    fn providers(&self) -> Result<Vec<Provider>, BackendError> {
        let states = [
            ("Loaded", Readiness::Ready),
            ("Installed", Readiness::NotReady),
            ("Absent", Readiness::NotPresent),
            ("Broken", Readiness::Ready),
        ];
        let listed = states.map(|(name, readiness)| Provider {
            name: name.to_owned(),
            version: Some("1".to_owned()),
            readiness,
        });
        Ok(listed.to_vec())
    }

    fn library(&self, provider: &Provider) -> Result<String, BackendError> {
        self.asked.borrow_mut().push(provider.name.clone());
        if provider.name == "Broken" {
            return Err(BackendError::Unavailable("it is damaged".to_owned()));
        }
        Ok(format!("{}.dll", provider.name))
    }
}

/// Registers the providers of the stand-in catalogue. Returns it with what the runtime was given and what became of them.
fn registered() -> (Listed, Vec<(String, String)>, Registered) {
    let list = Listed::default();
    let mut added = Vec::new();
    let mut add = |name: &str, path: &str| {
        added.push((name.to_owned(), path.to_owned()));
        Ok(())
    };
    let registered = register(&list, &mut add).unwrap();
    (list, added, registered)
}

#[cfg(not(target_os = "linux"))]
const fn onnx_graphs() {}

/// Runs the graphs that the Windows ML path writes, through the same code, on the ONNX Runtime of the test tools.
#[cfg(target_os = "linux")]
fn onnx_graphs() {
    let plain = onnx(None);
    let report = plain.device();
    println!("{report:?}");
    for named in [
        "Loaded: ",
        "Installed: ",
        "Absent: it is not installed",
        "Broken: ",
    ] {
        assert!(report.device.contains(named), "{named} {report:?}");
    }
    assert!(report.software && report.version.is_some());
    let far = shares(&plain, |case| reference("cpu_reference", &case.kernel));
    println!("{far:?}");
    let operators = workload().cases;
    let kernels = plain.kernels();
    let taken = operators
        .iter()
        .filter(|case| kernels.contains(&case.kernel));
    assert_eq!(far.len(), taken.count());
    assert!(far.values().all(|share| *share <= 1.0), "{far:?}");
    assert!(plain.take_ran().iter().all(|(_, device)| device == "CPU"));
    chooses(onnx);
}

/// The path of Windows ML on the ONNX Runtime of the test tools. No library is where the catalogue says, so the runtime itself refuses each provider.
#[cfg(target_os = "linux")]
fn onnx(
    listed: Option<(&str, bool)>,
) -> compute_backend::neural::NeuralBackend<compute_backend::neural::onnx::OnnxRuntime> {
    use compute_backend::neural::NeuralBackend;
    use compute_backend::neural::onnx::OnnxRuntime;
    let library = std::env::var("PHOTO_TO_SOLID_ONNXRUNTIME").unwrap();
    let listed = listed.map(stand_in);
    let open = move || OnnxRuntime::open(&library, &Listed::default(), listed.as_ref());
    NeuralBackend::new("onnx", open, Meter::new()).unwrap()
}

fn missing_runtime() {
    let (list, _, registered) = registered();
    let named = |name: &str| registered.missing.iter().any(|(own, _)| own == name);
    assert!(named("Absent") && named("Broken"), "{registered:?}");
    // To ask for a provider that is not installed would start its download.
    assert!(!list.asked.borrow().iter().any(|name| name == "Absent"));
    #[cfg(windows)]
    {
        use compute_backend::neural::windows_ml::backend;
        let package = "Microsoft.WindowsAppRuntime.Hidden_8wekyb3d8bbwe";
        let error = backend(package, None, Meter::new()).err().unwrap();
        assert!(error.to_string().contains(package), "{error}");
        let (log, outcome) = scripted("missing", "windows-ml+cpu;unavailable", PATIENT);
        assert_eq!(outcome, "completed", "{log:#?}");
    }
    #[cfg(target_os = "android")]
    {
        use crate::devices::{PLUG_IN, litert_library, plug_in};
        use compute_backend::neural::litert::{PlugIn, backend};
        let hidden = |library: &str, plug_in: PlugIn, name: &str| {
            let error = backend(library, vec![plug_in], Meter::new()).err().unwrap();
            assert!(error.to_string().contains(name), "{error}");
        };
        let plug_in = plug_in(PLUG_IN, false);
        hidden(
            "liblitert_hidden.so",
            plug_in.clone(),
            "liblitert_hidden.so",
        );
        let library = "libplug_in_hidden.so".to_owned();
        let absent = PlugIn { library, ..plug_in };
        hidden(&litert_library(), absent, "libplug_in_hidden.so");
        let (log, outcome) = scripted("missing", "litert+cpu;unavailable", PATIENT);
        assert_eq!(outcome, "completed", "{log:#?}");

        let files = text("litert_files.txt");
        let compiled = |file: &str| files.lines().any(|line| line.ends_with(file));
        assert!(compiled("tflite/core/subgraph.cc") && compiled("tflite/core/c/c_api.cc"));
        let eigen = |line: &&str| line.to_lowercase().contains("eigen");
        assert_eq!(files.lines().find(eigen), None);
    }
    #[cfg(target_os = "linux")]
    {
        use compute_backend::neural::openvino::backend;
        let hidden = backend("libopenvino_c_hidden.so", None, Meter::new());
        let error = hidden.err().unwrap();
        assert!(
            error.to_string().contains("libopenvino_c_hidden.so"),
            "{error}"
        );
        let (log, outcome) = scripted("missing", "openvino+cpu;unavailable", PATIENT);
        assert_eq!(outcome, "completed", "{log:#?}");
    }
    for name in neural() {
        truthful(name);
    }
}

/// Checks that a path without an accelerator reports none. The kernels of the workload are so small that Core ML keeps them on the processor.
fn truthful(name: &str) {
    let native = required(name, &Meter::new());
    let kept = native.backend.device().software || cfg!(target_vendor = "apple");
    shares(native.backend.as_ref(), |case| {
        reference("cpu_reference", &case.kernel)
    });
    let ran = (native.ran)();
    assert!(!ran.is_empty());
    for (kernel, devices) in ran {
        assert!(
            !kept || devices.iter().all(|device| !device.contains('N')),
            "{name} {kernel}: {devices:?}"
        );
    }
}

fn weight_version() {
    let workload = workload();
    let layers = &workload.networks[1].layers;
    let next = ContractVersion::new(VERSION.major, VERSION.minor + 1);
    let others = [
        ContractVersion::new(VERSION.major + 1, 0),
        ContractVersion::new(VERSION.major - 1, VERSION.minor),
        next,
    ];
    let mut devices: Vec<_> = present().into_iter().map(device).collect();
    devices.push("cpu".to_owned());
    for version in others {
        let file = weight_file(layers, version).unwrap();
        let refused = Header::read(&file, file.len() as u64);
        assert_eq!(refused, Err(WeightError::Version(version)));
    }
    for device in devices {
        for version in [others[0], next] {
            let script = format!("{device};version={}.{}", version.major, version.minor);
            let (log, outcome) = scripted("version", &script, PATIENT);
            assert_eq!(outcome, "failed", "{script}: {log:#?}");
            assert!(!has(&log, "tile "), "{script}: a kernel ran");
        }
    }
    assert!(compute_backend::weights::accepts(next, VERSION));
    assert_eq!(
        TILE_MIN,
        limits().scalar("tile_min", "bytes").unwrap() as u64
    );
}
