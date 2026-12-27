//! OCCT through the shared trait. `scripts/native_occt.sh` builds the library and names its folder in `PHOTO_TO_SOLID_OCCT`, and that of a build with a marker in `PHOTO_TO_SOLID_OCCT_MARKED`.

#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use artefact_store::digest::Sha256;
use cad_ir::exact::{Absent, BRIDGE, ExactKernel};
use cad_ir::settings::CadLimits;
use cad_testkit::bench::Plan;
use cad_testkit::checks::{self, memory};
use cad_testkit::exact::{Exported, Observed, Order, export, export_in, faces};
use cad_testkit::held::Held;
use cad_testkit::kernel::BLOCK;
use cad_testkit::parts::{block, circle, extrusion, feature, known, level, part, rectangle, rim};
use core_contracts::names::{ExportFormat, JobState, ProvenanceTag, StageKind, Verdict};
use core_contracts::schema::{
    BooleanOperation, BuildSettings, FeatureOperation, ParametricRepresentation, Sketch,
};
use core_contracts::stage::StageError;
use manifold_adapter::Manifold;
use occt_adapter::Occt;
use orchestrator::supervisor::{Offer, Orchestrator, OwnedJob};
use pollster::block_on;
use runtime_testkit::fixture::{Order as JobOrder, anchor, own};
use runtime_testkit::memory_host::{MockHost, World};
use solid_engine::settings::SolidLimits;

const SHIPPED: &str = "PHOTO_TO_SOLID_OCCT";
const MARKED: &str = "PHOTO_TO_SOLID_OCCT_MARKED";

fn library(variable: &str) -> Rc<Occt> {
    let folder = std::env::var_os(variable);
    let folder = folder.unwrap_or_else(|| panic!("{variable} names no folder"));
    Rc::new(Occt::new(folder, "test"))
}

fn occt() -> Rc<dyn ExactKernel> {
    library(SHIPPED)
}

fn text(path: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(root.join(path)).unwrap()
}

fn limits() -> (CadLimits, SolidLimits) {
    checks::limits(&text("configs/limits.json")).unwrap()
}

fn exported(
    kernel: Rc<dyn ExactKernel>,
    part: &ParametricRepresentation,
    order: &Order,
) -> Result<Exported, StageError> {
    block_on(export(kernel, limits(), &memory(), part, order)).unwrap()
}

fn cut(name: &str, sketch: Sketch, depth: f64) -> core_contracts::schema::Feature {
    feature(name, extrusion(sketch, depth, BooleanOperation::Difference))
}

fn bore() -> core_contracts::schema::Feature {
    cut(
        "bore",
        level(-1.0, circle([20.0, 15.0], 6.0), Vec::new()),
        12.0,
    )
}

/// A block with a bore and a rounded rim. Its declared faces are numbered feature by feature.
fn filleted() -> ParametricRepresentation {
    let edges = rim(BLOCK);
    part([
        block("base", BLOCK),
        bore(),
        feature("rim", FeatureOperation::Fillet { edges, radius: 2.0 }),
    ])
}

/// The front of the block, which a photo showed, is `measured`.
const FRONT: u64 = 1;

#[test]
fn conformance() {
    let fixture = text("tests/fixtures/brep/conformance.json");
    block_on(cad_testkit::exact::conformance(occt(), limits(), &fixture)).unwrap();
}

#[test]
fn step_sidecar() {
    let order = Order {
        measured: vec![FRONT],
        ..Order::default()
    };
    let memory = memory();
    let made = block_on(export(occt(), limits(), &memory, &filleted(), &order));
    let made = made.unwrap().unwrap();
    let read = block_on(faces(occt().as_ref(), &made.file)).unwrap();
    assert_eq!(made.sidecar.facets, read.len() as u64);
    let tag = |face: u64| {
        let mut runs = made.sidecar.regions.iter();
        let own = runs.find(|run| (run.first_face..run.first_face + run.faces).contains(&face));
        own.unwrap().tag
    };
    let mut measured = 0;
    for (index, face) in read.iter().enumerate() {
        // Only what is left of the front is measured: the side faces, the back, the bore, and the blend are not.
        let top = face
            .bounds
            .iter()
            .all(|corner| (corner[2] - BLOCK[2]).abs() < 1e-6);
        let front = face.surface.kind() == "plane" && top;
        measured += usize::from(front);
        let right = if front {
            ProvenanceTag::Measured
        } else {
            ProvenanceTag::Inferred
        };
        assert_eq!(tag(index as u64), right, "{face:?}");
    }
    assert_eq!(measured, 1);
    cad_testkit::exact::ambiguous_faces().unwrap();
    // The sidecar is bound to this file and no other.
    assert_eq!(memory.put(&made.file).unwrap(), made.sidecar.file);
    let mut other = made.file.clone();
    other[100] ^= 1;
    assert_ne!(memory.put(&other).unwrap(), made.sidecar.file);
}

#[test]
fn exact_report() {
    let run = |settings| {
        let order = Order {
            settings,
            scale: 2.0,
            ..Order::default()
        };
        exported(occt(), &part([block("base", BLOCK), bore()]), &order).unwrap()
    };
    let near = |found: f64, right: f64| {
        assert!(
            (found - right).abs() <= 0.01 * right,
            "{found} where {right} is right"
        );
    };
    let flat = run(None);
    near(flat.report.wall_thickness.value.unwrap(), 18.0);
    assert_eq!(flat.report.bodies.value, Some(1.0));
    assert_eq!(flat.report.overhang.verdict, Verdict::Pass);
    let quarter = std::f64::consts::FRAC_1_SQRT_2;
    let mut thresholds = limits().1.printer;
    thresholds.topple_min = 20.0;
    // On its short side the bore overhangs, and the part stands on a narrow base.
    let standing = run(Some(BuildSettings {
        rotation: [quarter, 0.0, quarter, 0.0],
        thresholds,
    }));
    assert_eq!(standing.report.overhang.verdict, Verdict::Fail);
    assert_eq!(standing.report.stability.verdict, Verdict::Fail);
    // The file itself is turned and scaled too.
    let sides = [(&flat, [80.0, 60.0, 20.0]), (&standing, [20.0, 60.0, 80.0])];
    for (made, sides) in sides {
        let read = block_on(faces(occt().as_ref(), &made.file)).unwrap();
        for (axis, side) in sides.into_iter().enumerate() {
            let low = read.iter().map(|face| face.bounds[0][axis]);
            let high = read.iter().map(|face| face.bounds[1][axis]);
            let long = high.fold(f64::MIN, f64::max) - low.fold(f64::MAX, f64::min);
            near(long, side);
        }
    }
    assert_eq!(run(None).report, flat.report);
}

#[test]
fn repeat_compile() {
    for known in known() {
        let once = || {
            let observed = Observed::new(occt());
            let made = exported(Rc::clone(&observed) as _, &known.part, &Order::default());
            // The address of the tessellation stands for its every coordinate and face.
            let solid = made.unwrap().verdict.solid;
            (observed.last.borrow().clone().unwrap(), solid)
        };
        assert_eq!(once(), once(), "{}", known.name);
    }
}

#[test]
fn swap_library() {
    let identity = |variable: &str| {
        let kernel = library(variable);
        let (identity, _) = block_on(kernel.open()).ok().unwrap();
        identity
    };
    let (shipped, marked) = (identity(SHIPPED), identity(MARKED));
    assert_eq!(shipped.version, "8.0.2");
    assert_eq!(marked.version, "8.0.2 marked by the user");
    assert_eq!(shipped.bridge, BRIDGE);
    assert_ne!(shipped.digest, marked.digest);
    exported(library(MARKED), &filleted(), &Order::default()).unwrap();
}

#[test]
fn marker_before_feature() {
    let observed = Observed::new(occt());
    let memory = memory();
    let held = Held::new(&memory, "bore");
    let (part, order) = (filleted(), Order::default());
    let kernel = Rc::clone(&observed) as _;
    let mut stage = Box::pin(export_in(kernel, limits(), &memory, &held, &part, &order));
    let mut context = Context::from_waker(Waker::noop());
    for _ in 0..3 {
        assert!(stage.as_mut().poll(&mut context).is_pending());
        let calls = observed.calls.borrow();
        assert_eq!(
            *calls,
            ["open", "apply"],
            "the kernel heard of the bore early"
        );
    }
    held.release();
    let Poll::Ready(ended) = stage.as_mut().poll(&mut context) else {
        panic!("it still waits");
    };
    ended.unwrap().unwrap();
    assert_eq!(
        observed.calls.borrow()[..4],
        ["open", "apply", "apply", "apply"]
    );
}

/// A job that wants a STEP file of the plan's part.
fn job(plan: &Rc<Plan>) -> (Rc<MockHost>, Orchestrator, Box<OwnedJob>) {
    let world = World::new();
    world.workshop.replace(plan.workshop());
    let weight = block_on(anchor(&Sha256, "mock/weight-1")).unwrap();
    let (host, orchestrator) = block_on(world.start(vec![weight])).unwrap();
    let owned = block_on(own(&orchestrator)).unwrap();
    let mut order = JobOrder::new();
    order.format = ExportFormat::Step;
    order.route = None;
    block_on(order.submit(&orchestrator, &owned)).unwrap();
    (host, orchestrator, owned)
}

#[test]
fn runtime_failure_prompt() {
    let edges = || vec![[20.0, 0.0, 10.0]];
    let failing = [
        // Neither a ball nor a flat of this size fits between the faces.
        (
            FeatureOperation::Fillet {
                edges: edges(),
                radius: 40.0,
            },
            "fillet",
        ),
        (
            FeatureOperation::Chamfer {
                edges: edges(),
                distance: 40.0,
            },
            "chamfer",
        ),
        (
            extrusion(
                level(50.0, circle([20.0, 15.0], 6.0), Vec::new()),
                5.0,
                BooleanOperation::Difference,
            ),
            "extrusion",
        ),
    ];
    for (operation, name) in failing {
        let part = part([block("base", BLOCK), feature("second", operation), bore()]);
        let plan = Plan::new(limits(), Rc::new(Manifold), part);
        plan.exact.replace(occt());
        let (host, orchestrator, owned) = job(&plan);
        let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
        assert_eq!(state, JobState::AwaitingChoice, "{name}");
        let told = owned.manifest().diagnostic.unwrap();
        assert_eq!(told.subject.as_deref(), Some("second"), "{told:?}");
        // The notice names the failed operation and what a mesh would lose.
        assert!(told.reason.contains(name), "{}", told.reason);
        assert!(told.reason.contains("bore"), "{}", told.reason);
        assert!(!owned.manifest().stages.contains_key(&StageKind::Export));
        let offers = block_on(orchestrator.offers(&owned)).unwrap();
        let faceted = offers.iter().any(
            |offer| matches!(offer, Offer::Faceted { lost } if lost.contains(&"bore".to_owned())),
        );
        assert!(faceted, "{offers:?}");
        // The user confirms. The mesh of this part fails too, and says so.
        let mesh = orchestrator.export(&owned, ExportFormat::ThreeMf);
        assert_eq!(host.drive(mesh).unwrap().unwrap(), JobState::Failed);
        let told = owned.manifest().diagnostic.unwrap();
        assert_eq!(told.subject.as_deref(), Some("second"));
    }
}

#[test]
fn worker_unavailable() {
    let missing = || Rc::new(Occt::new("/no/such/folder", "test"));
    let disabled = Rc::new(Absent("exact export is turned off".to_owned()));
    let kernels: [(Rc<dyn ExactKernel>, &str); 2] =
        [(disabled, "turned off"), (missing(), "does not load")];
    for (kernel, reason) in kernels {
        let plan = Plan::new(limits(), Rc::new(Manifold), filleted());
        plan.exact.replace(kernel);
        let (host, orchestrator, owned) = job(&plan);
        let state = host.drive(orchestrator.run(&owned)).unwrap().unwrap();
        let manifest = owned.manifest();
        assert_eq!(state, JobState::Completed, "{:?}", manifest.diagnostic);
        let omitted = manifest.omitted.unwrap();
        assert!(omitted.reason.contains(reason), "{}", omitted.reason);
        assert_eq!(manifest.request.unwrap().format, ExportFormat::ThreeMf);
    }
    let refused = exported(missing(), &filleted(), &Order::default());
    assert!(matches!(refused, Err(StageError::NoExactFile(_))));
}

/// Exports a part that has to fail, and gives the reason. No file may be written on the way.
fn blocked(limits: (CadLimits, SolidLimits), part: &ParametricRepresentation) -> String {
    let observed = Observed::new(occt());
    let kernel = Rc::clone(&observed) as _;
    let ended = block_on(export(kernel, limits, &memory(), part, &Order::default())).unwrap();
    assert!(
        !observed.calls.borrow().contains(&"write"),
        "a file was written"
    );
    match ended {
        Err(StageError::Diagnosed(diagnostic)) => diagnostic.reason,
        other => panic!("{other:?}"),
    }
}

#[test]
fn exact_gate() {
    // Two blocks that touch in one edge are no solid that a slicer could take, though each is sound.
    let beside = level(0.0, rectangle([40.0, 30.0], [40.0, 30.0]), Vec::new());
    let pinched = part([
        block("base", BLOCK),
        feature("beside", extrusion(beside, 10.0, BooleanOperation::Union)),
    ]);
    assert!(blocked(limits(), &pinched).contains("gate"));
    // A tolerance above the limit blocks a solid whose tessellation is sound.
    let mut strict = limits();
    strict.0.edge_min = 1e-12;
    assert!(blocked(strict, &filleted()).contains("tolerance"));
}
