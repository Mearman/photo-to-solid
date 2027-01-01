//! The suite `backend` of `T-003`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use artefact_store::manifest::JobManifest;
use artefact_store::storage::Key;
use compute_backend::cpu::CpuBackend;
use compute_backend::cpu::steal::StealOrder;
use compute_backend::cpu::vector::VectorPath;
use compute_backend::gpu::portable::{PortableBackend, Settings};
use compute_backend::gpu::{Real as Element, Step};
use compute_backend::kernel::Operator;
use compute_backend::kernel::{Kernel, WeightPrecision};
use compute_backend::measure::{self, Workbench};
use compute_backend::meter::Meter;
use compute_backend::testing::{
    CpuOnly, Devices, Faulty, Rehearsal, Script, tile_bytes, uninterrupted,
};
use compute_backend::weights::{Header, VERSION, WeightError, accepts};
use compute_backend::workload::{Case, Workload, deviation, weight_file};
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::component::{
    BackendError, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall, KernelOutput,
    contract_version,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::names::ComponentKind;
use core_contracts::names::{JobState, StageKind};
use core_contracts::stage::{StageContext, StageError};
use core_contracts::version::ContractVersion;
use orchestrator::components::{Catalogue, ComponentError, Selection};
use orchestrator::compute::{Clock, Layer, OUTPUT_TAIL, TileBounds};
use orchestrator::dispatch::{Dispatcher, Permission};
use orchestrator::gate::{Gate, HostKey, Journal, Measured, Measurer, Subject};
use orchestrator::governor::{WeightForm, weight_form};
use orchestrator::recovery::Goal;
use runtime_testkit::fixture::{JOB, Order, own};
use runtime_testkit::memory_host::{Deed, MockHost, World};
use runtime_testkit::mocks::Compute;

use common::{TILE_MIN, gpu, reference, root, run, text, tolerance, workload};

/// Runs scripts inside the stages of the mock host.
struct Scripted;

struct Stopped;

impl Clock for Stopped {
    fn milliseconds(&self) -> f64 {
        0.0
    }
}

struct Real;

impl Devices for Real {
    fn start<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Rc<dyn ComputeBackend>, BackendError>> {
        Box::pin(async move {
            let step = Step::Gather(Operator::DenseConvolution);
            let own = step.wgsl(Element::Single);
            let mut settings = Settings::new(TILE_MIN);
            settings.half = name == "wgpu";
            match name {
                "wgpu" => {}
                "wgpu-broken" => drop(settings.texts.insert(step, "fn main( {".to_owned())),
                "wgpu-mismatched" => {
                    let text = own.replace("@binding(3)", "@binding(7)");
                    settings.texts.insert(step, text);
                }
                "wgpu-over-limit" => {
                    // Its storage goes beyond every binding, which only the dispatch can find out.
                    let text = own.replace("array<real>;", "array<real, 1073741824>;");
                    settings.texts.insert(step, text);
                }
                _ => return CpuOnly.start(name).await,
            }
            let backend = PortableBackend::new(settings, Meter::new()).await?;
            Ok(Rc::new(backend) as Rc<dyn ComputeBackend>)
        })
    }
}

impl Compute for Scripted {
    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        stage: StageKind,
        script: &'a str,
        log: Rc<dyn Fn(&str)>,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            let rehearsal = Rehearsal {
                workload: &workload(),
                tolerance: tolerance(WeightPrecision::Int8),
                clock: &Stopped,
                devices: &Real,
                log,
            };
            rehearsal.run(context, stage, script).await
        })
    }
}

/// Every device of this host on which faults are injected: the CPU posing as a GPU, and `wgpu` where the environment must have an adapter or, outside the plan's environments, where the computer has one.
fn devices() -> &'static [&'static str] {
    static DEVICES: OnceLock<&[&str]> = OnceLock::new();
    DEVICES.get_or_init(|| {
        let required = ["linux-ci", "mac-local", "slurm-gpu"];
        let has = match std::env::var("PHOTO_TO_SOLID_ENVIRONMENT") {
            Ok(environment) => required.contains(&environment.as_str()),
            Err(_) => {
                let opened = PortableBackend::new(Settings::new(TILE_MIN), Meter::new());
                pollster::block_on(opened).is_ok()
            }
        };
        if has { &["cpu", "wgpu"] } else { &["cpu"] }
    })
}

/// Runs a job whose reconstruction carries out `script`, and returns the process with the job's state.
fn job(world: &World, order: &Order) -> (Rc<MockHost>, JobState, JobManifest) {
    let (host, orchestrator) = pollster::block_on(world.start(Vec::new())).unwrap();
    let owned = pollster::block_on(own(&orchestrator)).unwrap();
    pollster::block_on(order.submit(&orchestrator, &owned)).unwrap();
    let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
    (host, state, owned.manifest())
}

fn scripted(script: &str) -> (Rc<MockHost>, JobState) {
    let world = world();
    let order = Order::new().told(StageKind::Reconstruction, &format!("compute:{script}"));
    let (host, state, _) = job(&world, &order);
    (host, state)
}

fn world() -> World {
    let world = World::new();
    world.compute.replace(Some(Rc::new(Scripted)));
    world
}

/// Whether some line of the log starts with `prefix`.
fn has(host: &MockHost, prefix: &str) -> bool {
    !host.lines(prefix).is_empty()
}

const LOWEST: &str = "computed geometry-reconstruction on cpu at minimum minimum";

#[test]
fn cpu_fallback_triggers() {
    let _gpu = gpu();
    for device in devices() {
        for trigger in [
            "unavailable",
            "limits",
            "pipeline=2",
            "validation=2",
            "without=matmul-int8",
        ] {
            let (host, state) = scripted(&format!("{device};{trigger}"));
            assert_eq!(
                state,
                JobState::Completed,
                "{device} {trigger}: {:?}",
                host.log()
            );
            assert!(has(&host, LOWEST), "{device} {trigger}: {:?}", host.log());
            assert!(!has(&host, "lost") && !has(&host, "reacquire"), "{trigger}");
        }
    }
    let (host, state) = scripted("no-such-device");
    assert_eq!(state, JobState::Completed);
    assert!(has(&host, LOWEST));
}

#[test]
fn context_loss() {
    let _gpu = gpu();
    for device in devices() {
        // One loss: one attempt, and the run goes on from its tiles at the same tiers.
        let (host, state) = scripted(&format!("{device};lose=4"));
        assert_eq!(state, JobState::Completed, "{:?}", host.log());
        assert_eq!(host.lines("reacquired").len(), 1);
        assert_eq!(host.lines("start").len(), 6, "{:?}", host.lines("start"));
        assert!(
            has(
                &host,
                "computed geometry-reconstruction on gpu at balanced balanced"
            ),
            "{:?}",
            host.log()
        );
        let tiles = host.lines("tile ");
        let mut once = tiles.clone();
        once.sort_unstable();
        once.dedup();
        assert_eq!(
            tiles.len(),
            once.len(),
            "a committed tile was computed again"
        );

        // A failed attempt, and a second loss.
        for script in ["lose=4;reacquire=fail", "lose=4;lose=6"] {
            let (host, state) = scripted(&format!("{device};{script}"));
            assert_eq!(state, JobState::Completed, "{:?}", host.log());
            assert_eq!(
                host.lines("reacquire").len(),
                if script.contains("fail") { 1 } else { 2 }
            );
            assert!(has(&host, LOWEST), "{:?}", host.log());
            assert!(!has(&host, "reused"), "tiles of other tiers were used");
        }

        // Whatever cannot be classified, aborted, or finished ends the worker, and the job is not timed out.
        for script in ["opaque=4", "hang=4", "lose=4;reacquire=hang"] {
            let (host, state) = scripted(&format!("{device};{script}"));
            assert_eq!(state, JobState::Completed, "{script}: {:?}", host.log());
            assert!(has(&host, LOWEST), "{script}: {:?}", host.log());
            let log = host.log();
            let place = |wanted: &str| log.iter().position(|line| line.starts_with(wanted));
            let run = log
                .iter()
                .position(|line| line.starts_with("run geometry-reconstruction balanced"))
                .unwrap();
            let ended = run
                + log[run..]
                    .iter()
                    .position(|line| line.starts_with("end "))
                    .unwrap();
            let again = place("run geometry-reconstruction minimum minimum cpu").unwrap();
            assert!(ended < again, "{script}: the worker outlived the device");
        }

        // A stage that hangs by itself is timed out.
        let (_, state) = scripted(&format!("{device};stage-hang=4@gpu"));
        assert_eq!(state, JobState::TimedOut);
    }

    // The marker names the CPU and both lowest tiers before anything runs there, in the same worker and in a new one.
    for (script, moment) in [
        ("lose=4;lose=6", "on cpu"),
        ("hang=4", "run geometry-reconstruction minimum minimum cpu"),
    ] {
        let world = world();
        let command = format!("compute:cpu;{script}");
        let order = Order::new().told(StageKind::Reconstruction, &command);
        let (host, orchestrator) = pollster::block_on(world.start(Vec::new())).unwrap();
        let owned = pollster::block_on(own(&orchestrator)).unwrap();
        pollster::block_on(order.submit(&orchestrator, &owned)).unwrap();
        host.when(moment, Deed::KillProcess);
        assert!(host.drive(orchestrator.run(&owned)).is_none(), "{script}");
        let job = JOB.parse().unwrap();
        let stored = pollster::block_on(orchestrator.store().load_manifest(&job));
        let marker = stored.unwrap().unwrap().manifest.marker.unwrap();
        assert_eq!(marker.backend, "cpu", "{script}");
        assert_eq!(marker.memory_tier, MemoryTier::Minimum, "{script}");
        assert_eq!(marker.quality_tier, QualityTier::Minimum, "{script}");
    }

    // Two stages in a row each have an attempt of their own.
    let order = Order::new()
        .told(StageKind::Reconstruction, "compute:cpu;lose=4")
        .told(StageKind::Solidification, "compute:cpu;lose=4");
    let (host, state, _) = job(&world(), &order);
    assert_eq!(state, JobState::Completed);
    assert_eq!(host.lines("reacquired").len(), 2);

    // A retry at a lower memory tier has none left.
    let order = Order::new().told(
        StageKind::Reconstruction,
        "compute:cpu;lose=4;oom=6@balanced,compute:cpu;lose=4@reduced",
    );
    let (host, state, _) = job(&world(), &order);
    assert_eq!(state, JobState::Completed, "{:?}", host.log());
    assert_eq!(host.lines("reacquired").len(), 1, "{:?}", host.log());
    assert_eq!(host.lines("lost").len(), 2);
    assert!(has(&host, LOWEST));

    // Nor has one after a relaunch.
    let world = world();
    let order = Order::new().told(
        StageKind::Reconstruction,
        "compute:cpu;lose=4@balanced,compute:cpu;lose=4@reduced",
    );
    let (host, orchestrator) = pollster::block_on(world.start(Vec::new())).unwrap();
    let owned = pollster::block_on(own(&orchestrator)).unwrap();
    pollster::block_on(order.submit(&orchestrator, &owned)).unwrap();
    host.when("reacquired", Deed::KillProcess);
    assert!(host.drive(orchestrator.run(&owned)).is_none());
    drop((orchestrator, owned));
    let (host, orchestrator) = pollster::block_on(world.start(Vec::new())).unwrap();
    let owned = pollster::block_on(own(&orchestrator)).unwrap();
    let state = host
        .drive(orchestrator.resume(&owned, Goal::Export))
        .unwrap()
        .unwrap();
    assert_eq!(state, JobState::Completed, "{:?}", host.log());
    assert!(
        has(&host, "lost") && !has(&host, "reacquired"),
        "{:?}",
        host.log()
    );
}

#[test]
fn no_commit_after_loss() {
    let _gpu = gpu();
    for script in [
        "hold=4;late=5",
        "hold=4;late=6",
        "hold=4;reacquire=fail",
        "hold=4;late=5;lose=7",
        "unfinished=4",
    ] {
        for device in devices() {
            let world = world();
            let command = format!("compute:{device};{script}");
            let order = Order::new().told(StageKind::Reconstruction, &command);
            let (host, state, _) = job(&world, &order);
            assert_eq!(state, JobState::Completed, "{script}: {:?}", host.log());
            let tiles = host.lines("stored ");
            assert!(!tiles.is_empty());
            for tile in tiles {
                let address: ContentAddress = tile.trim_start_matches("stored ").parse().unwrap();
                assert!(
                    world.disk.ever_held(&Key::blob(address)),
                    "the check sees no tile"
                );
            }
            let poisons = host.lines("poison ");
            assert!(!poisons.is_empty(), "{script}");
            for poison in poisons {
                // Tiles are smaller than a chunk of the store, so the first chunk of one has its digest.
                let address: ContentAddress = poison.trim_start_matches("poison ").parse().unwrap();
                assert!(
                    !world.disk.ever_held(&Key::blob(address)),
                    "{script}: {address}"
                );
            }
        }
    }
}

#[test]
fn tiles_unnamed() {
    let world = world();
    let order = Order::new().told(StageKind::Reconstruction, "compute:cpu");
    let (host, state, manifest) = job(&world, &order);
    assert_eq!(state, JobState::Completed, "{:?}", host.log());
    let tiles = host.lines("stored ");
    assert!(!tiles.is_empty());
    for tile in tiles {
        let address: ContentAddress = tile.trim_start_matches("stored ").parse().unwrap();
        assert!(!manifest.artefacts.contains_key(&address), "{address}");
    }
}

#[test]
fn device_out_of_memory() {
    let _gpu = gpu();
    for device in devices() {
        let (host, state) = scripted(&format!("{device};oom=4@balanced,compute:{device}@reduced"));
        assert_eq!(state, JobState::Completed, "{:?}", host.log());
        assert!(
            has(
                &host,
                "computed geometry-reconstruction on gpu at reduced balanced"
            ),
            "{:?}",
            host.log()
        );
        assert!(
            !host
                .runs()
                .iter()
                .any(|run| run.starts_with("geometry-reconstruction") && run.ends_with("cpu"))
        );
    }
}

fn reports(host: &MockHost) -> Vec<(f64, f64)> {
    let lines = host.lines("report ");
    let numbers = lines.iter().map(|line| {
        let mut words = line
            .split(' ')
            .skip(1)
            .map(|word| word.parse::<f64>().unwrap());
        (words.next().unwrap(), words.next().unwrap())
    });
    numbers.collect()
}

#[test]
fn cpu_progress() {
    let (host, _) = scripted("cpu;unavailable");
    let reports = reports(&host);
    assert!(reports.len() > 4);
    assert!(
        reports.windows(2).all(|pair| pair[0].0 <= pair[1].0),
        "{reports:?}"
    );
    assert!((reports.last().unwrap().0 - 1.0).abs() < 1e-9);
}

#[test]
fn cpu_duration() {
    let (host, _) = scripted("cpu;unavailable");
    let reports = reports(&host);
    assert_eq!(reports[0].0, 0.0);
    assert!(reports[0].1 > 0.0);
    assert!(
        reports.iter().all(|(_, remaining)| remaining.is_finite()),
        "{reports:?}"
    );
}

#[test]
fn cpu_deterministic() {
    let workload = workload();
    for case in workload.cases.iter().chain(&workload.timing[..4]) {
        let alone = run(&CpuBackend::new(), case);
        for (workers, order) in [
            (2, StealOrder::Even),
            (4, StealOrder::Forced(0)),
            (7, StealOrder::Forced(3)),
        ] {
            let backend = CpuBackend::new().with_workers(workers, order);
            assert!(run(&backend, case) == alone, "{}", case.kernel);
        }
    }
}

#[test]
fn cpu_cross_isa() {
    if std::env::var_os("PHOTO_TO_SOLID_WRITE_REFERENCES").is_some() {
        let folder = root().join("tests/fixtures/compute/cpu_reference");
        std::fs::create_dir_all(&folder).unwrap();
        let scalar = CpuBackend::new().on(VectorPath::Scalar).unwrap();
        for case in workload().cases {
            let output = run(&scalar, &case);
            std::fs::write(folder.join(format!("{}.f32", case.kernel)), output).unwrap();
        }
    }
    let mut forced = 0;
    for path in VectorPath::ALL.iter().filter(|path| path.is_available()) {
        forced += 1;
        for case in workload().cases {
            let backend = CpuBackend::new().on(*path).unwrap();
            let far = case.deviation(
                &run(&backend, &case),
                &reference("cpu_reference", &case.kernel),
            );
            let bound = tolerance(case.kernel().unwrap().precision);
            println!("{path:?} {}: {far:.2e}", case.kernel);
            assert!(far <= bound, "{path:?} {}: {far} > {bound}", case.kernel);
        }
    }
    assert!(
        forced >= 2,
        "every supported architecture has a vector path"
    );
}

#[test]
fn workload_complete() {
    let workload = workload();
    let mut all: Vec<_> = Kernel::all().map(Kernel::name).collect();
    all.sort_unstable();
    // Each neural operator in each precision of its weights, and the two kernels of measured reconstruction.
    assert_eq!(all.len(), 4 * 3 + 2);
    for cases in [&workload.cases, &workload.timing] {
        let mut named: Vec<_> = cases.iter().map(|case| case.kernel.clone()).collect();
        named.sort_unstable();
        assert_eq!(named, all);
    }
}

#[test]
fn f16_present_and_absent() {
    let _gpu = gpu();
    if !has_adapter() {
        return;
    }
    for half in [true, false] {
        let settings = Settings {
            half,
            ..Settings::new(TILE_MIN)
        };
        let backend = pollster::block_on(PortableBackend::new(settings, Meter::new())).unwrap();
        println!("{:?} half {}", backend.device(), backend.uses_half());
        assert!(half || !backend.uses_half(), "the masked feature is used");
        for case in workload().cases {
            let output = run(&backend, &case);
            let far = case.deviation(&output, &reference("cpu_reference", &case.kernel));
            println!("{}: {far:.2e}", case.kernel);
            assert!(
                far <= tolerance(case.kernel().unwrap().precision),
                "{}: {far}",
                case.kernel
            );
        }
    }
}

/// The device that every clause about `wgpu` needs, set up as the test asks.
fn portable(settings: Settings, meter: &Meter) -> PortableBackend {
    let opened = PortableBackend::new(settings, meter.clone());
    pollster::block_on(opened).unwrap_or_else(|error| panic!("wgpu: {error}"))
}

fn has_adapter() -> bool {
    devices().contains(&"wgpu")
}

/// The interval since the clock was made.
struct Elapsed(Instant);

impl Clock for Elapsed {
    fn milliseconds(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1e3
    }
}

/// Whether this is a host whose speed the plan judges: `mac-local` or `slurm-gpu`.
fn judges_speed() -> bool {
    let environment = std::env::var("PHOTO_TO_SOLID_ENVIRONMENT");
    environment.is_ok_and(|name| ["mac-local", "slurm-gpu"].contains(&name.as_str()))
}

fn number(key: &str) -> f64 {
    let limits = Limits::parse(&text("configs/limits.json")).unwrap();
    limits.scalar(key, "number").unwrap()
}

#[test]
fn limits() {
    let _gpu = gpu();
    if !has_adapter() {
        return;
    }
    let bytes = Limits::parse(&text("configs/limits.json")).unwrap();
    assert_eq!(bytes.scalar("tile_min", "bytes").unwrap() as u64, TILE_MIN);
    let backend = portable(Settings::new(TILE_MIN), &Meter::new());
    assert_eq!(backend.granted(), backend.adapter_limits());
    let less = Settings {
        reduced: Some((TILE_MIN - 1, TILE_MIN - 1)),
        ..Settings::new(TILE_MIN)
    };
    let refused = pollster::block_on(PortableBackend::new(less, Meter::new()));
    assert!(matches!(
        refused.err(),
        Some(BackendError::LimitTooLow { .. })
    ));
}

#[test]
fn limits_planned() {
    let _gpu = gpu();
    if !has_adapter() {
        return;
    }
    // The defaults of the WebGPU specification, and then lower ones down to a single tile.
    for reduced in [
        (256 << 20, 128 << 20),
        (40 << 20, 20 << 20),
        (TILE_MIN, TILE_MIN),
    ] {
        let meter = Meter::new();
        let settings = Settings {
            reduced: Some(reduced),
            ..Settings::new(TILE_MIN)
        };
        let backend = portable(settings, &meter);
        let granted = reduced.0.min(reduced.1);
        assert_eq!(
            backend.granted().buffer.min(backend.granted().binding),
            granted
        );
        assert_eq!(backend.largest_buffer(), Some(granted));
        let workload = workload();
        for case in workload.cases.iter().chain(&workload.timing) {
            run(&backend, case);
        }
        // Its gathered inputs take more than one tile, so the positions have to be divided too.
        run(
            &backend,
            &Case {
                kernel: "conv3d-fp16".to_owned(),
                seed: 1,
                rows: 1,
                columns: 16,
                positions: 32 * 32 * 32,
                shape: [32, 32, 32],
            },
        );
        assert!(meter.largest() > 0 && meter.largest() <= granted);

        // A layer many times larger than the limits is divided into tiles within them.
        for kernel in Kernel::all().map(Kernel::name) {
            let wide = Case {
                seed: 1,
                // A row of a descriptor or of planes is short, so it takes more of them.
                rows: if Kernel::find(&kernel).unwrap().operator.is_stereo() {
                    1 << 21
                } else {
                    1 << 14
                },
                kernel,
                columns: 256,
                positions: 4096,
                shape: [64, 64, 1],
            };
            let layer = Layer {
                extra: Vec::new(),
                ..Case {
                    positions: 1,
                    shape: [64, 1, 1],
                    ..wide.clone()
                }
                .layer()
                .unwrap()
            };
            let layer = Layer {
                positions: wide.positions,
                outputs: if layer.outputs == layer.positions {
                    wide.positions
                } else {
                    layer.outputs
                },
                ..layer
            };
            let bounds = TileBounds {
                tile_bytes: 1 << 40,
                largest_buffer: Some(granted),
                chunk_max: None,
            };
            let tiles = layer.tiles(bounds).unwrap();
            assert!(tiles.len() > 1);
            assert_eq!(
                tiles.iter().map(|tile| tile.end - tile.start).sum::<u32>(),
                layer.rows
            );
            for tile in tiles {
                let rows = tile.end - tile.start;
                let weights = u64::from(rows * layer.weight_rows) * layer.row_bytes;
                assert!(layer.output_bytes(rows) + OUTPUT_TAIL <= granted);
                assert!(weights <= granted);
            }
        }
        let call = workload.timing[3].with_call(1, |call| backend.footprint(&call));
        assert!(call.unwrap() > 0);
    }
}

#[test]
fn real_device_errors() {
    let _gpu = gpu();
    if !has_adapter() {
        return;
    }
    let step = Step::Gather(Operator::MatrixProduct);
    let own = step.wgsl(Element::Single);
    let broken = "fn main( {".to_owned();
    // A binding that the pipeline's layout lacks.
    let mismatched = own.replace("@binding(3)", "@binding(7)");
    let case = &workload().cases[3];
    for text in [broken, mismatched] {
        let settings = Settings {
            half: false,
            texts: [(step, text)].into(),
            ..Settings::new(TILE_MIN)
        };
        let backend = portable(settings, &Meter::new());
        let ended = case.with_call(1, |call| pollster::block_on(backend.dispatch(call)));
        let error = ended.unwrap().unwrap_err();
        assert!(matches!(error, BackendError::Pipeline(_)), "{error}");
    }
    // More workgroups along one axis than any device grants.
    let wide = Case {
        kernel: "conv3d-fp16".to_owned(),
        seed: 1,
        rows: 1,
        columns: 3000,
        positions: 1,
        shape: [1, 1, 1],
    };
    let backend = portable(Settings::new(TILE_MIN), &Meter::new());
    let ended = wide.with_call(1, |call| pollster::block_on(backend.dispatch(call)));
    let error = ended.unwrap().unwrap_err();
    assert!(matches!(error, BackendError::Validation(_)), "{error}");
    // The device survives its own refusal.
    run(&backend, case);

    for device in ["wgpu-broken", "wgpu-mismatched", "wgpu-over-limit"] {
        let (host, state) = scripted(device);
        assert_eq!(state, JobState::Completed, "{device}: {:?}", host.log());
        assert!(has(&host, "on cpu: "), "{device}");
        assert!(has(&host, LOWEST), "{device}: {:?}", host.log());
    }
}

#[test]
fn tiled_weights() {
    let _gpu = gpu();
    for precision in ["int4", "int8", "fp16"] {
        for device in devices() {
            // `unavailable` leaves the CPU backend with its widest vectors.
            let absent = if *device == "cpu" { ";unavailable" } else { "" };
            let (host, state) = scripted(&format!("{device};precision={precision}{absent}"));
            assert_eq!(
                state,
                JobState::Completed,
                "{device} {precision}: {:?}",
                host.log()
            );
            let name = format!("network-{precision}");
            let workload = workload();
            let network = workload
                .networks
                .iter()
                .find(|network| network.name == name);
            let layers: Vec<_> = network
                .unwrap()
                .layers
                .iter()
                .map(|case| case.layer().unwrap())
                .collect();
            let stored: u64 = layers
                .iter()
                .map(|layer| u64::from(layer.rows * layer.weight_rows) * layer.row_bytes)
                .sum();
            let tiles = host.lines("tile ").len();
            assert!(tiles > layers.len(), "no layer has more than one tile");
            // Each tile's weights are read by themselves, right before what the backend needs for it.
            let log = host.log();
            let start = log
                .iter()
                .position(|line| line.starts_with("run geometry"))
                .unwrap();
            let taken: Vec<_> = log[start + 4..]
                .iter()
                .take_while(|line| !line.starts_with("computed"))
                .filter_map(|line| line.strip_prefix("allocate "))
                .map(|line| line.rsplit(' ').next().unwrap().parse::<u64>().unwrap())
                .collect();
            assert_eq!(taken.len(), 2 * tiles, "{log:?}");
            let read: Vec<_> = taken.iter().copied().step_by(2).collect();
            assert_eq!(
                read.iter().sum::<u64>(),
                stored,
                "a weight row was read twice or never"
            );
            let tier = if *device == "cpu" {
                MemoryTier::Minimum
            } else {
                MemoryTier::Balanced
            };
            let together = |layer: &Layer| u64::from(layer.rows_together * layer.weight_rows);
            let least = layers.iter().map(|layer| together(layer) * layer.row_bytes);
            let bound = least.max().unwrap().max(tile_bytes(tier));
            assert!(read.iter().all(|bytes| *bytes <= bound), "{read:?} {bound}");
        }
        let workload = workload();
        let name = format!("network-{precision}");
        let network = workload
            .networks
            .iter()
            .find(|network| network.name == name)
            .unwrap();
        let whole = pollster::block_on(uninterrupted(&CpuBackend::new(), &network.layers)).unwrap();
        let far = deviation(&whole, &reference("external_reference", &name));
        let precision = network.layers[0].kernel().unwrap().precision;
        assert!(far <= tolerance(precision), "{name}: {far}");
    }

    // What a backend allocates for a tile of a wide model stays near the tile's size, far below the widened model.
    let wide = [1u32 << 12, 1 << 11];
    let (tile, positions) = (1u64 << 20, 4);
    for kernel in Kernel::all().filter(|kernel| kernel.operator == Operator::MatrixProduct) {
        let row = kernel.precision.row_bytes(wide[1]);
        let rows = (tile / (u64::from(wide[1]) * 4)) as u32;
        let (activations, weights) = (
            vec![0; wide[1] as usize * 16],
            vec![0; (u64::from(rows) * row) as usize],
        );
        let name = kernel.name();
        let call = KernelCall {
            kernel: &name,
            inputs: &[&activations, &weights, &[]],
            parameters: &[rows, wide[1], positions, 0, 0, 0],
            output_bytes: u64::from(rows * positions) * 4,
            submission: 1,
        };
        for device in devices() {
            let backend = pollster::block_on(Real.start(device)).unwrap();
            let footprint = backend.footprint(&call);
            assert!(
                footprint > 0 && footprint < 3 * tile,
                "{device} {name}: {footprint}"
            );
            assert!(footprint * 8 < u64::from(wide[0]) * u64::from(wide[1]) * 4);
        }
    }

    // The zero points of the INT8 cases are those of asymmetric weights: neither all equal nor the middle of the codes.
    let workload = workload();
    let int8 = workload
        .cases
        .iter()
        .find(|case| case.kernel == "matmul-int8")
        .unwrap();
    let blocks = int8.weights().unwrap();
    let zeros: BTreeSet<u8> = blocks
        .as_chunks::<72>()
        .0
        .iter()
        .map(|block| block[4])
        .collect();
    assert!(
        zeros.len() > 2 && zeros.iter().any(|zero| *zero != 128),
        "{zeros:?}"
    );

    // The FP16 form replaces a quantised one that is too slow, as measured or when slowed on purpose.
    let bar = number("dequant_ratio_min");
    let quantised = &workload.timing[7];
    assert_eq!(quantised.kernel, "matmul-int8");
    let reduced = Workload {
        cases: Vec::new(),
        networks: Vec::new(),
        timing: vec![workload.timing[3].clone(), quantised.clone()],
    };
    let clock = Elapsed(Instant::now());
    let bench = Workbench {
        workload: &reduced,
        tolerance: &tolerance,
        clock: &clock,
        unit: &|| {},
    };
    for device in devices() {
        let backend = pollster::block_on(Real.start(device)).unwrap();
        let measured = pollster::block_on(bench.measure(backend.as_ref(), None, None)).unwrap();
        let ratio = measured.quantised[&quantised.kernel];
        println!("{device}: the throughput of INT8 is {ratio:.2} of that of FP16");
        for ratio in [ratio, bar, bar * 0.99] {
            let form = weight_form(ratio, bar, MemoryTier::Full, |tier| {
                tier <= MemoryTier::Reduced
            });
            if ratio >= bar {
                assert_eq!(form, WeightForm::Quantised);
                continue;
            }
            assert_eq!(form, WeightForm::Fp16(MemoryTier::Reduced));
            let (layer, weights) = quantised.fp16_form().unwrap();
            let activations = quantised.activations();
            let output = quantised.dispatch(backend.as_ref(), &layer, &activations, &weights);
            let output = pollster::block_on(output).unwrap();
            let far = deviation(&output, &run(&CpuBackend::new(), quantised));
            assert!(far <= tolerance(WeightPrecision::Int8), "{device}: {far}");
        }
        let nowhere = weight_form(bar / 2.0, bar, MemoryTier::Full, |_| false);
        assert_eq!(nowhere, WeightForm::Quantised);
    }
    let slow = Script::parse("cpu;slow=400").unwrap();
    let kernels = ["matmul-fp16"];
    let slowed = Rc::new(OnlySlow(
        Faulty::new(Rc::new(CpuBackend::new()), &slow, Rc::new(|_: &str| {})),
        kernels,
    ));
    let measured = pollster::block_on(bench.measure(slowed.as_ref(), None, None)).unwrap();
    let ratio = measured.quantised[&quantised.kernel];
    assert!(ratio < bar, "{ratio}");
    let form = weight_form(ratio, bar, MemoryTier::Balanced, |_| true);
    assert_eq!(form, WeightForm::Fp16(MemoryTier::Balanced));
}

/// A backend that is slow on every kernel but the named one.
struct OnlySlow(Faulty, [&'static str; 1]);

impl Component for OnlySlow {
    fn info(&self) -> ComponentInfo {
        self.0.info()
    }
}

impl ComputeBackend for OnlySlow {
    fn kernels(&self) -> Vec<String> {
        self.0.kernels()
    }

    fn device(&self) -> DeviceReport {
        self.0.device()
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        self.0.footprint(call)
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        self.0.reacquire()
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        if self.1.contains(&call.kernel) {
            return Box::pin(async move { CpuBackend::new().dispatch(call).await });
        }
        self.0.dispatch(call)
    }
}

#[test]
fn external_reference() {
    let scalar = CpuBackend::new().on(VectorPath::Scalar).unwrap();
    let workload = workload();
    for case in &workload.cases {
        let far = case.deviation(
            &run(&scalar, case),
            &reference("external_reference", &case.kernel),
        );
        println!("{}: {far:.2e}", case.kernel);
        assert!(
            far <= tolerance(case.kernel().unwrap().precision),
            "{}: {far}",
            case.kernel
        );
    }
    if std::env::var("PHOTO_TO_SOLID_ENVIRONMENT").as_deref() == Ok("linux-ci") {
        let mut python = std::process::Command::new("python3");
        let ended = python
            .arg("scripts/compute_references.py")
            .current_dir(root())
            .status();
        assert!(
            ended.unwrap().success(),
            "PyTorch gives other outputs than those stored"
        );
    }
}

#[derive(Default)]
struct Notes(RefCell<BTreeMap<String, String>>);

impl Journal for Notes {
    fn load<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Option<String>> {
        Box::pin(std::future::ready(self.0.borrow().get(name).cloned()))
    }

    fn store<'a>(&'a self, name: &'a str, text: &'a str) -> LocalFuture<'a, Result<(), String>> {
        self.0.borrow_mut().insert(name.to_owned(), text.to_owned());
        Box::pin(std::future::ready(Ok(())))
    }
}

struct Found(Measured);

impl Measurer for Found {
    fn measure<'a>(&'a self, _: &'a Subject) -> LocalFuture<'a, Result<Measured, String>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

#[test]
fn multicore_ratio() {
    let workload = workload();
    let clock = Elapsed(Instant::now());
    let bench = Workbench {
        workload: &workload,
        tolerance: &tolerance,
        clock: &clock,
        unit: &|| {},
    };
    let (measured, steals) = pollster::block_on(bench.multicore()).unwrap();
    let ratio = measured.ratio.unwrap();
    println!("four workers reach {ratio:.2} times the throughput of one, with {steals} steals");
    let bar = number("multicore_ratio_min");
    if judges_speed() {
        assert!(ratio >= bar, "{ratio}");
    }
    assert!(common::steals_from_a_busy_worker(measure::WORKERS) > Some(0));
    let limits = Limits::parse(&text("configs/limits.json")).unwrap();
    let key = HostKey {
        build: "test".to_owned(),
        operating_system: "test".to_owned(),
        device: CpuBackend::new().device().device,
        version: CpuBackend::new().device().version,
    };
    for (ratio, workers) in [
        (ratio, if ratio >= bar { 4 } else { 1 }),
        (bar, 4),
        (bar * 0.99, 1),
    ] {
        let notes = Notes::default();
        let gate = Gate::new(&notes, &limits).unwrap();
        let found = Found(Measured {
            ratio: Some(ratio),
            ..measured.clone()
        });
        let verdict = pollster::block_on(gate.admit(&Subject::Multicore, &key, &found));
        assert_eq!(measure::workers(&verdict), workers, "{ratio}: {verdict:?}");
        let backend = CpuBackend::new();
        backend.set_workers(measure::workers(&verdict));
        assert_eq!(backend.workers(), workers);
        run(&backend, &workload.cases[0]);
    }
}

#[test]
fn native_falls_to_wgpu() {
    let _gpu = gpu();
    if !has_adapter() {
        return;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let native = compute_backend::gpu::metal::backend(None, TILE_MIN, Meter::new());
    #[cfg(any(target_os = "linux", target_os = "android", windows))]
    let native = compute_backend::gpu::vulkan::backend(
        compute_backend::gpu::vulkan::driver_library(),
        compute_backend::gpu::vulkan::DeviceChoice::Any,
        TILE_MIN,
        Meter::new(),
    );
    let native: Rc<dyn ComputeBackend> = Rc::new(native.unwrap());
    let own = native.info().id;
    let wgpu = Rc::new(portable(Settings::new(TILE_MIN), &Meter::new()));
    let all: BTreeSet<_> = Kernel::all().map(Kernel::name).collect();
    let missing = "conv3d-int8".to_owned();
    let mut rest = all.clone();
    rest.remove(&missing);
    for taken in [BTreeSet::new(), rest] {
        let dispatcher = Dispatcher::default();
        dispatcher.add(Rc::new(CpuBackend::new()), &Permission::All);
        dispatcher.add(Rc::clone(&wgpu) as Rc<dyn ComputeBackend>, &Permission::All);
        dispatcher.add(Rc::clone(&native), &Permission::Only(taken.clone()));
        let _ = wgpu.take_dispatched();
        for case in workload().cases {
            let backend = dispatcher.route(&case.kernel).unwrap();
            let expected = if taken.contains(&case.kernel) {
                own.as_str()
            } else {
                "wgpu"
            };
            assert_eq!(backend.info().id, expected, "{}", case.kernel);
            let output = run(backend.as_ref(), &case);
            let far = case.deviation(&output, &reference("cpu_reference", &case.kernel));
            assert!(far <= tolerance(case.kernel().unwrap().precision));
        }
        let ran: BTreeSet<_> = wgpu.take_dispatched().into_iter().collect();
        assert_eq!(ran, all.difference(&taken).cloned().collect());
    }
}

#[test]
fn wgpu_pin() {
    // Without the exact pin, the next update of the lockfile would take another version.
    let pinned = text("Cargo.toml").contains("\nwgpu = { version = \"=31.0.1\",");
    assert!(pinned, "the workspace does not pin the version");
    let lock = text("Cargo.lock");
    let mut found = lock
        .split("[[package]]")
        .filter(|entry| entry.contains("\nname = \"wgpu\"\n"));
    assert!(found.next().unwrap().contains("\nversion = \"31.0.1\"\n"));
    assert!(found.next().is_none(), "two versions of wgpu are resolved");
}

/// Words that only types of a vendor's or platform's interface have.
const VENDOR: [&str; 12] = [
    "wgpu",
    "ash",
    "vk",
    "naga",
    "objc2",
    "MTL",
    "MPS",
    "CUdeviceptr",
    "CUcontext",
    "Ort",
    "openvino",
    "web_sys",
];

/// The signatures of every public trait in a source text that name a vendor's type.
fn vendor_types(source: &str) -> Vec<String> {
    let code: Vec<_> = source
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        .collect();
    let code = code.join("\n");
    let mut found = Vec::new();
    for (start, _) in code.match_indices("pub trait ") {
        let mut depth = 0;
        let end = code[start..].char_indices().find_map(|(index, letter)| {
            depth += match letter {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            (depth == 0 && letter == '}').then_some(start + index)
        });
        let body = &code[start..end.unwrap()];
        let mut words = body.split(|letter: char| !(letter.is_alphanumeric() || letter == '_'));
        if words.any(|word| {
            VENDOR.iter().any(|vendor| {
                let rest = word.strip_prefix(vendor);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_uppercase))
            })
        }) {
            found.push(body.lines().next().unwrap().to_owned());
        }
    }
    found
}

#[test]
fn neutral_signatures() {
    let mut traits = 0;
    for folder in ["core-contracts", "orchestrator", "compute-backend"] {
        let mut open = vec![root().join("crates").join(folder).join("src")];
        while let Some(path) = open.pop() {
            if path.is_dir() {
                open.extend(
                    std::fs::read_dir(path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
            } else if path.extension().is_some_and(|kind| kind == "rs") {
                // The text holds what every Cargo feature and target compiles.
                let source = std::fs::read_to_string(&path).unwrap();
                traits += source.matches("pub trait ").count();
                assert_eq!(
                    vendor_types(&source),
                    Vec::<String>::new(),
                    "{}",
                    path.display()
                );
            }
        }
    }
    assert!(traits > 20);
    for named in [
        "wgpu::Buffer",
        "vk::Device",
        "MTLBuffer",
        "CUdeviceptr",
        "&ash::Device",
    ] {
        let injected = format!("pub trait ComputeBackend {{\n    fn raw(&self) -> {named};\n}}");
        assert_eq!(vendor_types(&injected).len(), 1, "{named}");
    }
}

#[test]
fn weight_version() {
    let _gpu = gpu();
    let workload = workload();
    let cases = &workload.networks[1].layers;
    let current = VERSION;
    let others = [
        ContractVersion::new(current.major + 1, 0),
        ContractVersion::new(current.major - 1, current.minor),
        ContractVersion::new(current.major, current.minor + 1),
    ];
    for version in others {
        let file = weight_file(cases, version).unwrap();
        assert_eq!(
            Header::read(&file, file.len() as u64),
            Err(WeightError::Version(version))
        );
        for device in devices() {
            let (host, state) = scripted(&format!(
                "{device};version={}.{}",
                version.major, version.minor
            ));
            assert_eq!(state, JobState::Failed, "{device} {version:?}");
            assert!(
                !has(&host, "tile ") && !has(&host, "allocate heap 1152"),
                "{device}: a kernel ran"
            );
        }
    }
    for device in devices() {
        let same = format!("{device};version={}.{}", current.major, current.minor);
        assert_eq!(scripted(&same).1, JobState::Completed);
    }
    let later = ContractVersion::new(current.major, current.minor + 3);
    assert!(
        accepts(later, current),
        "an earlier minor version is refused"
    );
    assert!(!accepts(current, later));
}

/// A backend from this crate, which is not the one that holds the defaults.
struct Replacement(ContractVersion, Cell<u32>);

impl Component for Replacement {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "replacement".to_owned(),
            contract: self.0,
        }
    }
}

impl ComputeBackend for Replacement {
    fn kernels(&self) -> Vec<String> {
        vec!["matmul-fp16".to_owned()]
    }

    fn device(&self) -> DeviceReport {
        CpuBackend::new().device()
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    fn footprint(&self, _: &KernelCall<'_>) -> u64 {
        0
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        self.1.set(self.1.get() + 1);
        Box::pin(async move { CpuBackend::new().dispatch(call).await })
    }
}

#[test]
fn swap_compute_backend() {
    let own = contract_version(ComponentKind::ComputeBackend);
    let mut catalogue = Catalogue::default();
    catalogue
        .compute_backend(Rc::new(CpuBackend::new()))
        .unwrap();
    let replacement = Rc::new(Replacement(own, Cell::new(0)));
    catalogue
        .compute_backend(Rc::clone(&replacement) as Rc<dyn ComputeBackend>)
        .unwrap();
    let id = |selection: &Selection| {
        let chosen = catalogue.chosen_compute_backend(selection).unwrap();
        run(chosen.as_ref(), &workload().cases[3]);
        chosen.info().id
    };
    assert_eq!(id(&Selection::new()), "cpu");
    assert_eq!(replacement.1.get(), 0);
    let chosen = Selection::from([(ComponentKind::ComputeBackend, "replacement".to_owned())]);
    assert_eq!(id(&chosen), "replacement");
    assert_eq!(replacement.1.get(), 1);

    let other = Replacement(ContractVersion::new(own.major + 1, 0), Cell::new(0));
    let refused = catalogue.compute_backend(Rc::new(other));
    assert!(matches!(refused, Err(ComponentError::Version(_))));

    for neighbour in ["core-contracts", "artefact-store", "orchestrator"] {
        let manifest = text(&format!("crates/{neighbour}/Cargo.toml"));
        assert!(
            !manifest.contains("compute-backend"),
            "{neighbour} names the default's crate"
        );
    }
}

/// The kernels that the weights of the component table add, on every vector path and with stealing workers (`A-071`, `A-072`).
#[test]
fn added_kernels_on_cpu() {
    let workload: Workload =
        serde_json::from_str(&text("tests/fixtures/compute/operators.json")).unwrap();
    let named: BTreeSet<_> = workload
        .cases
        .iter()
        .map(|case| case.kernel.clone())
        .collect();
    let added: BTreeSet<_> = Kernel::added().map(Kernel::name).collect();
    assert_eq!(named, added);
    assert!(added.is_disjoint(&Kernel::all().map(Kernel::name).collect()));
    let paths = VectorPath::ALL.iter().filter(|path| path.is_available());
    for case in &workload.cases {
        let scalar = CpuBackend::new().on(VectorPath::best()).unwrap();
        let expected = run(&scalar, case);
        assert!(expected.iter().any(|byte| *byte != 0), "{}", case.kernel);
        for path in paths.clone() {
            let output = run(&CpuBackend::new().on(*path).unwrap(), case);
            let far = case.deviation(&output, &expected);
            assert!(
                far <= tolerance(WeightPrecision::Fp32),
                "{path:?} {case:?}: {far}"
            );
        }
        for (workers, order) in [(2, StealOrder::Even), (4, StealOrder::Forced(1))] {
            let several = CpuBackend::new().with_workers(workers, order);
            assert_eq!(run(&several, case), expected, "{workers} {case:?}");
        }
    }
}
