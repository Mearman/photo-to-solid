//! The compute backends of the test application, and the tests that run inside one of its stage workers.
//!
//! The act `compute` either rehearses a script, as on every host, or runs the test that `case=` names. What a test finds goes to the log, and what it finds wrong fails the stage.

use std::cell::Cell;
use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::cpu::steal::StealOrder;
use compute_backend::cpu::web::{WebCpuBackend, has_threads};
use compute_backend::gpu::portable::{PortableBackend, Settings};
use compute_backend::kernel::WeightPrecision;
use compute_backend::measure::Workbench;
use compute_backend::meter::Meter;
use compute_backend::testing::{CpuOnly, Devices, Rehearsal, describe, uninterrupted};
use compute_backend::workload::{Case, FileNetwork, Workload, deviation};
use core_contracts::LocalFuture;
use core_contracts::component::{BackendError, ComputeBackend};
use core_contracts::ladder::MemoryTier;
use core_contracts::limits::Limits;
use core_contracts::names::StageKind;
use core_contracts::schema::Diagnostic;
use core_contracts::stage::{StageContext, StageError};
use orchestrator::compute::{Run, Surroundings, TileBounds};
use orchestrator::dispatch::{Dispatcher, Permission};
use orchestrator::governor::{Bounds, HostProbe, MemoryTelemetry, WeightForm, weight_form};
use probe_web::{HostSigns, WebClock, WebProbe};
use runtime_testkit::mocks::Compute;

const WORKLOAD: &str = include_str!("../../../tests/fixtures/compute/dispatch_workload.json");
const LIMITS: &str = include_str!("../../../configs/limits.json");
const TOLERANCES: &str = include_str!("../../../configs/parity_tolerances.json");

macro_rules! references {
    ($($name:literal,)+) => {
        /// The stored output of the scalar CPU kernels for one case.
        fn reference(kernel: &str) -> Result<&'static [u8], String> {
            match kernel {
                $($name => Ok(include_bytes!(concat!(
                    "../../../tests/fixtures/compute/cpu_reference/", $name, ".f32"
                ))),)+
                _ => Err(format!("no reference for {kernel}")),
            }
        }
    };
}

references! {
    "attention-fp16", "attention-int8", "attention-int4",
    "conv3d-fp16", "conv3d-int8", "conv3d-int4",
    "sparse-conv3d-fp16", "sparse-conv3d-int8", "sparse-conv3d-int4",
    "matmul-fp16", "matmul-int8", "matmul-int4",
    "nearest-fp32", "plane-cost-fp32",
}

type Outcome = Result<(), String>;
type Log<'a> = &'a dyn Fn(&str);

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if $condition {
        } else {
            return Err(format!($($message)+));
        }
    };
}

fn limits() -> Result<Limits, String> {
    Limits::parse(LIMITS).map_err(|error| error.to_string())
}

fn bounds() -> Result<Bounds, String> {
    Bounds::read(&limits()?).map_err(|error| error.to_string())
}

fn workload() -> Result<Workload, String> {
    serde_json::from_str(WORKLOAD).map_err(|error| error.to_string())
}

fn tolerance(precision: WeightPrecision) -> f64 {
    let all: serde_json::Value = serde_json::from_str(TOLERANCES).unwrap_or_default();
    let key = precision.name().to_uppercase();
    // A missing figure is 0, which nothing keeps.
    all["tensor_outputs"]["values"][key]["value"]
        .as_f64()
        .unwrap_or_default()
}

/// What this worker's script tells about itself.
#[derive(Clone, Debug)]
pub struct Surrounding {
    /// The address of the script that starts a kernel worker.
    pub kernels: String,
    /// The touch points that the page has seen.
    pub touch_points: u32,
    /// Whether a desktop engine is made to count as mobile.
    pub counts_as_mobile: bool,
}

/// The backends in one worker.
pub struct WebCompute(pub Surrounding);

impl WebCompute {
    fn mobile(&self) -> bool {
        self.0.counts_as_mobile || HostSigns::read(self.0.touch_points).is_mobile()
    }

    async fn portable(
        &self,
        settings: Settings,
        meter: &Meter,
    ) -> Result<PortableBackend, BackendError> {
        PortableBackend::new(settings, meter.clone()).await
    }

    fn settings(&self) -> Result<Settings, String> {
        let bounds = bounds()?;
        let mut settings = Settings::new(bounds.tile_min);
        settings.chunk_max = self.mobile().then_some(bounds.mobile_chunk);
        Ok(settings)
    }

    /// The portable backend, or `None` with a line in the log where the engine exposes no adapter. The harness knows which engines must have one.
    async fn adapter(
        &self,
        settings: Settings,
        meter: &Meter,
        log: Log<'_>,
    ) -> Result<Option<PortableBackend>, String> {
        match self.portable(settings, meter).await {
            Ok(backend) => {
                log(&format!(
                    "adapter {} {:?}",
                    backend.interface(),
                    backend.device()
                ));
                Ok(Some(backend))
            }
            Err(BackendError::Unavailable(reason)) => {
                log(&format!("no adapter {reason}"));
                Ok(None)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    async fn case(&self, name: &str, context: &dyn StageContext, log: Log<'_>) -> Outcome {
        match name {
            "cpu_deterministic" => self.cpu_deterministic(log).await,
            "cpu_cross_isa" => self.cpu_cross_isa(log).await,
            "cpu_only_scalar" => self.cpu_only_scalar(log).await,
            "live_probes" => self.live_probes(log).await,
            "wgsl_workload" => self.wgsl_workload(log).await,
            "tiled_weights" => self.tiled_weights(context, log).await,
            "measured_peak" => self.measured_peak(log).await,
            "limits" => self.limits(log).await,
            "limits_planned" => self.limits_planned(log).await,
            "f16_present_and_absent" => self.f16_present_and_absent(log).await,
            "chunk_bound" => self.chunk_bound(context, log).await,
            "inflight_cap" => self.inflight_cap(context, log),
            _ => Err(format!("no case {name}")),
        }
    }

    async fn cpu_deterministic(&self, log: Log<'_>) -> Outcome {
        let workload = workload()?;
        let threads = has_threads();
        log(&format!("threads {threads}"));
        let mut steals = 0;
        for case in workload.cases.iter().chain(&workload.timing[..4]) {
            let alone = whole(&CpuBackend::new(), case).await?;
            for (workers, order) in [
                (2, StealOrder::Even),
                (4, StealOrder::Forced(0)),
                (3, StealOrder::Forced(1)),
            ] {
                let backend = WebCpuBackend::new(&self.0.kernels, workers, order);
                ensure!(!threads || backend.workers() == workers, "one worker runs");
                let output = whole(&backend, case).await?;
                ensure!(
                    output == alone,
                    "{} differs with {workers} workers",
                    case.kernel
                );
                steals += backend.steals();
            }
        }
        log(&format!("steals {steals}"));
        ensure!(!threads || steals > 0, "no worker ever robbed another");
        Ok(())
    }

    async fn cpu_cross_isa(&self, log: Log<'_>) -> Outcome {
        let path = CpuBackend::new().path();
        log(&format!("path {path:?}"));
        compare(&CpuBackend::new(), log).await
    }

    async fn cpu_only_scalar(&self, log: Log<'_>) -> Outcome {
        let backend = WebCpuBackend::new(&self.0.kernels, 4, StealOrder::Even);
        log(&format!(
            "path {:?} workers {}",
            CpuBackend::new().path(),
            backend.workers()
        ));
        compare(&backend, log).await
    }

    async fn live_probes(&self, log: Log<'_>) -> Outcome {
        let workload = workload()?;
        let case = workload.timing[3].clone();
        let probe = |extra: f64| {
            let case = case.clone();
            let throughput = Rc::new(move || {
                let case = case.clone();
                Box::pin(async move { throughput(&case, extra).await.ok() })
                    as LocalFuture<'static, _>
            });
            WebProbe::new(HostSigns::read(self.0.touch_points), throughput)
        };
        let live = probe(0.0);
        ensure!(
            live.free_memory().is_none(),
            "a browser reported free memory"
        );
        // The load is work of this very worker between the parts of the measurement, since a browser schedules other workers as it likes. Other programs only ever slow a measurement down, so the fastest of several is the one that they disturbed least.
        let (mut alone, mut loaded) = (0, 0);
        for _ in 0..5 {
            alone = alone.max(live.throughput().await.ok_or("no throughput")?);
            loaded = loaded.max(probe(2.0).throughput().await.ok_or("no throughput")?);
        }
        log(&format!("throughput {alone} alone, {loaded} under load"));
        ensure!(loaded * 4 < alone * 3, "{loaded} under load, {alone} alone");
        let bounds = bounds()?;
        let seconds = bounds.stage_seconds;
        for rate in [None, Some(1_000_000u64), Some(2_000_000)] {
            let given =
                Rc::new(move || Box::pin(std::future::ready(rate)) as LocalFuture<'static, _>);
            let given = WebProbe::new(HostSigns::read(self.0.touch_points), given);
            let budgets = bounds.measure(&given, &MemoryTelemetry::default()).await;
            let memory = if given.is_mobile() {
                bounds.inflight_cap
            } else {
                bounds.desktop_memory
            };
            ensure!(
                budgets.memory == memory,
                "the memory budget is {}",
                budgets.memory
            );
            let work = rate.map_or(bounds.default_work, |rate| (rate as f64 * seconds) as u64);
            ensure!(
                budgets.work == work,
                "the compute budget is {}",
                budgets.work
            );
        }
        Ok(())
    }

    async fn wgsl_workload(&self, log: Log<'_>) -> Outcome {
        let meter = Meter::new();
        let Some(backend) = self.adapter(self.settings()?, &meter, log).await? else {
            return on_the_cpu(log).await;
        };
        ensure!(
            backend.interface() == "webgpu",
            "{} is no WebGPU",
            backend.interface()
        );
        compare(&backend, log).await?;
        let ran = backend.take_dispatched();
        ensure!(ran.len() == workload()?.cases.len(), "{ran:?}");
        log(&format!("dispatched {}", ran.len()));
        Ok(())
    }

    async fn network(
        &self,
        context: &dyn StageContext,
        cases: &[Case],
        device: Option<Rc<dyn ComputeBackend>>,
        chunk_max: Option<u64>,
        log: Log<'_>,
    ) -> Result<Vec<u8>, String> {
        let network = FileNetwork::generate(cases)?;
        let dispatcher = Dispatcher::default();
        dispatcher.add(Rc::new(CpuBackend::new()), &Permission::All);
        if let Some(device) = device {
            dispatcher.add(device, &Permission::All);
        }
        let around = Surroundings {
            stage: StageKind::Reconstruction,
            dispatcher: &dispatcher,
            clock: &WebClock,
            report: &|_| {},
            note: &|note| log(&describe(&note)),
            throughput: 1e9,
            tile_bytes: &compute_backend::testing::tile_bytes,
            chunk_max,
        };
        let output = Run::new(context, around).compute(&network).await;
        output.map_err(|error| error.to_string())
    }

    async fn tiled_weights(&self, context: &dyn StageContext, log: Log<'_>) -> Outcome {
        for network in &workload()?.networks {
            let precision = network.layers[0].kernel()?.precision;
            let reference = uninterrupted(&CpuBackend::new(), &network.layers).await?;
            let meter = Meter::new();
            let device = self.adapter(self.settings()?, &meter, log).await?;
            let device = device.map(|device| Rc::new(device) as Rc<dyn ComputeBackend>);
            let output = self
                .network(context, &network.layers, device, None, log)
                .await?;
            let far = deviation(&output, &reference);
            log(&format!("{}: {far:.2e}", network.name));
            ensure!(far <= tolerance(precision), "{}: {far}", network.name);
            // The widened weights of the whole model, which no buffer ever holds.
            let mut widened = 0;
            for case in &network.layers {
                let layer = case.layer()?;
                widened += u64::from(layer.rows * layer.weight_rows * layer.weight_columns) * 4;
            }
            log(&format!(
                "the largest buffer has {} bytes, the widened model {widened}",
                meter.largest()
            ));
        }
        // The throughput of INT8 beside that of FP16, and what follows from it on either side of the bar.
        let mut reduced = workload()?;
        reduced.cases.clear();
        reduced.networks.clear();
        let kept = ["matmul-fp16", "matmul-int8"];
        reduced
            .timing
            .retain(|case| kept.contains(&case.kernel.as_str()));
        let bench = Workbench {
            workload: &reduced,
            tolerance: &tolerance,
            clock: &WebClock,
            unit: &|| {},
        };
        let measured = bench.measure(&CpuBackend::new(), None, None).await?;
        let ratio = measured.quantised.get("matmul-int8").copied();
        let ratio = ratio.ok_or("no ratio was recorded")?;
        log(&format!("ratio {ratio:.2}"));
        let bar = limits()?.scalar("dequant_ratio_min", "number");
        let bar = bar.map_err(|error| error.to_string())?;
        for ratio in [ratio, bar, bar * 0.99] {
            let form = weight_form(ratio, bar, MemoryTier::Full, |tier| {
                tier <= MemoryTier::Reduced
            });
            let expected = if ratio >= bar {
                WeightForm::Quantised
            } else {
                WeightForm::Fp16(MemoryTier::Reduced)
            };
            ensure!(form == expected, "{ratio}: {form:?}");
        }
        let quantised = &reduced.timing[1];
        let (layer, weights) = quantised.fp16_form()?;
        let activations = quantised.activations();
        let cpu = CpuBackend::new();
        let output = quantised.dispatch(&cpu, &layer, &activations, &weights);
        let far = deviation(&output.await?, &whole(&cpu, quantised).await?);
        ensure!(
            far <= tolerance(WeightPrecision::Int8),
            "the FP16 form: {far}"
        );
        Ok(())
    }

    async fn measured_peak(&self, log: Log<'_>) -> Outcome {
        let meter = Meter::new();
        let device = self.adapter(self.settings()?, &meter, log).await?;
        for tier in MemoryTier::ALL {
            for case in &workload()?.timing {
                let layer = case.layer()?;
                let limits = TileBounds {
                    tile_bytes: compute_backend::testing::tile_bytes(*tier) << 6,
                    largest_buffer: device.as_ref().and_then(ComputeBackend::largest_buffer),
                    chunk_max: None,
                };
                let tiles = layer.tiles(limits).map_err(|error| error.to_string())?;
                let tile = Case {
                    rows: tiles[0].end,
                    ..case.clone()
                };
                if let Some(device) = &device {
                    let planned = tile.with_call(1, |call| device.footprint(&call))?;
                    meter.reset();
                    whole(device, &tile).await?;
                    ensure!(
                        meter.peak() > 0 && meter.peak() <= planned,
                        "{} {tier:?}: {} of {planned}",
                        case.kernel,
                        meter.peak()
                    );
                    ensure!(meter.live() == 0, "{}: a buffer is left", case.kernel);
                }
                // The processor's part is what this worker's own allocator counts.
                let cpu = CpuBackend::new();
                let planned = tile.with_call(1, |call| cpu.footprint(&call))?;
                let (activations, weights) = (tile.activations(), tile.weights()?);
                let layer = tile.layer()?;
                crate::app::reset_peak();
                let output = tile.dispatch(&cpu, &layer, &activations, &weights).await?;
                let peak = crate::app::peak();
                drop(output);
                // The call itself, its future, and the names of its kernel take a little beside the buffers.
                const SMALL: u64 = 1 << 12;
                ensure!(
                    peak <= planned + SMALL,
                    "{} {tier:?} on the cpu: {peak} of {planned}",
                    case.kernel
                );
                let mut book = orchestrator::governor::EstimateBook::default();
                for part in [case.kernel.as_str(), "decode"] {
                    ensure!(book.record(part, peak / 2, peak), "no overrun was seen");
                    ensure!(
                        book.estimate(part, peak / 2) == peak,
                        "the estimate was not raised"
                    );
                    ensure!(
                        book.estimate("another part", 1) == 1,
                        "another part was raised"
                    );
                }
            }
        }
        Ok(())
    }

    async fn limits(&self, log: Log<'_>) -> Outcome {
        let Some(backend) = self.adapter(self.settings()?, &Meter::new(), log).await? else {
            return on_the_cpu(log).await;
        };
        let (own, granted) = (backend.adapter_limits(), backend.granted());
        log(&format!("granted {granted:?}"));
        ensure!(
            own == granted,
            "the adapter has {own:?}, the device {granted:?}"
        );
        Ok(())
    }

    async fn limits_planned(&self, log: Log<'_>) -> Outcome {
        let tile_min = bounds()?.tile_min;
        for reduced in [
            (256 << 20, 128 << 20),
            (40 << 20, 20 << 20),
            (tile_min, tile_min),
        ] {
            let meter = Meter::new();
            let mut settings = self.settings()?;
            settings.reduced = Some(reduced);
            let Some(backend) = self.adapter(settings, &meter, log).await? else {
                return on_the_cpu(log).await;
            };
            let granted = reduced.0.min(reduced.1);
            ensure!(
                backend.largest_buffer() == Some(granted),
                "another limit was granted"
            );
            compare(&backend, log).await?;
            for case in &workload()?.timing {
                whole(&backend, case).await?;
            }
            // Its gathered inputs take more than one tile, so the positions have to be divided too.
            let long = Case {
                kernel: "conv3d-fp16".to_owned(),
                seed: 1,
                rows: 1,
                columns: 16,
                positions: 32 * 32 * 32,
                shape: [32, 32, 32],
            };
            whole(&backend, &long).await?;
            ensure!(
                meter.largest() > 0 && meter.largest() <= granted,
                "a buffer has {} bytes",
                meter.largest()
            );
        }
        Ok(())
    }

    async fn f16_present_and_absent(&self, log: Log<'_>) -> Outcome {
        for half in [true, false] {
            let mut settings = self.settings()?;
            settings.half = half;
            let Some(backend) = self.adapter(settings, &Meter::new(), log).await? else {
                return on_the_cpu(log).await;
            };
            log(&format!("half {half} {}", backend.uses_half()));
            ensure!(half || !backend.uses_half(), "the masked feature is used");
            compare(&backend, log).await?;
        }
        Ok(())
    }

    async fn chunk_bound(&self, context: &dyn StageContext, log: Log<'_>) -> Outcome {
        let signs = HostSigns::read(self.0.touch_points);
        log(&format!("mobile {} {signs:?}", self.mobile()));
        ensure!(
            self.mobile(),
            "the host does not count as mobile: {signs:?}"
        );
        // An iPad's page calls its host a Mac, and its worker may do so too. Only the touch screen tells the two apart then.
        for (touch_points, mobile) in [(5, true), (0, false)] {
            let mac = HostSigns {
                platform: "MacIntel".to_owned(),
                touch_points,
                ..HostSigns::default()
            };
            ensure!(mac.is_mobile() == mobile, "{mac:?} is misjudged");
        }
        let chunk = bounds()?.mobile_chunk;
        for half in [true, false] {
            let meter = Meter::new();
            let mut settings = self.settings()?;
            settings.half = half;
            let Some(backend) = self.adapter(settings, &meter, log).await? else {
                continue;
            };
            // Weights of 96 MiB when widened, which only smaller tiles bring below the bound.
            let wide = Case {
                kernel: "matmul-int4".to_owned(),
                seed: 3,
                rows: 6144,
                columns: 4096,
                positions: 2,
                shape: [0; 3],
            };
            let device = Rc::new(backend) as Rc<dyn ComputeBackend>;
            let layer = wide.layer()?;
            let limits = TileBounds {
                tile_bytes: u64::MAX,
                largest_buffer: device.largest_buffer(),
                chunk_max: Some(chunk),
            };
            let tiles = layer.tiles(limits).map_err(|error| error.to_string())?;
            ensure!(tiles.len() > 1, "the bound divided nothing");
            let largest = Case {
                rows: tiles[0].end,
                ..wide
            };
            whole(device.as_ref(), &largest).await?;
            ensure!(
                meter.largest() < chunk,
                "a chunk has {} bytes",
                meter.largest()
            );
            log(&format!("the largest chunk has {} bytes", meter.largest()));
            for network in &workload()?.networks {
                self.network(
                    context,
                    &network.layers,
                    Some(Rc::clone(&device)),
                    Some(chunk),
                    log,
                )
                .await?;
            }
            ensure!(
                meter.largest() < chunk,
                "a chunk has {} bytes",
                meter.largest()
            );
        }
        // An output of 128 MiB, which only smaller tiles bring below the bound on any backend.
        let long = Case {
            kernel: "matmul-int4".to_owned(),
            seed: 3,
            rows: 8192,
            columns: 32,
            positions: 4096,
            shape: [0; 3],
        };
        let layer = long.layer()?;
        let tiles = layer.tiles(TileBounds {
            tile_bytes: u64::MAX,
            largest_buffer: None,
            chunk_max: Some(chunk),
        });
        for tile in tiles.map_err(|error| error.to_string())? {
            let bytes = layer.output_bytes(tile.end - tile.start);
            ensure!(bytes < chunk, "the output of a tile has {bytes} bytes");
        }
        // On the CPU backend the bound holds for the output of every tile.
        for network in &workload()?.networks {
            self.network(context, &network.layers, None, Some(chunk), log)
                .await?;
        }
        Ok(())
    }

    fn inflight_cap(&self, context: &dyn StageContext, log: Log<'_>) -> Outcome {
        ensure!(self.mobile(), "the host does not count as mobile");
        let bounds = bounds()?;
        let cap = bounds.allocation_cap(None, true).ok_or("there is no cap")?;
        let heap = core_contracts::names::MemoryKind::Heap;
        // The mock stage around this act holds a little of the budget, so the last byte below the cap is searched for.
        let refused = Cell::new(0u32);
        let mut held = Vec::new();
        let mut taken = 0;
        let step = 32 << 20;
        while taken <= cap {
            match context.allocate(heap, step) {
                Ok(block) => {
                    held.push(block);
                    taken += step;
                }
                Err(StageError::AllocationFailed { .. }) => {
                    refused.set(refused.get() + 1);
                    break;
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        log(&format!("{taken} bytes before the first refusal"));
        ensure!(
            refused.get() == 1 && taken < cap && taken + 2 * step > cap,
            "{taken} of {cap}"
        );
        Ok(())
    }
}

/// Runs a whole case as one dispatch.
async fn whole(backend: &dyn ComputeBackend, case: &Case) -> Result<Vec<u8>, String> {
    let layer = case.layer()?;
    case.dispatch(backend, &layer, &case.activations(), &case.weights()?)
        .await
}

/// What an engine without an adapter does in place of a case for the GPU: it completes the workload on the CPU backend, and says so.
async fn on_the_cpu(log: Log<'_>) -> Outcome {
    log("the workload runs on the cpu");
    compare(&CpuBackend::new(), log).await
}

/// Compares every small case with its stored reference.
async fn compare(backend: &dyn ComputeBackend, log: Log<'_>) -> Outcome {
    for case in &workload()?.cases {
        let output = whole(backend, case).await?;
        let far = case.deviation(&output, reference(&case.kernel)?);
        let bound = tolerance(case.kernel()?.precision);
        ensure!(far <= bound, "{}: {far} of {bound}", case.kernel);
        log(&format!("{}: {far:.2e}", case.kernel));
    }
    Ok(())
}

/// The throughput of the CPU backend, with `extra` times its work of the same kind squeezed in as a load.
async fn throughput(case: &Case, extra: f64) -> Result<u64, String> {
    let workload = Workload {
        cases: Vec::new(),
        networks: Vec::new(),
        timing: Vec::new(),
    };
    let busy = CpuBackend::new();
    let load = Loaded {
        inner: CpuBackend::new(),
        busy,
        times: extra as u32,
    };
    let bench = Workbench {
        workload: &workload,
        tolerance: &tolerance,
        clock: &WebClock,
        unit: &|| {},
    };
    bench.throughput(&load, case).await
}

/// A backend whose worker does other work besides each dispatch.
struct Loaded {
    inner: CpuBackend,
    busy: CpuBackend,
    times: u32,
}

impl core_contracts::component::Component for Loaded {
    fn info(&self) -> core_contracts::component::ComponentInfo {
        self.inner.info()
    }
}

impl ComputeBackend for Loaded {
    fn kernels(&self) -> Vec<String> {
        self.inner.kernels()
    }

    fn device(&self) -> core_contracts::component::DeviceReport {
        self.inner.device()
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    fn footprint(&self, call: &core_contracts::component::KernelCall<'_>) -> u64 {
        self.inner.footprint(call)
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        self.inner.reacquire()
    }

    fn dispatch<'a>(
        &'a self,
        call: core_contracts::component::KernelCall<'a>,
    ) -> LocalFuture<'a, Result<core_contracts::component::KernelOutput, BackendError>> {
        Box::pin(async move {
            for _ in 0..self.times {
                self.busy.dispatch(call).await?;
            }
            self.inner.dispatch(call).await
        })
    }
}

struct WebDevices<'a>(&'a WebCompute);

impl Devices for WebDevices<'_> {
    fn start<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Rc<dyn ComputeBackend>, BackendError>> {
        Box::pin(async move {
            if name != "wgpu" {
                return CpuOnly.start(name).await;
            }
            let settings = self.0.settings().map_err(BackendError::Opaque)?;
            let backend = self.0.portable(settings, &Meter::new()).await?;
            Ok(Rc::new(backend) as Rc<dyn ComputeBackend>)
        })
    }
}

impl Compute for WebCompute {
    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        stage: StageKind,
        script: &'a str,
        log: Rc<dyn Fn(&str)>,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            let failed = |reason: String| {
                log(&format!("wrong {reason}"));
                StageError::Diagnosed(Diagnostic {
                    stage,
                    reason,
                    subject: None,
                })
            };
            if let Some(case) = script.strip_prefix("case=") {
                return self.case(case, context, log.as_ref()).await.map_err(failed);
            }
            let rehearsal = Rehearsal {
                workload: &workload().map_err(failed)?,
                tolerance: tolerance(WeightPrecision::Int8),
                clock: &WebClock,
                devices: &WebDevices(self),
                log: Rc::clone(&log),
            };
            rehearsal.run(context, stage, script).await
        })
    }
}
