//! The operators of published networks, on the synthetic weights of the component table and on layers larger than a tile.

use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, BackendRank, Component, ComponentInfo, ComputeBackend, DeviceReport, KernelCall,
    KernelOutput,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::model_slot::SlotEvent;
use orchestrator::compute::{Layer, OUTPUT_TAIL, TileBounds};
use orchestrator::governor::{Bounds, Precision};
use orchestrator::inference::GraphRuntime;
use orchestrator::slots::{Form as Fits, Role, Shipped, Slot, SlotTable};
use recon_testkit::compute_backend::cpu::CpuBackend;
use recon_testkit::compute_backend::cpu::steal::StealOrder;
use recon_testkit::compute_backend::cpu::vector::VectorPath;
use recon_testkit::compute_backend::gpu::portable::{PortableBackend, Settings, WGPU};
use recon_testkit::compute_backend::kernel::{Kernel, WeightPrecision};
use recon_testkit::compute_backend::meter::Meter;
use recon_testkit::compute_backend::model::StoredModels;
use recon_testkit::compute_backend::workload::{Case, Workload, deviation};
use recon_testkit::networks::TestEngine;

use crate::bench::{limit, limits, text};
use crate::synthetic::{self, Entry, complete, runtime, tolerance};

/// The memory of a tile in most of these tests. It divides the larger tensors of the synthetic weights.
const TILE: u64 = 4 << 10;

fn cpu() -> Rc<dyn ComputeBackend> {
    Rc::new(CpuBackend::new())
}

/// The portable GPU backend, which every environment of this suite has.
fn portable(reduced: Option<(u64, u64)>, tile_min: u64, meter: &Meter) -> Rc<dyn ComputeBackend> {
    let settings = Settings {
        reduced,
        ..Settings::new(tile_min)
    };
    let opened = PortableBackend::new(settings, meter.clone());
    Rc::new(pollster::block_on(opened).unwrap_or_else(|error| panic!("wgpu: {error}")))
}

/// Calls `check` with each form of each entry that has a synthetic network.
fn each(table: &[Entry], mut check: impl FnMut(&Entry, &synthetic::Form)) {
    for entry in table {
        for form in &entry.forms {
            check(entry, form);
        }
    }
}

/// `A-030`: every entry of the table runs through its adapter on both backends and gives what the published graph's own runtime gives.
pub fn adapter_graphs() {
    let table = synthetic::table();
    for backend in ["cpu", WGPU] {
        let mut backends = vec![cpu()];
        if backend == WGPU {
            backends.push(portable(None, TILE, &Meter::new()));
        }
        let (engine, runtime) = runtime(&backends, TILE, None);
        each(&table, |entry, form| {
            let (_, far) = entry.run(form, runtime.as_ref(), backend);
            let bound = tolerance(&form.precision);
            println!("{backend} {} {}: {far:.1e}", entry.name, form.precision);
            assert!(
                far <= bound,
                "{backend} {} {}: {far:.1e}",
                entry.name,
                form.precision
            );
            entry.adapted(form, &runtime, backend);
        });
        assert!(engine.ran_only_on(backend), "{backend}: {:?}", engine.asked);
    }
    complete(&table);
}

/// `A-071`: the bytes of a run depend neither on the number of workers nor on who takes whose work.
pub fn cpu_operators_deterministic() {
    let orders = [
        (1, StealOrder::Even),
        (2, StealOrder::Even),
        (3, StealOrder::Forced(1)),
        (4, StealOrder::Forced(2)),
        (7, StealOrder::Even),
    ];
    let runtimes = orders.map(|(workers, order)| {
        let backend = CpuBackend::new().with_workers(workers, order);
        runtime(&[Rc::new(backend)], TILE, None).1
    });
    each(&synthetic::table(), |entry, form| {
        let runs = runtimes
            .each_ref()
            .map(|own| entry.run(form, own.as_ref(), "cpu").0);
        for (run, order) in runs.iter().zip(orders) {
            assert!(
                !run.is_empty() && *run == runs[0],
                "{} {order:?}",
                entry.name
            );
        }
    });
}

/// `A-072`: each vector path of this processor, and none, stay within the tolerance of what the published runtime gave on another one.
pub fn cpu_operators_cross_isa() {
    let paths = VectorPath::ALL.iter().filter(|path| path.is_available());
    let mut taken = 0;
    for path in paths {
        let backend = CpuBackend::new().on(*path).unwrap();
        let (_, runtime) = runtime(&[Rc::new(backend)], TILE, None);
        each(&synthetic::table(), |entry, form| {
            let (_, far) = entry.run(form, runtime.as_ref(), "cpu");
            let bound = tolerance(&form.precision);
            assert!(
                far <= bound,
                "{path:?} {} {}: {far:.1e}",
                entry.name,
                form.precision
            );
        });
        taken += 1;
    }
    assert!(taken >= 2, "this processor has no vector path");
}

/// The added kernels with a case of each that has more rows than a tile holds.
fn large() -> Vec<(Kernel, Case, Layer)> {
    let workload: Workload =
        serde_json::from_str(&text("tests/fixtures/compute/operators.json")).unwrap();
    let cases = Kernel::added().map(|kernel| {
        let own = workload
            .cases
            .iter()
            .find(|case| case.kernel == kernel.name());
        let mut case = own.unwrap().clone();
        // Pairs of matrices keep their number, by which the rows are divided.
        case.rows *= 32;
        let layer = case.layer().unwrap();
        (kernel, case, layer)
    });
    cases.collect()
}

/// `A-057`: every added kernel takes its rows tile by tile, and what a backend holds beside a tile's inputs and output stays within a few tiles, far below the widened matrix.
pub fn tiled_operators() {
    for id in ["cpu", WGPU] {
        let meter = Meter::new();
        let backend = match id {
            "cpu" => cpu(),
            _ => portable(None, TILE, &meter),
        };
        for (kernel, case, layer) in large() {
            let bounds = TileBounds {
                tile_bytes: TILE,
                largest_buffer: backend.largest_buffer(),
                chunk_max: None,
            };
            let tiles = layer.tiles(bounds).unwrap();
            assert!(tiles.len() > 1, "{id} {}: it fits one tile", kernel.name());
            let whole = case.with_call(1, |call| pollster::block_on(cpu().dispatch(call)));
            let whole = whole.unwrap().unwrap().bytes;
            let weights = case.weights().unwrap();
            let activations = case.activations();
            let mut output = Vec::new();
            for (number, tile) in (1..).zip(&tiles) {
                let rows = tile.end - tile.start;
                let place =
                    |row: u32| (u64::from(row * layer.weight_rows) * layer.row_bytes) as usize;
                let own = &weights[place(tile.start)..place(tile.end)];
                assert!(own.len() as u64 <= TILE, "{id} {}", kernel.name());
                let [a, b, c] = layer.shape;
                let parameters = [rows, layer.columns, layer.positions, a, b, c];
                let call = core_contracts::component::KernelCall {
                    kernel: &layer.kernel,
                    inputs: &[&activations, own, &layer.extra],
                    parameters: &parameters,
                    output_bytes: layer.output_bytes(rows),
                    submission: number,
                };
                let shared = (activations.len() + own.len() + layer.extra.len()) as u64;
                let result = 2 * (call.output_bytes + OUTPUT_TAIL);
                let scratch = backend.footprint(&call).saturating_sub(shared + result);
                // The unpacked rows of a tile in FP32 and the gathered inputs of a range of positions.
                let unpacked = u64::from(rows * layer.weight_rows * layer.weight_columns) * 4;
                let bound = unpacked.next_multiple_of(4) + 2 * TILE;
                assert!(scratch <= bound, "{id} {}: {scratch} bytes", kernel.name());
                meter.reset();
                let ended = pollster::block_on(backend.dispatch(call)).unwrap();
                assert!(
                    meter.peak() <= shared + result + bound,
                    "{id} {}",
                    kernel.name()
                );
                output.extend(ended.bytes);
            }
            let widened = weights_widened(kernel, &layer);
            if kernel.precision != WeightPrecision::Fp32 {
                assert!(widened > 4 * TILE, "{}: the model is small", kernel.name());
            }
            let far = deviation(&output, &whole);
            let bound = tolerance(kernel.precision.tolerance_key());
            assert!(far <= bound, "{id} {}: {far:.1e}", kernel.name());
        }
    }
    // The networks of the table run whole on tiles that hold a part of their matrices.
    let (engine, runtime) = runtime(&[cpu()], TILE, None);
    let mut held = 0;
    each(&synthetic::table(), |entry, form| {
        let memory = entry.adapted(form, &runtime, "cpu");
        held += memory.loads().len();
    });
    let ran = engine.asked.ran.borrow();
    let ran = |kernel: Kernel| ran.keys().any(|(_, name)| *name == kernel.name());
    let idle: Vec<_> = Kernel::added()
        .filter(|kernel| !ran(*kernel))
        .map(Kernel::name)
        .collect();
    println!("no synthetic weight has {idle:?}");
    assert!(held > 0);
}

/// The bytes of a layer's matrix in FP32.
fn weights_widened(kernel: Kernel, layer: &Layer) -> u64 {
    assert_eq!(kernel.name(), layer.kernel);
    u64::from(layer.rows) * u64::from(layer.weight_rows) * u64::from(layer.weight_columns) * 4
}

/// `A-173`: within the limits that the specification of WebGPU assures, and within one tile, every allocation stays inside what was granted.
pub fn operators_within_limits() {
    let tile_min = limit("tile_min", "bytes") as u64;
    for reduced in [(256 << 20, 128 << 20), (tile_min, tile_min)] {
        let meter = Meter::new();
        let granted = reduced.0.min(reduced.1);
        let backend = portable(Some(reduced), tile_min, &meter);
        assert_eq!(backend.largest_buffer(), Some(granted));
        let backends = [cpu(), Rc::clone(&backend)];
        let (engine, runtime) = runtime(&backends, tile_min, None);
        each(&synthetic::table(), |entry, form| {
            let (_, far) = entry.run(form, runtime.as_ref(), WGPU);
            assert!(
                far <= tolerance(&form.precision),
                "{} {far:.1e}",
                entry.name
            );
        });
        assert!(engine.ran_only_on(WGPU));
        // Its gathered inputs take more than a tile, so its places are divided too.
        let wide = Case {
            kernel: "conv2d-fp16".to_owned(),
            seed: 1,
            rows: 1,
            columns: 48,
            positions: 256 * 256,
            shape: [3, 1, 1],
        };
        let run = |backend: &Rc<dyn ComputeBackend>| {
            let ended = wide.with_call(1, |call| pollster::block_on(backend.dispatch(call)));
            ended.unwrap().unwrap().bytes
        };
        let far = deviation(&run(&backend), &run(&cpu()));
        assert!(far <= tolerance("fp16"), "{far:.1e}");
        assert!(meter.largest() > 0 && meter.largest() <= granted);
    }
}

/// `A-081`: a component holds one of its models at a time, and one stage after another.
pub fn release_between_models() {
    let table = synthetic::table();
    let (_, runtime) = runtime(&[cpu()], TILE, None);
    each(&table, |entry, form| {
        let memory = entry.adapted(form, &runtime, "cpu");
        let expected = form.files.iter().flat_map(|(weight, _)| {
            [
                SlotEvent::Loaded(weight.clone()),
                SlotEvent::Released(weight.clone()),
            ]
        });
        assert_eq!(
            memory.loads(),
            expected.collect::<Vec<_>>(),
            "{}",
            entry.name
        );
    });
    // An automatic masking model and the click model behind it, in the surroundings of one stage.
    for weight in ["ormbg", "birefnet-lite"] {
        let own = |name: &str| table.iter().find(|entry| entry.name == name).unwrap();
        let both = [own(weight), own("sam2.1-tiny-int8")];
        assert!(both.iter().all(|entry| entry.forms[0].files.len() <= 2));
    }
    complete(&table);
}

/// `A-030`: what a build that ships every entry of the table runs, with the memory that the graph of each synthetic network plans for.
pub fn role_selection() {
    let table = synthetic::table();
    let roles = [
        ("ormbg", Slot::AutomaticMasking, Role::Default),
        ("birefnet-lite", Slot::AutomaticMasking, Role::Selected),
        ("sam2.1-tiny-int8", Slot::ClickGuidedMasking, Role::Default),
        ("trellis-v1", Slot::SingleImage, Role::Default),
        ("triposr", Slot::SingleImage, Role::Alternative),
        ("mdt-dist", Slot::SingleImage, Role::Selected),
    ];
    let shipped = roles.iter().map(|(name, slot, role)| {
        let entry = table.iter().find(|entry| entry.name == *name).unwrap();
        let forms = entry.forms.iter().map(|form| {
            let peaks = form
                .files
                .iter()
                .map(|(_, file)| synthetic::steps(file).peak(TILE));
            Fits {
                precision: match &*form.precision {
                    "int4" => Precision::Int4,
                    "int8" => Precision::Int8,
                    _ => Precision::Fp16,
                },
                weights: form
                    .files
                    .iter()
                    .map(|(weight, _)| weight.clone())
                    .collect(),
                peak: peaks.max().unwrap(),
            }
        });
        let forms: Vec<_> = forms.collect();
        Shipped {
            id: (*name).to_owned(),
            slot: *slot,
            role: *role,
            score: 0.5,
            barred: Default::default(),
            forms,
        }
    });
    let build = SlotTable {
        shipped: shipped.collect(),
    };
    // A budget with which a slot takes a form also holds the larger tiles of every memory tier.
    let bounds = Bounds {
        tile_min: TILE,
        ..Bounds::read(&limits(&[])).unwrap()
    };
    for tier in MemoryTier::ALL {
        let parameters = bounds.parameters(*tier, QualityTier::Balanced);
        let tile = parameters.tile_bytes;
        each(&table, |entry, form| {
            for (weight, file) in &form.files {
                let steps = synthetic::steps(file);
                let budget = steps.peak(tile);
                let left = bounds.left_for_weights(&parameters, budget);
                let place = format!("{} {weight} at {}", entry.name, tier.name());
                assert!(left <= steps.peak(TILE), "{place}: {left}");
            }
        });
    }
    let fill = |build: &SlotTable, slot, chosen, budget| {
        build.fill(slot, chosen, Precision::Fp16, budget).choice.id
    };
    let (_, runtime) = runtime(&[cpu()], TILE, None);
    // What fills the slot also is what loads.
    let runs = |build: &SlotTable, slot, chosen: Option<&str>| {
        let filled = build.fill(slot, chosen, Precision::Fp16, u64::MAX).choice;
        let entry = table.iter().find(|entry| entry.name == filled.id).unwrap();
        let own = |form: &&synthetic::Form| {
            form.files
                .iter()
                .map(|(weight, _)| weight)
                .eq(&filled.weights)
        };
        let memory = entry.adapted(entry.forms.iter().find(own).unwrap(), &runtime, "cpu");
        let loaded = memory.loads().into_iter().filter_map(|event| match event {
            SlotEvent::Loaded(weight) => Some(weight),
            SlotEvent::Released(_) => None,
        });
        assert_eq!(loaded.collect::<Vec<_>>(), filled.weights);
        filled.id
    };
    let masking = Slot::AutomaticMasking;
    assert_eq!(runs(&build, masking, None), "ormbg");
    assert_eq!(
        runs(&build, masking, Some("birefnet-lite")),
        "birefnet-lite"
    );
    assert_eq!(
        runs(&build, Slot::ClickGuidedMasking, None),
        "sam2.1-tiny-int8"
    );
    // The default comes before an alternative, whatever their scores.
    let mut rival = build.clone();
    let other = rival.shipped.iter_mut();
    let other = other.filter(|own| own.id == "birefnet-lite");
    other.for_each(|own| (own.role, own.score) = (Role::Alternative, 0.9));
    assert_eq!(runs(&rival, masking, None), "ormbg");
    // With a slot's default withheld, the best one that is left and fits takes its place.
    let mut withheld = build.clone();
    withheld.shipped.retain(|own| own.role != Role::Default);
    for own in &mut withheld.shipped {
        own.role = Role::Alternative;
    }
    withheld.shipped.retain(|own| !own.forms.is_empty());
    assert_eq!(runs(&withheld, masking, None), "birefnet-lite");
    assert_eq!(runs(&withheld, Slot::SingleImage, None), "triposr");
    // Nothing fits, so the component without a weight runs, and the user is told why.
    let none = withheld.fill(Slot::SingleImage, None, Precision::Fp16, 1);
    assert_eq!(none.choice.id, Slot::SingleImage.weight_free());
    assert!(none.notice.unwrap().contains("triposr"));
    assert_eq!(fill(&build, masking, None, 1), masking.weight_free());
    // The two that a memory budget chooses between, and the one that only the user selects, need a network of each.
    complete(&table);
}

/// A device whose numbers are all too large by a quarter, so that no output of it stays within a tolerance.
struct Drifting(CpuBackend);

impl Component for Drifting {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: WGPU.to_owned(),
            ..self.0.info()
        }
    }
}

impl ComputeBackend for Drifting {
    fn kernels(&self) -> Vec<String> {
        self.0.kernels()
    }

    fn device(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::PortableGpu,
            ..self.0.device()
        }
    }

    fn largest_buffer(&self) -> Option<u64> {
        self.0.largest_buffer()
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
        Box::pin(async move {
            let mut output = self.0.dispatch(call).await?;
            for word in output.bytes.as_chunks_mut::<4>().0 {
                *word = (f32::from_le_bytes(*word) * 1.25).to_le_bytes();
            }
            Ok(output)
        })
    }
}

/// `A-066`: what a build's slot table bars from a weight does not run it, and the CPU does.
pub fn parity_bar() {
    let table = synthetic::table();
    let entry = table.iter().find(|entry| entry.name == "triposr").unwrap();
    let other = table.iter().find(|entry| entry.name == "ormbg").unwrap();
    for form in &entry.forms {
        let weights: Vec<_> = form.files.iter().map(|(weight, _)| weight).collect();
        // The slot table as `scripts/build_dist.sh` writes it into every bundle.
        let build = |barred: &[&str]| -> SlotTable {
            serde_json::from_value(serde_json::json!({
                "shipped": [{
                    "id": entry.name,
                    "slot": "single-image",
                    "role": "alternative",
                    "score": 0.5,
                    "barred": barred,
                    "forms": [{ "precision": form.precision, "weights": weights, "peak": 1 }],
                }]
            }))
            .unwrap()
        };
        let opened = |barred: &[&str]| {
            let drifting = Rc::new(Drifting(CpuBackend::new()));
            let engine = TestEngine::new(&[cpu(), drifting], TILE, None);
            let runtime = GraphRuntime::new(Rc::clone(&engine) as Rc<_>, Rc::new(StoredModels));
            (engine, runtime.barring(build(barred).bars()))
        };
        let bound = tolerance(&form.precision);
        // Without the bar the device computes the model, and fails parity. A bar of another backend changes nothing.
        let none: &[&str] = &[];
        for barred in [none, &["metal"]] {
            let (engine, runtime) = opened(barred);
            let (_, far) = entry.run(form, &runtime, WGPU);
            assert!(far > bound, "{barred:?}: {far:.1e}");
            assert!(engine.ran_only_on(WGPU), "{barred:?}: {:?}", engine.asked);
        }
        let (engine, runtime) = opened(&["metal", WGPU]);
        let (bytes, far) = entry.run(form, &runtime, WGPU);
        assert!(far <= bound, "{far:.1e}");
        assert!(engine.ran_only_on("cpu"), "{:?}", engine.asked);
        let (_, reference) = synthetic::runtime(&[cpu()], TILE, None);
        assert_eq!(bytes, entry.run(form, reference.as_ref(), "cpu").0);
        // The bar is the weight's own: another one still runs on the device.
        let (weight, file) = &other.forms[0].files[0];
        other.alone(weight, file, &runtime, WGPU);
        assert!(!engine.ran_only_on("cpu"), "{:?}", engine.asked);
    }
    complete(&table);
}
