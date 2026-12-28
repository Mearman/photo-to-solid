//! The suite `weights` of T-008: the networks of the component table on the backends of this host.
//!
//! A weight that the build ships runs from its converted files, which `scripts/phase1_baseline.py --provision FOLDER` writes and `PHOTO_TO_SOLID_WEIGHTS` names. Every other one runs on its synthetic network.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/synthetic.rs"]
mod synthetic;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use artefact_store::digest::{Digest as _, Sha256};
use core_contracts::component::{ComputeBackend, InferenceRuntime, ReconstructionModel};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::limits::Limits;
use core_contracts::model_slot::SlotEvent;
use core_contracts::stage::{ReconstructedShape, StageError};
use measured_recon::components::{CarvingModel, InflationModel, MeasuredModel, ReconLimits};
use orchestrator::adapters::TripoModel;
use orchestrator::governor::{Bounds, Costs, Estimate, Precision, select};
use orchestrator::graph::Graph;
use orchestrator::slots::{Form as Fits, Role, Shipped, Slot, SlotTable};
use recon_testkit::compute_backend::cpu::CpuBackend;
use recon_testkit::compute_backend::gpu::portable::{PortableBackend, Settings, WGPU};
use recon_testkit::compute_backend::kernel::{Kernel, WeightPrecision};
use recon_testkit::compute_backend::measure::Workbench;
use recon_testkit::compute_backend::meter::Meter;
use recon_testkit::compute_backend::workload::Workload;
use recon_testkit::models::{Bench, Stored, carving_set, coloured, dense_set};
use recon_testkit::networks::TestEngine;
use recon_testkit::registering::{Still, TILE_BYTES};
use recon_testkit::scene::{self, block, mask, photograph};
use serde_json::Value;
use solid_testkit::counting::{Allocator, most};

use synthetic::{Entry, Form, complete, runtime, tolerance};

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

/// The memory of a tile, which divides the larger tensors of the synthetic networks.
const TILE: u64 = 4 << 10;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(path: &str) -> Value {
    serde_json::from_slice(&std::fs::read(root().join(path)).unwrap()).unwrap()
}

fn limits() -> Limits {
    Limits::parse(&std::fs::read_to_string(root().join("configs/limits.json")).unwrap()).unwrap()
}

/// Lets one test at a time use the devices, of which many opened at once can block a driver.
fn devices() -> MutexGuard<'static, ()> {
    static DEVICES: Mutex<()> = Mutex::new(());
    DEVICES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn cpu() -> Rc<dyn ComputeBackend> {
    Rc::new(CpuBackend::new())
}

// ---- The backends of this host

type Opened = (&'static str, Rc<dyn ComputeBackend>, Meter);

fn environment(name: &str) -> bool {
    std::env::var("PHOTO_TO_SOLID_ENVIRONMENT").as_deref() == Ok(name)
}

macro_rules! opened {
    ($found:ident, $name:expr, $open:expr) => {{
        let meter = Meter::new();
        #[allow(clippy::redundant_closure_call)]
        match $open(meter.clone()) {
            Ok(backend) => $found.push(($name, Rc::new(backend) as Rc<dyn ComputeBackend>, meter)),
            Err(error) => println!("{} is not here: {error}", $name),
        }
    }};
}

/// The native GPU backends. One that the environment of the plan assures must open, and elsewhere at least one must.
fn native(tile: u64) -> Vec<Opened> {
    let mut found: Vec<Opened> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        use recon_testkit::compute_backend::gpu::metal::{METAL, backend};
        opened!(found, METAL, |meter| backend(None, tile, meter));
    }
    #[cfg(target_os = "linux")]
    {
        use recon_testkit::compute_backend::gpu::{cuda, vulkan};
        let driver = cuda::driver_library();
        opened!(found, cuda::CUDA, |meter| cuda::backend(
            driver, tile, meter
        ));
        let (driver, choice) = (vulkan::driver_library(), vulkan::DeviceChoice::Any);
        opened!(found, vulkan::VULKAN, |meter| vulkan::backend(
            driver, choice, tile, meter
        ));
    }
    let names: Vec<_> = found.iter().map(|(name, ..)| *name).collect();
    if environment("mac-local") {
        assert_eq!(names, ["metal"]);
    } else if environment("slurm-gpu") {
        assert_eq!(names, ["cuda", "vulkan"]);
    }
    assert!(!names.is_empty(), "this host has no native GPU backend");
    found
}

fn portable(tile: u64) -> Opened {
    let meter = Meter::new();
    let opened = pollster::block_on(PortableBackend::new(Settings::new(tile), meter.clone()));
    let backend = opened.unwrap_or_else(|error| panic!("wgpu: {error}"));
    (WGPU, Rc::new(backend), meter)
}

// ---- What the build ships

/// The weights that the manifest ships, with the digests of the chunks of each converted file.
fn shipped() -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    let manifest = json("manifests/deps.json");
    let entries = manifest["entries"].as_array().unwrap().iter();
    let own = entries.filter(|entry| entry["status"] == "shipped" && entry["converted"].is_array());
    own.map(|entry| {
        let forms = entry["converted"].as_array().unwrap().iter();
        let files = forms.flat_map(|form| form["files"].as_array().unwrap());
        let files = files.map(|file| {
            let chunks = file["chunks"].as_array().unwrap().iter();
            let chunks = chunks.map(|chunk| chunk.as_str().unwrap().to_owned());
            (
                file["identifier"].as_str().unwrap().to_owned(),
                chunks.collect(),
            )
        });
        (entry["name"].as_str().unwrap().to_owned(), files.collect())
    })
    .collect()
}

/// The pinned peak of each form of a weight that ships, by its precision, on which the choice for a slot rests.
fn pinned_forms() -> BTreeMap<String, BTreeMap<String, u64>> {
    let manifest = json("manifests/deps.json");
    let entries = manifest["entries"].as_array().unwrap().iter();
    let own = entries.filter(|entry| entry["status"] == "shipped" && entry["converted"].is_array());
    own.map(|entry| {
        let forms = entry["converted"].as_array().unwrap().iter();
        let peaks = forms.map(|form| {
            let precision = form["precision"].as_str().unwrap().to_owned();
            (precision, form["peak"].as_u64().unwrap())
        });
        (entry["name"].as_str().unwrap().to_owned(), peaks.collect())
    })
    .collect()
}

/// The form of a weight that ships with the largest precision up to `most`, or else its smallest one, from the provisioned files, each checked against the manifest.
fn provisioned(name: &str, most: Precision) -> Form {
    let folder = std::env::var_os("PHOTO_TO_SOLID_WEIGHTS").unwrap_or_else(|| {
        panic!("{name} ships: run scripts/phase1_baseline.py --provision FOLDER and name the folder in PHOTO_TO_SOLID_WEIGHTS")
    });
    let chunk = limits().scalar("store_chunk_max", "bytes").unwrap() as usize;
    let pinned = &shipped()[name];
    let kinds = [
        ("int4", Precision::Int4),
        ("int8", Precision::Int8),
        ("fp16", Precision::Fp16),
    ];
    let mut own = kinds
        .into_iter()
        .filter(|(own, _)| pinned.keys().any(|file| file.ends_with(&format!("@{own}"))));
    let (mut precision, _) = own.next().unwrap();
    for (larger, _) in own.filter(|(_, kind)| *kind <= most) {
        precision = larger;
    }
    // The larger network of each weight loads before the one that reads its output.
    let parts = ["model", "encoder", "triplane", "decoder"];
    let files = parts.iter().filter_map(|part| {
        let identifier = format!("{name}/{part}@{precision}");
        let digests = pinned.get(&identifier)?;
        let path = Path::new(&folder).join(format!("{name}-{part}-{precision}.p2sw"));
        let content = std::fs::read(&path).unwrap_or_else(|error| panic!("{identifier}: {error}"));
        let own = content.chunks(chunk).map(|chunk| {
            let digest = pollster::block_on(Sha256.digest(chunk)).unwrap();
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        });
        assert_eq!(
            own.collect::<Vec<_>>(),
            *digests,
            "{identifier} has another digest"
        );
        Some((identifier, content))
    });
    Form {
        precision: precision.to_owned(),
        files: files.collect(),
    }
}

/// The slots of the table with their weights, each with its role.
fn roles() -> Vec<(&'static str, Slot, Role)> {
    vec![
        ("ormbg", Slot::AutomaticMasking, Role::Default),
        ("birefnet-lite", Slot::AutomaticMasking, Role::Selected),
        ("sam2.1-tiny-int8", Slot::ClickGuidedMasking, Role::Default),
        ("trellis-v1", Slot::SingleImage, Role::Default),
        ("triposr", Slot::SingleImage, Role::Alternative),
        ("mdt-dist", Slot::SingleImage, Role::Selected),
        ("lino-unips", Slot::Relief, Role::Default),
    ]
}

fn precision(form: &Form) -> Precision {
    match &*form.precision {
        "int4" => Precision::Int4,
        "int8" => Precision::Int8,
        _ => Precision::Fp16,
    }
}

/// What the largest network of a form plans for with tiles of this size.
fn planned(form: &Form, tile: u64) -> u64 {
    let peaks = form
        .files
        .iter()
        .map(|(_, file)| synthetic::steps(file).peak(tile));
    peaks.max().unwrap()
}

/// The table of a build that ships every entry that has a synthetic network.
fn build(table: &[Entry]) -> SlotTable {
    let own = |name: &str| table.iter().find(|entry| entry.name == name).unwrap();
    let shipped = roles().into_iter().map(|(name, slot, role)| Shipped {
        id: name.to_owned(),
        slot,
        role,
        score: 0.5,
        forms: own(name)
            .forms
            .iter()
            .map(|form| Fits {
                precision: precision(form),
                weights: form
                    .files
                    .iter()
                    .map(|(weight, _)| weight.clone())
                    .collect(),
                peak: planned(form, TILE),
            })
            .collect(),
    });
    SlotTable {
        shipped: shipped.collect(),
    }
}

fn loaded(events: Vec<SlotEvent>) -> Vec<String> {
    let loads = events.into_iter().filter_map(|event| match event {
        SlotEvent::Loaded(weight) => Some(weight),
        SlotEvent::Released(_) => None,
    });
    loads.collect()
}

// ---- The tests

/// The longest weight row of a form in bytes, which is what a tile of a single byte takes.
fn widest(entry: &Entry, form: &Form) -> u64 {
    let (engine, runtime) = runtime(&[cpu()], 1, None);
    entry.adapted(form, &runtime, "cpu");
    engine.asked.weights.get()
}

/// `A-003`: what the governor chooses at a budget is what the stage runs with.
#[test]
fn budgets_drive_stages() {
    let table = synthetic::table();
    let build = build(&table);
    let bounds = Bounds {
        tile_min: TILE,
        ..Bounds::read(&limits()).unwrap()
    };
    let costs = |entry: &Entry| {
        let own = |tier| {
            planned(
                &entry.forms[0],
                bounds.parameters(tier, QualityTier::Full).tile_bytes,
            )
        };
        let peaks = MemoryTier::ALL
            .iter()
            .map(|tier| (*tier, own(*tier)))
            .collect::<BTreeMap<_, _>>();
        let table = peaks.clone();
        let costs = Costs::new(move |memory, quality| Estimate {
            peak: table[&memory],
            work: 1 + quality as u64,
        });
        (costs.unwrap(), peaks)
    };
    let mut seen = BTreeSet::new();
    for slot in [Slot::AutomaticMasking, Slot::ClickGuidedMasking] {
        let name = build.fill(slot, None, Precision::Fp16, u64::MAX).choice.id;
        let entry = table.iter().find(|entry| entry.name == name).unwrap();
        let (costs, peaks) = costs(entry);
        let mut dispatches = Vec::new();
        for (tier, memory) in peaks {
            let budgets = orchestrator::governor::Budgets { memory, work: 100 };
            let chosen = select(&costs, budgets, (MemoryTier::Full, QualityTier::Full)).unwrap();
            assert_eq!(chosen.memory_tier, tier);
            let parameters = bounds.parameters(chosen.memory_tier, chosen.quality_tier);
            let filled = build
                .fill(slot, None, parameters.precision, u64::MAX)
                .choice;
            let own = |form: &&Form| {
                form.files
                    .iter()
                    .map(|(weight, _)| weight)
                    .eq(&filled.weights)
            };
            let form = entry.forms.iter().find(own).unwrap();
            // The published form is the smallest one that there is, so a lower precision takes it too.
            assert!(
                precision(form) <= parameters.precision
                    || form.precision == entry.forms[0].precision
            );
            let (engine, runtime) = runtime(&[cpu()], parameters.tile_bytes, None);
            let memory = entry.adapted(form, &runtime, "cpu");
            assert_eq!(loaded(memory.loads()), filled.weights);
            // A row that is longer than a tile goes alone.
            assert!(engine.asked.weights.get() <= parameters.tile_bytes.max(widest(entry, form)));
            dispatches.push(engine.asked.ran.borrow().values().sum::<u64>());
            seen.insert((
                form.precision.clone(),
                parameters.weight_tier,
                parameters.tile_bytes,
            ));
        }
        // Larger tiles take fewer dispatches.
        assert!(
            dispatches.is_sorted_by(|one, two| one >= two),
            "{dispatches:?}"
        );
        assert!(
            dispatches[0] > dispatches[dispatches.len() - 1],
            "{dispatches:?}"
        );
    }
    let precisions: BTreeSet<_> = seen.iter().map(|(precision, ..)| precision).collect();
    assert!(precisions.len() > 1, "one precision ran at every budget");
    // The grid follows the compute budget.
    let entry = table.iter().find(|entry| entry.name == "triposr").unwrap();
    let (_, runtime) = runtime(&[cpu()], 16 << 20, None);
    for (work, tier) in [(1, QualityTier::Minimum), (2, QualityTier::Reduced)] {
        let (costs, _) = costs(entry);
        let budgets = orchestrator::governor::Budgets {
            memory: u64::MAX,
            work,
        };
        let chosen = select(&costs, budgets, (MemoryTier::Full, QualityTier::Full)).unwrap();
        assert_eq!(chosen.quality_tier, tier);
        let parameters = bounds.parameters(chosen.memory_tier, chosen.quality_tier);
        let shape = entry.grid(&entry.forms[0], &runtime, tier);
        assert_eq!(shape, [u64::from(parameters.grid_resolution); 3]);
    }
    // The number of sampling steps is a parameter of a flow model alone, and the one of the table has no graph.
    complete(&table);
}

/// `A-030`: the components of the build and those that only a test build ships.
#[test]
fn component_roles() {
    let table = synthetic::table();
    let build = build(&table);
    let (_, runtime) = runtime(&[cpu()], TILE, None);
    let runs = |build: &SlotTable, slot, chosen| {
        let filled = build.fill(slot, chosen, Precision::Fp16, u64::MAX).choice;
        let entry = table.iter().find(|entry| entry.name == filled.id).unwrap();
        let own = |form: &&Form| {
            form.files
                .iter()
                .map(|(weight, _)| weight)
                .eq(&filled.weights)
        };
        let memory = entry.adapted(entry.forms.iter().find(own).unwrap(), &runtime, "cpu");
        assert_eq!(loaded(memory.loads()), filled.weights);
        filled.id
    };
    assert_eq!(runs(&build, Slot::AutomaticMasking, None), "ormbg");
    assert_eq!(
        runs(&build, Slot::AutomaticMasking, Some("birefnet-lite")),
        "birefnet-lite"
    );
    // The default comes before an alternative, whatever their scores.
    let mut rival = build.clone();
    let other = rival.shipped.iter_mut();
    let other = other.filter(|entry| entry.id == "birefnet-lite");
    other.for_each(|entry| (entry.role, entry.score) = (Role::Alternative, 0.9));
    assert_eq!(runs(&rival, Slot::AutomaticMasking, None), "ormbg");
    // What ships fills its slot with its own weight, and the slots without one are filled without a weight.
    let mut own = build.clone();
    let shipped = shipped();
    own.shipped.retain(|entry| shipped.contains_key(&entry.id));
    for slot in [
        Slot::AutomaticMasking,
        Slot::ClickGuidedMasking,
        Slot::SingleImage,
        Slot::Relief,
    ] {
        let filled = own.fill(slot, None, Precision::Fp16, u64::MAX).choice;
        match own.shipped.iter().find(|entry| entry.slot == slot) {
            None => assert_eq!(filled.id, slot.weight_free()),
            Some(entry) => {
                assert_eq!(filled.id, entry.id);
                assert!(!provisioned(&entry.id, Precision::Int4).files.is_empty());
            }
        }
        let none = own.fill(slot, None, Precision::Fp16, 1).choice;
        assert_eq!(none.id, slot.weight_free());
    }
    complete(&table);
}

/// A runtime for a published network, which the processor alone would compute for minutes, on the first native backend of the host.
fn published(tile: u64) -> (Opened, Rc<TestEngine>, Rc<dyn InferenceRuntime>) {
    let own = native(tile).remove(0);
    let (engine, runtime) = runtime(&[cpu(), Rc::clone(&own.1)], tile, None);
    (own, engine, runtime)
}

/// A photo of the block from one side in a store with the weights of `form`, for a run on a backend.
fn stored(form: &Form, turn: f64, on: &str) -> Stored {
    const SIZE: [usize; 2] = [320, 240];
    let camera = scene::around(1, 0.0, 20.0 + turn, 230.0, 450.0, SIZE).remove(0);
    let pixels = coloured(&photograph(block, &camera, SIZE));
    let shown = mask(block, &camera, SIZE);
    let mut stored = Stored::new(SIZE, &[pixels], &[shown], Some(450.0)).unwrap();
    for (weight, file) in &form.files {
        stored.memory.give_weight(weight, file);
    }
    // The grid of the lowest tier is enough to tell two shapes apart.
    stored.memory = stored.memory.at(QualityTier::Minimum).on(on);
    stored
}

/// The field that a model gives for the photo of a store.
fn field(model: &dyn ReconstructionModel, stored: &Stored) -> Vec<u8> {
    let output = pollster::block_on(model.reconstruct(&stored.memory, &stored.views, 7)).unwrap();
    let ReconstructedShape::Occupancy(field) = output.shape else {
        panic!("no field");
    };
    let field = stored.memory.load(field).unwrap();
    stored.memory.bytes(field.occupancies.address).unwrap()
}

/// `A-030`: every network answers to what it sees, and a weight that ships beats the component without one.
#[test]
fn real_inference() {
    let table = synthetic::table();
    let (_, own) = runtime(&[cpu()], TILE, None);
    for entry in table.iter().filter(|entry| entry.blocked.is_none()) {
        let [one, two] =
            [false, true].map(|other| entry.seen(&entry.forms[0], own.as_ref(), other));
        assert_ne!(one, two, "{} ignores its image", entry.name);
    }
    let report = json("reports/phase1_baseline.json");
    for name in shipped().keys() {
        let (_, slot, _) = roles().into_iter().find(|(own, ..)| own == name).unwrap();
        let slots = report["slots"].as_object().unwrap().values();
        let score = |own: &str| {
            let found = slots
                .clone()
                .find_map(|slot| slot["components"][own]["score"].as_f64());
            found.unwrap_or_else(|| panic!("the report has no score of {own}"))
        };
        assert!(
            score(name) > score(slot.weight_free()),
            "{name} loses its slot"
        );
        assert_eq!(name, "triposr", "no photograph is ready for {name}");
        let form = provisioned(name, Precision::Int4);
        let _one = devices();
        let ((backend, ..), engine, runtime) = published(16 << 20);
        let model = TripoModel::new(runtime);
        let [one, two] = [0.0, 30.0].map(|turn| field(&model, &stored(&form, turn, backend)));
        assert_ne!(one, two);
        assert!(engine.ran_only_on(backend), "{name}: {:?}", engine.asked);
    }
    // One that loses is not in the build, and then its slot has the component without a weight.
    let folder = std::env::temp_dir().join(format!("photo-to-solid-losing-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (manifest, lost) = (folder.join("deps.json"), folder.join("report.json"));
    std::fs::copy(root().join("manifests/deps.json"), &manifest).unwrap();
    let mut losing = report;
    losing["slots"]["single-image"]["components"]["triposr"]["score"] = Value::from(-1.0);
    std::fs::write(&lost, losing.to_string()).unwrap();
    let ended = std::process::Command::new("python3")
        .arg(root().join("scripts/slot_status.py"))
        .args(["--write", "--manifest"])
        .arg(&manifest)
        .arg("--report")
        .arg(&lost)
        .status();
    assert!(ended.unwrap().success());
    let written: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let mut entries = written["entries"].as_array().unwrap().iter();
    let entry = entries.find(|entry| entry["name"] == "triposr").unwrap();
    assert_eq!(
        (&entry["status"], &entry["reason"]),
        (&"recorded".into(), &"not-chosen".into())
    );
    let empty = SlotTable::default().fill(Slot::SingleImage, None, Precision::Fp16, u64::MAX);
    assert_eq!(empty.choice.id, Slot::SingleImage.weight_free());
    complete(&table);
}

/// `A-056`: every network runs whole on each native backend, and the gate compares each of its kernels there.
#[test]
fn native_dispatch() {
    let _one = devices();
    let table = synthetic::table();
    for (name, backend, _) in native(TILE) {
        let (engine, runtime) = runtime(&[cpu(), backend], TILE, None);
        for entry in &table {
            for form in &entry.forms {
                let (_, far) = entry.run(form, runtime.as_ref(), name);
                println!("{name} {} {}: {far:.1e}", entry.name, form.precision);
                assert!(
                    far <= tolerance(&form.precision),
                    "{name} {}: {far:.1e}",
                    entry.name
                );
                entry.adapted(form, &runtime, name);
            }
        }
        assert!(engine.ran_only_on(name), "{name}: {:?}", engine.asked);
    }
    let workload = std::fs::read(root().join("tests/fixtures/compute/operators.json")).unwrap();
    let workload: Workload = serde_json::from_slice(&workload).unwrap();
    let bound = |precision: WeightPrecision| tolerance(precision.tolerance_key());
    let bench = Workbench {
        workload: &workload,
        tolerance: &bound,
        clock: &Still,
        unit: &|| {},
    };
    #[allow(unused_mut)]
    let mut every = native(TILE);
    every.push(portable(TILE));
    #[cfg(target_os = "macos")]
    {
        use recon_testkit::compute_backend::neural::core_ml::{CORE_ML, backend};
        opened!(every, CORE_ML, backend);
    }
    for (name, backend, _) in every {
        let measured = pollster::block_on(bench.measure(backend.as_ref(), None, None)).unwrap();
        let registered: BTreeSet<_> = backend.kernels().into_iter().collect();
        let added = Kernel::added().map(Kernel::name);
        let added: BTreeSet<_> = added.filter(|kernel| registered.contains(kernel)).collect();
        assert!(
            !added.is_empty(),
            "{name} registers none of the added kernels"
        );
        let compared: BTreeSet<_> = measured.kernels.keys().cloned().collect();
        assert_eq!(compared, added, "{name}");
        println!("{name}: {:?}", measured.kernels);
    }
    complete(&table);
}

/// The distances of the shape that each organic route gives on these backends. The route of a relief has no kernel.
fn routes(
    backends: &[Rc<dyn ComputeBackend>],
    on: &str,
) -> BTreeMap<&'static str, (Vec<f32>, BTreeSet<String>)> {
    let limits = ReconLimits::read(&limits()).unwrap();
    let host = Bench::on(backends);
    let measured = MeasuredModel {
        limits,
        host: Rc::clone(&host) as Rc<_>,
        kept: Default::default(),
    };
    let carving = CarvingModel {
        limits,
        host: Rc::clone(&host) as Rc<_>,
        kept: Default::default(),
    };
    let own: [(&str, &dyn ReconstructionModel); 3] = [
        ("measured", &measured),
        ("carved", &carving),
        ("generated", &InflationModel),
    ];
    let shapes = own.into_iter().map(|(name, model)| {
        let mut stored = match name {
            "carved" => carving_set().unwrap(),
            _ => dense_set().unwrap(),
        };
        stored.memory = stored.memory.on(on);
        if name == "generated" {
            stored.views.images.truncate(1);
            stored.views.masks.truncate(1);
        }
        host.computed.take();
        let output = pollster::block_on(model.reconstruct(&stored.memory, &stored.views, 7));
        let output = output.unwrap_or_else(|error| panic!("{name} on {on}: {error}"));
        let ReconstructedShape::SignedDistance(field) = output.shape else {
            panic!("{name} gave no field");
        };
        let field = stored.memory.load(field).unwrap();
        let bytes = stored.memory.bytes(field.distances.address).unwrap();
        // As a share of the diagonal of the grid, in which the tolerance of a field is stated.
        let sides = field
            .distances
            .shape
            .iter()
            .map(|side| (side * side) as f64);
        let diagonal = field.grid.spacing * sides.sum::<f64>().sqrt();
        let words = bytes.as_chunks::<4>().0.iter();
        let shares = words.map(|word| (f64::from(f32::from_le_bytes(*word)) / diagonal) as f32);
        (name, (shares.collect(), host.computed.take()))
    });
    shapes.collect()
}

/// `A-037`: a job of each organic route gives the same shape on every backend.
#[test]
fn stage_parity() {
    let _one = devices();
    let bound = json("configs/parity_tolerances.json")["fields_and_meshes"]["values"]
        ["surface_deviation_p95_max"]["value"]
        .as_f64()
        .unwrap();
    let reference = routes(&[cpu()], "cpu");
    assert!(!reference["measured"].1.is_empty(), "no route has a kernel");
    let mut every = native(TILE_BYTES);
    every.push(portable(TILE_BYTES));
    for (name, backend, _) in every {
        let shapes = routes(&[cpu(), backend], name);
        for (route, (own, computed)) in shapes {
            let (expected, on_cpu) = &reference[route];
            // Carving and inflation have no kernel, and what has one computes nowhere else.
            let wanted = if on_cpu.is_empty() {
                vec![]
            } else {
                vec![name.to_owned()]
            };
            assert_eq!(Vec::from_iter(computed), wanted, "{name} {route}");
            assert_eq!(own.len(), expected.len(), "{name} {route}");
            // Near the surface, where the distance says where it lies.
            let near = own.iter().zip(expected).filter(|(_, own)| own.abs() < 0.02);
            let mut apart: Vec<f32> = near.map(|(own, other)| (own - other).abs()).collect();
            apart.sort_by(f32::total_cmp);
            let far = f64::from(apart[apart.len() * 95 / 100]);
            println!("{name} {route}: {far:.1e}");
            assert!(far <= bound, "{name} {route}: {far:.1e}");
        }
    }
    let table = synthetic::table();
    for (name, backend, _) in native(TILE) {
        let (engine, runtime) = runtime(&[cpu(), backend], TILE, None);
        for entry in table.iter().filter(|entry| entry.name == "triposr") {
            entry.adapted(&entry.forms[0], &runtime, name);
        }
        assert!(engine.ran_only_on(name));
    }
    // A relief of lights has no kernel, and the network of its slot has no graph.
    complete(&table);
}

/// `A-066`: a generator gives the same for the same seed, on every backend.
#[test]
fn pinned_seed() {
    let _one = devices();
    let table = synthetic::table();
    let entry = table.iter().find(|entry| entry.name == "triposr").unwrap();
    let mut every = native(TILE);
    every.push(portable(TILE));
    every.push(("cpu", cpu(), Meter::new()));
    for form in &entry.forms {
        for (name, backend, _) in &every {
            let backends = if *name == "cpu" {
                vec![cpu()]
            } else {
                vec![cpu(), Rc::clone(backend)]
            };
            let (_, runtime) = runtime(&backends, TILE, None);
            let [(one, far), (two, _)] = [0; 2].map(|_| entry.run(form, runtime.as_ref(), name));
            assert_eq!(one, two, "{name}: two runs differ");
            assert!(far <= tolerance(&form.precision), "{name}: {far:.1e}");
        }
    }
    // The generator that draws from a seed is the flow model of the slot's default.
    complete(&table);
}

/// Every form that can run here: the weights that ship, and the synthetic network of each entry.
fn forms(table: &[Entry]) -> Vec<(&Entry, Form)> {
    table
        .iter()
        .flat_map(|entry| entry.forms.iter().map(move |form| (entry, form.clone())))
        .collect()
}

/// The longest row that any kernel takes of a network in bytes, which is what a tile of a single byte takes.
fn longest(entry: &Entry, weight: &str, file: &[u8]) -> u64 {
    let (engine, runtime) = runtime(&[cpu()], 1, None);
    entry.alone(weight, file, runtime.as_ref(), "cpu");
    engine.asked.weights.get()
}

/// What a run holds beside its plan: the file and the steps that are read from it, and what the test keeps of the inputs and outputs.
fn around(entry: &Entry, weight: &str, file: &[u8], runtime: &dyn InferenceRuntime) -> u64 {
    let (_, loaded) = most(|| entry.loaded(weight, file, runtime));
    let graph = synthetic::steps(file);
    let ports = graph.inputs.iter().chain(&graph.outputs);
    let kept: u64 = ports
        .map(|port| port.shape.iter().product::<u64>() * 4)
        .sum();
    loaded as u64 + 2 * kept
}

/// `A-079`: what a network holds stays within the plan of its graph, at the tile of every memory tier.
#[test]
fn measured_peak() {
    let _one = devices();
    let table = synthetic::table();
    let bounds = Bounds::read(&limits()).unwrap();
    // The synthetic networks are small, so their tiles are too, or the room for four tiles would hide every number.
    let small = Bounds {
        tile_min: 4 * TILE,
        ..bounds
    };
    for tier in MemoryTier::ALL {
        let tile = small.parameters(*tier, QualityTier::Balanced).tile_bytes;
        for (entry, form) in forms(&table) {
            // Each backend is opened anew, since it keeps a log of every dispatch, which is no part of a run.
            let mut backends = native(tile);
            backends.push(("cpu", cpu(), Meter::new()));
            for (name, backend, meter) in backends {
                let own = match name {
                    "cpu" => vec![cpu()],
                    _ => vec![cpu(), backend],
                };
                let (engine, runtime) = runtime(&own, tile, None);
                for (weight, file) in &form.files {
                    let around = around(entry, weight, file, runtime.as_ref());
                    let longest = longest(entry, weight, file);
                    meter.reset();
                    let (_, heap) = most(|| entry.alone(weight, file, runtime.as_ref(), name));
                    let held = heap as u64 + meter.peak();
                    let plan = synthetic::steps(file).peak(tile.max(longest)) + around;
                    let place = tier.name();
                    assert!(held <= plan, "{name} {weight} at {place}: {held} of {plan}");
                }
                assert!(engine.ran_only_on(name), "{name}: {:?}", engine.asked);
            }
        }
    }
    let pinned = pinned_forms();
    for (name, own) in &pinned {
        for tier in MemoryTier::ALL {
            let parameters = bounds.parameters(*tier, QualityTier::Minimum);
            let form = provisioned(name, parameters.precision);
            let peak = own[&form.precision];
            // What is pinned is what the graphs of the files plan with the smallest tiles.
            let plans = form.files.iter();
            let plans = plans.map(|(_, file)| synthetic::steps(file).peak(bounds.tile_min));
            assert_eq!(plans.max(), Some(peak), "{name} {}", form.precision);
            let ((backend, _, meter), engine, runtime) = published(parameters.tile_bytes);
            // The store holds the weights on a disk outside a test, so they are no part of a run.
            let stored = stored(&form, 0.0, backend);
            meter.reset();
            let (_, heap) = most(|| field(&TripoModel::new(runtime), &stored));
            let held = heap as u64 + meter.peak();
            let beside = measured_recon::components::planned(MemoryTier::Balanced, 1, 320 * 240);
            // The smallest budget with which the slot takes this form at this tier.
            let wider = u64::MAX - bounds.left_for_weights(&parameters, u64::MAX);
            let budget = peak + wider;
            assert_eq!(bounds.left_for_weights(&parameters, budget), peak);
            let place = format!("{name} {} at {} on {backend}", form.precision, tier.name());
            println!("{place}: {held} of {}", budget + beside);
            assert!(
                held <= budget + beside,
                "{place}: {held} of {}",
                budget + beside
            );
            assert!(engine.ran_only_on(backend), "{place}: {:?}", engine.asked);
        }
    }
    complete(&table);
}

/// The most bytes that the values of a graph take at once, each from its step to its last use.
fn values(graph: &Graph) -> u64 {
    let size = |shape: &[u64]| shape.iter().product::<u64>() * 4;
    let last = graph.last_reads();
    let mut sizes: BTreeMap<usize, u64> = graph
        .inputs
        .iter()
        .map(|port| (port.value, size(&port.shape)))
        .collect();
    let mut most = 0;
    for (at, step) in graph.steps.iter().enumerate() {
        sizes.insert(step.to, size(&step.shape));
        most = most.max(sizes.values().sum());
        sizes.retain(|value, _| last[*value] != Some(at));
    }
    most
}

/// `A-121`: under the cap every network stays within it, and one that needs more than it may have is refused before it holds that.
#[test]
fn inflight_cap() {
    let table = synthetic::table();
    let bounds = Bounds::read(&limits()).unwrap();
    let tile = bounds
        .parameters(MemoryTier::Minimum, QualityTier::Minimum)
        .tile_bytes;
    let (_, own) = runtime(&[cpu()], tile, None);
    // With small tiles the values are nearly all that a run asks for.
    let (_, tiled) = runtime(&[cpu()], TILE, None);
    for (entry, form) in forms(&table) {
        for (weight, file) in &form.files {
            let within = |runtime: &Rc<dyn InferenceRuntime>, budget| {
                most(|| entry.within(weight, file, runtime.as_ref(), Some(budget)))
            };
            let (ended, held) = within(&own, bounds.inflight_cap);
            assert!(ended.is_ok(), "{weight}: {ended:?}");
            assert!(held as u64 <= bounds.inflight_cap, "{weight}: {held}");
            // One byte less than its values alone take at once.
            let steps = synthetic::steps(file);
            let low = values(&steps) - 1;
            let (ended, held) = within(&tiled, low);
            assert!(
                matches!(ended, Err(StageError::AllocationFailed { .. })),
                "{weight} ran in {low} bytes"
            );
            let around = around(entry, weight, file, tiled.as_ref());
            // The copies of one step, as the plan of the graph counts them: its output, twice a tile of what it reads, and eight tiles.
            let output = steps.steps.iter().map(|step| step.shape.iter().product());
            let output = output.max().unwrap_or(0) * 4;
            let copies = output + 10 * TILE.max(longest(entry, weight, file));
            let bound = low + around + copies;
            assert!(held as u64 <= bound, "{weight}: {held} of {bound}");
        }
    }
    complete(&table);
}

/// `A-081`: each network of a component is released before the next one loads.
#[test]
fn release_between_models() {
    let table = synthetic::table();
    let (_, own) = runtime(&[cpu()], TILE, None);
    for (entry, form) in forms(&table) {
        let events = entry.adapted(&form, &own, "cpu").loads();
        assert_eq!(events.len(), form.files.len() * 2);
        for (pair, (weight, _)) in events.chunks(2).zip(&form.files) {
            let expected = [
                SlotEvent::Loaded(weight.clone()),
                SlotEvent::Released(weight.clone()),
            ];
            assert_eq!(pair, expected, "{}", entry.name);
        }
    }
    let _: &dyn InferenceRuntime = own.as_ref();
    complete(&table);
}
