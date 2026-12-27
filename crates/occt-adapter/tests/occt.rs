//! OCCT through the shared trait. `scripts/native_occt.sh` builds the library and names its folder in `PHOTO_TO_SOLID_OCCT`, and that of a build with a marker in `PHOTO_TO_SOLID_OCCT_MARKED`.

#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::rc::Rc;

use artefact_store::digest::Sha256;
use cad_ir::exact::{Absent, ExactKernel};
use cad_ir::settings::CadLimits;
use cad_testkit::bench::Plan;
use cad_testkit::checks::{self, memory};
use cad_testkit::exact::{self, Exported, Observed, Order, export, filleted};
use cad_testkit::kernel::BLOCK;
use cad_testkit::parts::{block, circle, extrusion, feature, known, level, part};
use core_contracts::names::{ExportFormat, JobState, StageKind};
use core_contracts::schema::{
    BooleanOperation, FeatureOperation, ParametricRepresentation, Sketch,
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

#[test]
fn conformance() {
    let fixture = text("tests/fixtures/brep/conformance.json");
    block_on(exact::conformance(occt(), limits(), &fixture)).unwrap();
}

#[test]
fn step_sidecar() {
    let made = block_on(exact::step_sidecar(occt(), limits())).unwrap();
    assert_eq!(made.kernel.version, "8.0.2");
}

#[test]
fn step_provenance() {
    block_on(exact::step_sidecar(occt(), limits())).unwrap();
}

#[test]
fn exact_report() {
    block_on(exact::exact_report(occt(), limits())).unwrap();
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
    // What the next export records follows from the folder alone.
    let run = |variable: &str| exported(library(variable), &filleted(), &Order::default()).unwrap();
    let (shipped, marked) = (run(SHIPPED).kernel, run(MARKED).kernel);
    assert_eq!(shipped.version, "8.0.2");
    assert_eq!(marked.version, "8.0.2 marked by the user");
    assert_ne!(shipped.digest, marked.digest);
}

#[test]
fn marker_before_feature() {
    block_on(exact::marker_before_feature(occt(), limits())).unwrap();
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

#[test]
fn exact_gate() {
    block_on(exact::exact_gate(occt(), limits())).unwrap();
}
