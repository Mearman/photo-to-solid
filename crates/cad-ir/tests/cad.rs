//! The parametric representation, its contour tracer, and its default compiler, natively.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

use artefact_store::digest::Sha256;
use cad_ir::canonical::stored;
use cad_ir::check::{Cause, check, counted};
use cad_ir::compile::{Extent, MeshCompiler, Proposer};
use cad_ir::contour::{Raster, STEPS, bytes, doubled_area, trace};
use cad_ir::exact::BRIDGE;
use cad_ir::settings::CadLimits;
use cad_ir::surface::Surface;
use cad_testkit::bench::Plan;
use cad_testkit::checks::{self, agrees, compile_all, compiled, compiler, memory, mesh_of};
use cad_testkit::held::Held;
use cad_testkit::kernel::{BLOCK, MockKernel, Script};
use cad_testkit::parts::{
    block, circle, extrusion, feature, known, level, part, polygon, rectangle, rim,
};
use cad_testkit::raster;
use clipper_adapter::Clipper;
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, decode, encode};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ParametricCompiler, SolidKernel, contract_version,
};
use core_contracts::names::{ComponentKind, ExportFormat, JobState, Route, StageKind, Verdict};
use core_contracts::schema::{
    BooleanOperation, BuildSettings, CalibrationResult, CompileReport, Diagnostic,
    FeatureOperation, Mesh, ParametricRepresentation, PrintabilityReport, ProvenanceTags,
    SketchCurve, SketchLoop,
};
use core_contracts::stage::{
    ReconstructedShape, SolidificationInput, SolidificationOutput, SolidificationStage,
    StageContext, StageError, StageOutput,
};
use core_contracts::version::ContractVersion;
use manifold_adapter::Manifold;
use orchestrator::components::{Catalogue, ComponentError};
use orchestrator::supervisor::{Offer, Orchestrator, OwnedJob};
use runtime_testkit::fixture::{Order, anchor, own};
use runtime_testkit::memory_host::{Deed, MockHost, World};
use solid_engine::mesh::Mesh as WorkingMesh;
use solid_engine::settings::SolidLimits;
use solid_testkit::Counter;
use solid_testkit::context::finish;
use solid_testkit::given::Fate;
use solid_testkit::records::{record_faults, records};
use solid_testkit::shapes::{cuboid, without};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn limits() -> (CadLimits, SolidLimits) {
    let text = std::fs::read_to_string(root().join("configs/limits.json")).unwrap();
    checks::limits(&text).unwrap()
}

fn manifold() -> Rc<dyn SolidKernel> {
    Rc::new(Manifold)
}

fn default_compiler() -> MeshCompiler {
    compiler(limits(), manifold())
}

/// The committed text of a fixture.
fn fixture(name: &str) -> String {
    let path = root().join("tests/fixtures/cad").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// A process with a job whose part is the plan's.
struct Bench {
    host: Rc<MockHost>,
    orchestrator: Orchestrator,
    owned: Box<OwnedJob>,
}

impl Bench {
    fn new(plan: &Rc<Plan>, format: ExportFormat) -> Self {
        Self::on(&World::new(), plan, format)
    }

    fn on(world: &World, plan: &Rc<Plan>, format: ExportFormat) -> Self {
        let bench = Self::reopened(world, plan);
        let mut order = Order::new();
        order.format = format;
        order.route = None;
        pollster::block_on(order.submit(&bench.orchestrator, &bench.owned)).unwrap();
        let parametric = bench.owned.manifest().request.unwrap();
        assert_eq!(parametric.route, None, "the mock job is a parametric one");
        bench
    }

    /// The next process on the same machine, which opens the job that is there.
    fn reopened(world: &World, plan: &Rc<Plan>) -> Self {
        world.workshop.replace(plan.workshop());
        // The stages here are the real ones, which need more than the mock stages that the host plans for.
        world.budget.set(4 << 30);
        let weight = pollster::block_on(anchor(&Sha256, "mock/weight-1")).unwrap();
        let (host, orchestrator) = pollster::block_on(world.start(vec![weight])).unwrap();
        let owned = pollster::block_on(own(&orchestrator)).unwrap();
        Self {
            host,
            orchestrator,
            owned,
        }
    }

    fn run(&self) -> JobState {
        let ran = self.host.drive(self.orchestrator.run(&self.owned));
        ran.unwrap().unwrap()
    }

    fn export(&self, format: ExportFormat) -> JobState {
        let ran = self.orchestrator.export(&self.owned, format);
        self.host.drive(ran).unwrap().unwrap()
    }

    fn offers(&self) -> Vec<Offer> {
        pollster::block_on(self.orchestrator.offers(&self.owned)).unwrap()
    }

    fn told(&self) -> Diagnostic {
        self.owned.manifest().diagnostic.unwrap()
    }

    fn read<T: Schema>(&self, reference: ArtefactRef<T>) -> T {
        decode(&self.bytes(reference.address())).unwrap()
    }

    fn bytes(&self, address: ContentAddress) -> Vec<u8> {
        let record = &self.owned.manifest().artefacts[&address];
        pollster::block_on(self.orchestrator.store().read(record)).unwrap()
    }

    fn solidified(&self) -> SolidificationOutput {
        match &self.owned.manifest().stages[&StageKind::Solidification].output {
            StageOutput::Solidification(output) => output.clone(),
            other => panic!("{other:?}"),
        }
    }

    /// Whether any export is committed.
    fn exported(&self) -> bool {
        self.owned
            .manifest()
            .stages
            .contains_key(&StageKind::Export)
    }

    fn lines(&self, start: &str) -> usize {
        self.host.lines(start).len()
    }
}

fn plan(part: ParametricRepresentation) -> Rc<Plan> {
    Plan::new(limits(), manifold(), part)
}

/// A drilled block, which takes one Boolean.
fn drilled() -> ParametricRepresentation {
    let bore = level(-1.0, circle([20.0, 15.0], 6.0), Vec::new());
    part([
        block("base", BLOCK),
        feature("bore", extrusion(bore, 12.0, BooleanOperation::Difference)),
    ])
}

/// The same block with a hole beside it, which changes nothing.
fn missed() -> ParametricRepresentation {
    let bore = level(-1.0, circle([200.0, 15.0], 6.0), Vec::new());
    part([
        block("base", BLOCK),
        feature("bore", extrusion(bore, 12.0, BooleanOperation::Difference)),
    ])
}

/// A part with two outer edges in one point, which no gate passes.
fn pinched() -> ParametricRepresentation {
    let beside = level(0.0, rectangle([40.0, 30.0], [40.0, 30.0]), Vec::new());
    part([
        block("base", BLOCK),
        feature("beside", extrusion(beside, 10.0, BooleanOperation::Union)),
    ])
}

/// Another compiler, which gives one mesh for every part.
struct Gives(ContractVersion, WorkingMesh);

impl Component for Gives {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "blocks".to_owned(),
            contract: self.0,
        }
    }
}

impl ParametricCompiler for Gives {
    fn compile<'a>(
        &'a self,
        context: &'a dyn StageContext,
        representation: ArtefactRef<ParametricRepresentation>,
    ) -> ComponentFuture<'a, ArtefactRef<CompileReport>> {
        Box::pin(async move {
            let solid = solid_engine::stage::write_mesh(context, &self.1).await?;
            let report = CompileReport {
                attempts: vec![core_contracts::schema::CompileAttempt {
                    representation,
                    error: None,
                }],
                solid: Some(solid),
                faces: Vec::new(),
                faceted_features: Vec::new(),
            };
            core_contracts::stage::write_artefact(context, &report).await
        })
    }
}

fn small() -> WorkingMesh {
    cuboid([0.0; 3], [7.0, 5.0, 3.0])
}

#[test]
fn swap_compiler() {
    let contract = contract_version(ComponentKind::ParametricCompiler);
    let mut catalogue = Catalogue::default();
    catalogue
        .parametric_compiler(Rc::new(default_compiler()))
        .unwrap();
    let replacement: Rc<dyn ParametricCompiler> = Rc::new(Gives(contract, small()));
    catalogue
        .parametric_compiler(Rc::clone(&replacement))
        .unwrap();
    let other = Rc::new(Gives(ContractVersion::new(contract.major + 1, 0), small()));
    let refused = catalogue.parametric_compiler(other);
    assert!(
        matches!(refused, Err(ComponentError::Version(_))),
        "{refused:?}"
    );

    // The configuration names the compiler, and the job runs the one that it names.
    let plan = plan(drilled());
    plan.compiler.replace(Some(replacement));
    let bench = Bench::new(&plan, ExportFormat::ThreeMf);
    assert_eq!(
        bench.run(),
        JobState::Completed,
        "{:?}",
        bench.owned.manifest().diagnostic
    );
    let report: PrintabilityReport = bench.read(bench.solidified().report);
    assert_eq!(report.bodies.value, Some(1.0));
    assert_eq!(bench.lines("boolean"), 0);

    // The exact kernel is replaced in the same way, and one of another major version is never given an operation.
    let script = Script::new();
    plan.exact.replace(Rc::new(MockKernel(Rc::clone(&script))));
    plan.part.replace(part([block("base", BLOCK)]));
    let bench = Bench::new(&plan, ExportFormat::Step);
    assert_eq!(
        bench.run(),
        JobState::Completed,
        "{:?}",
        bench.owned.manifest().diagnostic
    );
    assert!(script.calls.borrow().iter().any(|call| call == "write"));
    script.calls.borrow_mut().clear();
    script.bridge.set(ContractVersion::new(BRIDGE.major + 1, 0));
    let bench = Bench::new(&plan, ExportFormat::Step);
    bench.run();
    assert_eq!(*script.calls.borrow(), ["open"]);
    let omitted = bench.owned.manifest().omitted.unwrap();
    assert!(
        omitted.reason.contains("exact-kernel-bridge"),
        "{}",
        omitted.reason
    );
}

/// Text that is no part: broken, cut short, or with values that no part can have.
fn corpus() -> Vec<Vec<u8>> {
    let sound = encode(&known().remove(1).part).unwrap();
    let mut corpus: Vec<Vec<u8>> = (0..sound.len())
        .step_by(7)
        .map(|end| sound[..end].to_vec())
        .collect();
    let text = String::from_utf8(sound).unwrap();
    for (from, to) in [
        ("\"features\"", "\"script\""),
        ("extrusion", "eval"),
        ("\"depth\":4.0", "\"depth\":\"require('fs')\""),
        ("\"depth\":4.0", "\"depth\":1e999"),
        ("\"depth\":4.0", "\"depth\":null"),
        ("20.0", "[[[[[[[["),
    ] {
        assert!(text.contains(from), "{from} is not in {text}");
        corpus.push(text.replace(from, to).into_bytes());
    }
    corpus.push([b"{\"schema\":".as_slice(), &b"[".repeat(100_000)].concat());
    corpus
}

/// Parts that decode but cannot be built, made by turning the numbers of sound ones into others.
fn twisted() -> Vec<ParametricRepresentation> {
    let mut twisted = Vec::new();
    // A generator with a fixed start, so that every run tries the same.
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let odd = [
        0.0, -0.0, -1.0, 1e-300, 1e300, 1e12, -1e12, 1e-12, 0.5, 360.0, 361.0,
    ];
    for known in known() {
        let text = String::from_utf8(encode(&known.part).unwrap()).unwrap();
        let numbers: Vec<_> = text
            .match_indices(|at: char| at.is_ascii_digit() || at == '-' || at == '.')
            .map(|(at, _)| at)
            .collect();
        for _ in 0..12 {
            let at = numbers[next(numbers.len() as u64) as usize];
            let part = |from: usize, step: isize| {
                let mut end = from as isize;
                let bytes = text.as_bytes();
                let inside = |at: isize| {
                    usize::try_from(at)
                        .ok()
                        .and_then(|at| bytes.get(at))
                        .is_some_and(|byte| byte.is_ascii_digit() || b"-+.e".contains(byte))
                };
                while inside(end + step) {
                    end += step;
                }
                end as usize
            };
            let (from, to) = (part(at, -1), part(at, 1) + 1);
            let value = odd[next(odd.len() as u64) as usize];
            let changed = format!("{}{value:?}{}", &text[..from], &text[to..]);
            if let Ok(part) = decode(changed.as_bytes()) {
                twisted.push(part);
            }
        }
    }
    twisted
}

#[test]
fn schema_and_fuzz() {
    // Every construct that the representation has is in a part of known measures, and each compiles to them.
    let mut operations = BTreeSet::new();
    let (mut arcs, mut holes) = (false, false);
    for known in known() {
        for feature in &known.part.features {
            let name = feature.operation_name();
            match &feature.operation {
                FeatureOperation::Extrusion {
                    sketch, boolean, ..
                }
                | FeatureOperation::Revolution {
                    sketch, boolean, ..
                } => {
                    operations.insert(format!("{name} {boolean:?}"));
                    holes |= !sketch.inner.is_empty();
                    arcs |= sketch.loops().any(|stored| matches!(stored, SketchLoop::Path { curves, .. } if curves.iter().any(|curve| matches!(curve, SketchCurve::Arc { .. }))));
                }
                _ => {
                    operations.insert(name.to_owned());
                }
            }
        }
    }
    let wanted = [
        "chamfer",
        "extrusion Difference",
        "extrusion Intersection",
        "extrusion Union",
        "fillet",
        "revolution Union",
    ];
    assert!(operations.iter().eq(wanted), "{operations:?}");
    assert!(arcs && holes);
    compile_all(&default_compiler()).unwrap();

    for text in corpus() {
        let read = decode::<ParametricRepresentation>(&text);
        assert!(
            read.is_err(),
            "{}",
            String::from_utf8_lossy(&text[..text.len().min(80)])
        );
        let memory = memory();
        let address = memory.put(&text).unwrap();
        let compiler = default_compiler();
        let refused = finish(compiler.compile(&memory, ArtefactRef::new(address))).unwrap();
        assert!(
            matches!(refused, Err(StageError::Artefact(_))),
            "{refused:?}"
        );
        assert!(memory.steps.borrow().is_empty(), "a step ran for no part");
    }
    let compiler = default_compiler();
    let twisted = twisted();
    assert!(twisted.len() > 100, "only {} parts are left", twisted.len());
    let mut refused = 0;
    for part in twisted {
        let (report, mesh) = compiled(&compiler, &memory(), &part).unwrap();
        // Whatever still compiles is a sound solid, and anything else says why it is none.
        match mesh {
            Some(mesh) => {
                let mesh = mesh.placed([1.0, 0.0, 0.0, 0.0], 1.0).unwrap();
                let (_, judgement) = solid_testkit::checks::judged(&mesh, &limits().1).unwrap();
                assert!(judgement.defects.is_empty(), "{:?}", judgement.defects);
            }
            None => {
                refused += 1;
                let error = report.attempts[0].error.as_ref().unwrap();
                assert!(!error.reason.is_empty());
            }
        }
    }
    assert!(refused > 20, "only {refused} parts were refused");
}

#[test]
fn fallback_report() {
    // The user asked for a STEP file, the exact kernel failed, and the user confirmed a mesh.
    let plan = plan(drilled());
    let script = Script::new();
    script
        .refuses
        .replace(Some((1, "the library gave up".to_owned())));
    plan.exact.replace(Rc::new(MockKernel(script)));
    let bench = Bench::new(&plan, ExportFormat::Step);
    assert_eq!(bench.run(), JobState::AwaitingChoice);
    assert!(!bench.exported());
    let lost = vec!["bore".to_owned()];
    assert!(
        bench.offers().contains(&Offer::Faceted { lost }),
        "{:?}",
        bench.offers()
    );

    let quarter = std::f64::consts::FRAC_1_SQRT_2;
    let mut reports = Vec::new();
    // As given the block lies flat. Turned on its short side it stands on a base of 30 by 10 with a bore that overhangs.
    for rotation in [[1.0, 0.0, 0.0, 0.0], [quarter, 0.0, quarter, 0.0]] {
        let mut thresholds = limits().1.printer;
        thresholds.topple_min = 20.0;
        let settings = BuildSettings {
            rotation,
            thresholds,
        };
        let set = bench.orchestrator.set_build(&bench.owned, Some(&settings));
        bench.host.drive(set).unwrap().unwrap();
        assert_eq!(
            bench.export(ExportFormat::ThreeMf),
            JobState::Completed,
            "{:?}",
            bench.owned.manifest().diagnostic
        );
        let output = bench.solidified();
        let report: PrintabilityReport = bench.read(output.report);
        assert_eq!(report.solid, output.solid);
        let compilation: CompileReport = bench.read(output.compilation.unwrap());
        assert_eq!(compilation.faceted_features, ["bore"]);
        reports.push(report);
    }
    // The mock job's scale is a whole number of millimetres for each unit.
    let factor = match &bench.owned.manifest().stages[&StageKind::Calibration].output {
        StageOutput::Calibration(output) => bench.read(output.calibration).scale().unwrap(),
        other => panic!("{other:?}"),
    };
    let tolerance = 0.01;
    let near = |found: Option<f64>, right: f64| {
        let found = found.unwrap();
        assert!(
            (found - right).abs() <= tolerance * right.abs().max(1e-9),
            "{found} where {right} is right"
        );
    };
    let [flat, standing] = &reports[..] else {
        panic!()
    };
    // The thinnest wall is the one between the bore and the long side: 9 of the 30 units.
    near(flat.wall_thickness.value, 9.0_f64.min(10.0) * factor);
    near(standing.wall_thickness.value, 9.0 * factor);
    assert_eq!(flat.bodies.value, Some(1.0));
    assert_eq!(flat.enclosed_voids, 0);
    assert_eq!(
        (flat.overhang.verdict, flat.overhang.value),
        (Verdict::Pass, Some(0.0))
    );
    assert_eq!(standing.overhang.verdict, Verdict::Fail);
    // Flat, the centre lies 5 above a base that ends 15 from it. Standing it is 20 above one that ends 5 from it.
    near(flat.stability.value, (15.0_f64 / 5.0).atan().to_degrees());
    near(
        standing.stability.value,
        (5.0_f64 / 20.0).atan().to_degrees(),
    );
    assert_eq!(flat.stability.verdict, Verdict::Pass);
    assert_eq!(standing.stability.verdict, Verdict::Fail);

    // A repeat gives exactly the same, and without a report there is no file.
    let again = Bench::new(&plan, ExportFormat::ThreeMf);
    assert_eq!(again.run(), JobState::Completed);
    let repeated: PrintabilityReport = again.read(again.solidified().report);
    let once = Bench::new(&plan, ExportFormat::ThreeMf);
    once.run();
    assert_eq!(repeated, once.read(once.solidified().report));
}

/// A solid kernel that does what it is told.
struct Stub(Rc<dyn Fn() -> Result<WorkingMesh, StageError>>);

impl Component for Stub {
    fn info(&self) -> ComponentInfo {
        Manifold.info()
    }
}

impl SolidKernel for Stub {
    fn boolean<'a>(
        &'a self,
        context: &'a dyn StageContext,
        _: BooleanOperation,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<Mesh>,
    ) -> ComponentFuture<'a, ArtefactRef<Mesh>> {
        Box::pin(async move {
            let mesh = (self.0)()?;
            solid_engine::stage::write_mesh(context, &mesh).await
        })
    }
}

fn stub(give: impl Fn() -> Result<WorkingMesh, StageError> + 'static) -> MeshCompiler {
    compiler(limits(), Rc::new(Stub(Rc::new(give))))
}

#[track_caller]
fn refused(compiler: &MeshCompiler, part: &ParametricRepresentation) -> Diagnostic {
    let (report, mesh) = compiled(compiler, &memory(), part).unwrap();
    assert!(mesh.is_none(), "it compiled");
    report.attempts.last().unwrap().error.clone().unwrap()
}

/// A part with this many features, as `features_max` counts them.
fn many(count: usize) -> ParametricRepresentation {
    let sides = count - 1;
    let points: Vec<_> = (0..sides)
        .map(|at| {
            let angle = std::f64::consts::TAU * at as f64 / sides as f64;
            [100.0 * angle.cos(), 100.0 * angle.sin()]
        })
        .collect();
    let sketch = level(0.0, polygon(&points), Vec::new());
    part([feature(
        "wheel",
        extrusion(sketch, 10.0, BooleanOperation::Union),
    )])
}

#[test]
fn failure_diagnostics() {
    let default = default_compiler();
    let names = |diagnostic: &Diagnostic, feature: &str, operation: &str| {
        assert_eq!(
            diagnostic.subject.as_deref(),
            Some(feature),
            "{diagnostic:?}"
        );
        assert!(
            diagnostic.reason.contains(operation),
            "{}",
            diagnostic.reason
        );
    };
    let mut reasons = Vec::new();

    // An error on a declared feature names it and its operation.
    let error = Diagnostic {
        stage: StageKind::Solidification,
        reason: "the library gave up".to_owned(),
        subject: None,
    };
    let gives_up = stub(move || Err(StageError::Diagnosed(error.clone())));
    let told = refused(&gives_up, &drilled());
    names(&told, "bore", "extrusion");
    assert!(told.reason.contains("the library gave up"));
    reasons.push(told.reason);

    // So does a feature that has no effect, and one that leaves nothing.
    let told = refused(&default, &missed());
    names(&told, "bore", "extrusion");
    reasons.push(told.reason);
    let whole = level(-1.0, rectangle([-1.0; 2], [50.0; 2]), Vec::new());
    let nothing = part([
        block("base", BLOCK),
        feature("all", extrusion(whole, 50.0, BooleanOperation::Difference)),
    ]);
    let told = refused(&default, &nothing);
    names(&told, "all", "extrusion");
    reasons.push(told.reason);

    // A coordinate that is not finite, from numbers that are.
    let huge = 1e200;
    let vast = part([block("vast", [huge; 3])]);
    let told = refused(&default, &vast);
    assert!(told.reason.contains("finite"), "{}", told.reason);
    reasons.push(told.reason);

    // A part of hardly any volume, one that fails the gate, and one that misses its dimension have no feature to blame.
    let speck = stub(|| Ok(both_specks()));
    let told = refused(&speck, &drilled());
    names(&told, "bore", "hardly any volume");
    reasons.push(told.reason);
    let told = refused(&default, &pinched());
    names(&told, "beside", "gate");
    reasons.push(told.reason);
    let mut measured = default_compiler();
    let extent = |length: f64| {
        Some(Extent {
            direction: [0.0, 0.0, 1.0],
            length,
            error_max: 0.01,
        })
    };
    measured.extent = extent(10.05);
    assert!(
        compiled(&measured, &memory(), &drilled())
            .unwrap()
            .1
            .is_some()
    );
    measured.extent = extent(10.2);
    let told = refused(&measured, &drilled());
    names(&told, "bore", "10.2");
    reasons.push(told.reason);

    // One feature above the limit, at the default and at another one, names nothing, since nothing was attempted.
    for features_max in [limits().0.features_max, 60] {
        let mut limited = default_compiler();
        limited.limits.features_max = features_max;
        let fits = many(features_max);
        assert_eq!(counted(&fits), features_max);
        assert_eq!(check(&fits, &limited.limits), Ok(()));
        let failure = check(&many(features_max + 1), &limited.limits).unwrap_err();
        assert_eq!(failure.cause, Cause::TooManyFeatures);
        let memory = memory();
        let (report, _) = compiled(&limited, &memory, &many(features_max + 1)).unwrap();
        let told = report.attempts[0].error.clone().unwrap();
        assert_eq!(told.subject, None);
        assert!(told.reason.contains(&features_max.to_string()));
        assert!(!memory.steps.borrow().iter().any(|step| step == "wheel"));
        if features_max == 60 {
            reasons.push(told.reason);
        }
    }

    // A crash and a timeout of the worker name the last attempted step, through the orchestrator (row 6), and the job neither times out nor steps down.
    for fate in [Fate::Dies, Fate::Hangs] {
        let plan = plan(drilled());
        plan.fate.set(Some((0, fate)));
        let bench = Bench::new(&plan, ExportFormat::ThreeMf);
        let configuration = bench.owned.manifest().configuration;
        assert_eq!(bench.run(), JobState::Failed, "{fate:?}");
        let told = bench.told();
        assert_eq!(told.subject.as_deref(), Some("bore"), "{told:?}");
        assert_eq!(bench.owned.manifest().configuration, configuration);
        assert_eq!(bench.lines("compile"), 1);
        assert!(!bench.exported());
        reasons.push(told.reason);
    }
    let count = reasons.len();
    reasons.sort();
    reasons.dedup();
    assert_eq!(
        reasons.len(),
        count,
        "two failures give one reason: {reasons:#?}"
    );
}

/// Two blocks far apart that are far too small for the box round them.
fn both_specks() -> WorkingMesh {
    let far = 40.0;
    solid_testkit::shapes::both(&cuboid([0.0; 3], [1e-3; 3]), &cuboid([far; 3], [1e-3; 3]))
}

#[test]
fn handoff() {
    let bench = Bench::new(&plan(missed()), ExportFormat::ThreeMf);
    assert_eq!(bench.run(), JobState::Failed);
    assert!(bench.offers().contains(&Offer::OrganicHandoff));
    assert_eq!(bench.lines("organic"), 0);
    let before = bench.owned.manifest();
    let given = bench.host.lines("parametric: ");

    let taken = bench
        .orchestrator
        .hand_over(&bench.owned, Route::SingleImage);
    assert_eq!(
        bench.host.drive(taken).unwrap().unwrap(),
        JobState::Completed
    );
    let organic = bench.host.lines("organic ");
    assert_eq!(organic.len(), 1, "the route is called once");
    // The views, masks, poses, priors, and scale are the very artefacts that the parametric part was made from.
    let read = |line: &str| line.split_once(": ").unwrap().1.to_owned();
    assert_eq!(read(&organic[0]), read(&given[0]));
    let after = bench.owned.manifest();
    for stage in [StageKind::Ingestion, StageKind::Calibration] {
        assert_eq!(after.stages[&stage], before.stages[&stage], "{stage}");
    }
    let status = |manifest: &artefact_store::manifest::JobManifest| match &manifest.stages
        [&StageKind::Calibration]
        .output
    {
        StageOutput::Calibration(output) => bench.read(output.calibration).status(),
        other => panic!("{other:?}"),
    };
    assert_eq!(status(&after), status(&before));
    assert_eq!(
        after.request.unwrap().signals,
        before.request.unwrap().signals
    );
}

#[test]
fn contour_fixture() {
    let regions = checks::traced().unwrap();
    assert_eq!(regions.len(), 2, "the shape and the square beside it");
    let main = regions
        .iter()
        .max_by_key(|region| doubled_area(&region.outer))
        .unwrap();
    assert_eq!(main.holes.len(), 1);
    let area = |points: &[[i64; 2]]| doubled_area(points) as f64 / 2.0 / (STEPS * STEPS) as f64;
    let [covered, hole] = raster::areas();
    // Each corner is cut by less than an eighth of a pixel.
    assert!(
        (area(&main.outer) - covered).abs() < 1.0,
        "{}",
        area(&main.outer)
    );
    assert!(
        (area(&main.holes[0]) + hole).abs() < 0.6,
        "{}",
        area(&main.holes[0])
    );
    let place = |[x, y]: [i64; 2]| [x as f64 / STEPS as f64, y as f64 / STEPS as f64];
    for point in main.outer.iter().map(|point| place(*point)) {
        let [x, y] = point;
        // Every point of the round end lies on its circle, and every other one on a side of the shape.
        let off = if x > 80.5 {
            ((x - 80.0).hypot(y - 30.0) - raster::ROUND).abs()
        } else {
            let lines = [(x - 10.0), (x - 40.0), (y - 10.0), (y - 50.0), (y - 110.0)];
            lines.into_iter().map(f64::abs).fold(f64::MAX, f64::min)
        };
        assert!(off < 0.3, "({x}, {y}) lies {off} pixels from the shape");
    }
    // Marching Squares interpolates: a half covered pixel moves the boundary by a part of a pixel, which following whole pixels cannot do.
    let row = |edge: u8| {
        let values = [0, 255, 255, edge, 0].repeat(3);
        let raster = Raster {
            size: [5, 3],
            values: &values,
        };
        let regions = trace(&raster, &Counter::new()).unwrap();
        let right = regions[0].outer.iter().map(|point| point[0]).max().unwrap();
        right as f64 / STEPS as f64
    };
    assert_eq!(row(0), 3.0);
    assert!((row(128) - 3.5).abs() < 0.01, "{}", row(128));
    assert!(
        (row(192) - (3.5 + 64.5 / 192.0)).abs() < 0.01,
        "{}",
        row(192)
    );
    // Two pixels that touch in a corner are apart, unless the corner between them is covered enough.
    let corner = |rest: u8| {
        let values = [255, rest, rest, 255];
        let raster = Raster {
            size: [2, 2],
            values: &values,
        };
        trace(&raster, &Counter::new()).unwrap().len()
    };
    assert_eq!((corner(0), corner(120)), (2, 1));

    // The clean-room record covers every file of the tracer's directory and names what is there.
    let document = std::fs::read_to_string(root().join("crates/cad-ir/PROVENANCE.md")).unwrap();
    let folder = std::fs::read_dir(root().join("crates/cad-ir/src/contour")).unwrap();
    let mut sources: BTreeSet<String> = folder
        .map(|entry| {
            format!(
                "src/contour/{}",
                entry.unwrap().file_name().to_str().unwrap()
            )
        })
        .collect();
    assert_eq!(record_faults(&document, &sources), Vec::<String>::new());
    assert_eq!(records(&document)[0].0, "Contour tracer");
    let without = document.replacen("none was copyleft code", "", 1);
    assert!(!record_faults(&without, &sources).is_empty());
    sources.insert("src/contour/new.rs".to_owned());
    assert!(!record_faults(&document, &sources).is_empty());
}

#[test]
fn canonical_form() {
    let texts: Vec<String> =
        serde_json::from_str::<Vec<serde_json::Value>>(&fixture("equal_parts.json"))
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
    assert!(texts.len() > 1);
    let addresses = checks::canonical(&texts).unwrap();
    let right = fixture("canonical.txt");
    for (text, address) in texts.iter().zip(&addresses) {
        assert_eq!(address, right.trim(), "{text}");
    }
    // A part that differs has another address.
    let mut other: ParametricRepresentation = decode(texts[0].as_bytes()).unwrap();
    if let FeatureOperation::Extrusion { depth, .. } = &mut other.features[0].operation {
        *depth = depth.next_up();
    }
    assert_ne!(checks::address(&other).unwrap().to_string(), right.trim());
    assert_eq!(
        stored(&other).unwrap(),
        stored(&cad_ir::canonical::normalised(&other)).unwrap()
    );
}

#[test]
fn repeat_compile() {
    let compiler = default_compiler();
    for known in known() {
        let first = mesh_of(&compiler, &known.part).unwrap();
        let bits = |mesh: &WorkingMesh| {
            mesh.positions
                .iter()
                .flatten()
                .map(|part| part.to_bits())
                .collect::<Vec<_>>()
        };
        for _ in 0..2 {
            let again = mesh_of(&default_compiler(), &known.part).unwrap();
            assert_eq!(again.triangles, first.triangles, "{}", known.name);
            assert_eq!(bits(&again), bits(&first), "{}", known.name);
        }
    }
    // The results of the native build, to which the others are held.
    let outcomes = compile_all(&compiler).unwrap();
    let right = serde_json::from_str(&fixture("compiled.json")).unwrap();
    let tolerances: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("configs/parity_tolerances.json")).unwrap(),
    )
    .unwrap();
    let tolerance = tolerances["fields_and_meshes"]["values"]["surface_deviation_p95_max"]["value"]
        .as_f64()
        .unwrap();
    checks::same_outcomes(&outcomes, &right, tolerance).unwrap();
}

#[test]
fn compile_death() {
    let world = World::new();
    let plan = plan(drilled());
    let bench = Bench::on(&world, &plan, ExportFormat::ThreeMf);
    // The compiler runs in the host's own process, which dies with it.
    bench.host.when("boolean", Deed::KillProcess);
    assert!(
        bench
            .host
            .drive(bench.orchestrator.run(&bench.owned))
            .is_none()
    );
    drop(bench);

    let bench = Bench::reopened(&world, &plan);
    let manifest = bench.owned.manifest();
    assert_eq!(manifest.state, JobState::Failed);
    let told = bench.told();
    assert_eq!(told.subject.as_deref(), Some("bore"), "{told:?}");
    // Nothing runs again until the user says so.
    assert_eq!(bench.run(), JobState::Failed);
    assert_eq!(bench.lines("compile"), 0);
    assert!(bench.offers().contains(&Offer::Rerun));
    let resumed = bench
        .orchestrator
        .resume(&bench.owned, orchestrator::recovery::Goal::Export);
    assert_eq!(
        bench.host.drive(resumed).unwrap().unwrap(),
        JobState::Completed
    );
    assert_eq!(bench.lines("compile"), 1);
}

/// Answers each failure with the next of its parts, and keeps what it was told.
struct Answers {
    parts: RefCell<Vec<ParametricRepresentation>>,
    told: RefCell<Vec<(ParametricRepresentation, Diagnostic)>>,
}

impl Proposer for Answers {
    fn repair<'a>(
        &'a self,
        _: &'a dyn StageContext,
        failed: &'a ParametricRepresentation,
        error: &'a Diagnostic,
    ) -> ComponentFuture<'a, Option<ParametricRepresentation>> {
        self.told.borrow_mut().push((failed.clone(), error.clone()));
        let mut parts = self.parts.borrow_mut();
        let next = if parts.is_empty() {
            None
        } else {
            Some(parts.remove(0))
        };
        Box::pin(std::future::ready(Ok(next)))
    }
}

fn answers(parts: Vec<ParametricRepresentation>) -> Rc<Answers> {
    Rc::new(Answers {
        parts: RefCell::new(parts),
        told: RefCell::default(),
    })
}

#[test]
fn retry_limit() {
    for most in [limits().0.repair_retries_max, 1] {
        let mut compiler = default_compiler();
        compiler.limits.repair_retries_max = most;
        // The last answer that is allowed is right.
        let mut parts = vec![pinched(); most - 1];
        parts.push(drilled());
        let proposer = answers(parts);
        compiler.proposer = Some(Rc::clone(&proposer) as _);
        let memory = memory();
        let (report, mesh) = compiled(&compiler, &memory, &missed()).unwrap();
        assert!(mesh.is_some(), "{:?}", report.attempts);
        assert_eq!(report.attempts.len(), most + 1);
        // Each answer was asked for with the part that failed and its own error, and the report lists every attempt with both.
        let told = proposer.told.borrow();
        assert_eq!(told.len(), most);
        for (at, (failed, error)) in told.iter().enumerate() {
            let attempt = &report.attempts[at];
            assert_eq!(attempt.error.as_ref(), Some(error));
            assert_eq!(&memory.load(attempt.representation).unwrap(), failed);
            assert_eq!(*failed, if at == 0 { missed() } else { pinched() });
        }
        assert_eq!(report.attempts[most].error, None);
        assert_eq!(
            memory.load(report.attempts[most].representation).unwrap(),
            drilled()
        );

        // One that never gets it right is asked exactly as often as is allowed.
        let proposer = answers(vec![missed(); most + 5]);
        compiler.proposer = Some(Rc::clone(&proposer) as _);
        let (report, mesh) = compiled(&compiler, &memory, &missed()).unwrap();
        assert!(mesh.is_none());
        assert_eq!(proposer.told.borrow().len(), most);
        assert_eq!(report.attempts.len(), most + 1);
        assert!(
            report
                .attempts
                .iter()
                .all(|attempt| attempt.error.is_some())
        );
    }
}

/// A solid kernel that gives a block with a face missing.
fn open_block() -> Rc<dyn SolidKernel> {
    Rc::new(Stub(Rc::new(|| {
        Ok(without(&cuboid([0.0; 3], BLOCK), |face| face == 0))
    })))
}

#[test]
fn no_repair_no_export() {
    // A compile error, a failed gate, and a part that only rounding for the file breaks.
    let gap = 2e-5;
    let at = 1_000.000_01;
    let grooved = polygon(&[
        [0.0, 0.0],
        [2000.0, 0.0],
        [2000.0, 100.0],
        [at + gap, 100.0],
        [at + gap, 60.0],
        [at, 60.0],
        [at, 100.0],
        [0.0, 100.0],
    ]);
    let grooved = part([feature(
        "plate",
        extrusion(
            level(0.0, grooved, Vec::new()),
            100.0,
            BooleanOperation::Union,
        ),
    )]);
    let broken = Plan::new(limits(), open_block(), drilled());
    for (plan, name) in [
        (plan(missed()), "error"),
        (broken, "open"),
        (plan(pinched()), "gate"),
        (plan(grooved), "rounding"),
    ] {
        for format in [ExportFormat::ThreeMf, ExportFormat::Stl] {
            let bench = Bench::new(&plan, format);
            assert_eq!(bench.run(), JobState::Failed, "{name}");
            assert!(!bench.exported(), "{name} was exported");
            assert_eq!(bench.lines("repairable solid"), 0, "{name}");
            assert!(
                !bench.offers().iter().any(|offer| matches!(
                    offer,
                    Offer::ThickenedRebuild { .. } | Offer::PrintableExport
                )),
                "{name}"
            );
            let thickened = bench.orchestrator.rebuild_thickened(&bench.owned);
            assert_eq!(
                bench.host.drive(thickened).unwrap().unwrap(),
                JobState::Failed
            );
        }
    }
    // Whatever its compiler thinks of it, a part that fails the stage's own gate is refused there, and the very same mesh does reach repair in a solid that may be repaired.
    let open = without(&cuboid([0.0; 3], BLOCK), |face| face == 0);
    let mut stage = solid_testkit::checks::stage(&limits().1);
    let contract = contract_version(ComponentKind::ParametricCompiler);
    stage.compiler = Some(Rc::new(Gives(contract, open.clone())));
    let memory = memory();
    let part = memory.store(&drilled()).unwrap();
    let input = SolidificationInput::of(
        ReconstructedShape::Parametric(part),
        memory
            .store(&ProvenanceTags {
                solid: part.address(),
                regions: Vec::new(),
            })
            .unwrap(),
        memory.store(&CalibrationResult::Uncalibrated).unwrap(),
        ExportFormat::Stl,
    );
    let repaired = || memory.steps.borrow().iter().any(|step| step == "repair");
    for thicken in [false, true] {
        let input = SolidificationInput {
            thicken,
            ..input.clone()
        };
        let ended = finish(stage.run(&memory, &input)).unwrap();
        assert!(matches!(ended, Err(StageError::Diagnosed(_))), "{ended:?}");
        assert!(!repaired());
    }
    finish(stage.settle(&memory, &open)).unwrap().unwrap();
    assert!(repaired());
}

#[test]
fn no_silent_substitution() {
    let bench = Bench::new(&plan(missed()), ExportFormat::ThreeMf);
    bench.run();
    // The user does nothing, or tries another format, and then reruns the part.
    bench.run();
    bench.export(ExportFormat::Stl);
    let resumed = bench
        .orchestrator
        .resume(&bench.owned, orchestrator::recovery::Goal::Export);
    bench.host.drive(resumed).unwrap().unwrap();
    assert_eq!(bench.lines("organic"), 0);
    assert!(!bench.exported());
    let taken = bench
        .orchestrator
        .hand_over(&bench.owned, Route::SingleImage);
    bench.host.drive(taken).unwrap().unwrap();
    assert_eq!(bench.lines("organic"), 1);
}

#[test]
fn contour_offset() {
    checks::contour_offset(&Clipper).unwrap();
}

#[test]
fn contour_bytes() {
    let right = fixture("contour.txt");
    for _ in 0..3 {
        assert_eq!(checks::contour_digest().unwrap(), right.trim());
    }
    assert!(!bytes(&checks::traced().unwrap()).is_empty());
}

#[test]
fn faceted_fillets() {
    let (cad, _) = limits();
    // How finely a curve is divided follows both tolerances, each at its default and at another value.
    for (chord, angle) in [
        (cad.tess_chord_max, cad.tess_angle_max),
        (1e-3, 5.0),
        (1e-2, 2.0),
    ] {
        let mut compiler = default_compiler();
        compiler.limits.tess_chord_max = chord;
        compiler.limits.tess_angle_max = angle;
        for known in known()
            .into_iter()
            .filter(|known| !known.part.faceted_features().is_empty())
        {
            let memory = memory();
            let (report, mesh) = compiled(&compiler, &memory, &known.part).unwrap();
            let mesh = mesh.unwrap_or_else(|| panic!("{}: {:?}", known.name, report.attempts));
            agrees(&known, &mesh, &compiler.limits).unwrap();
            let lost: Vec<_> = known
                .part
                .features
                .iter()
                .filter(|feature| feature.is_faceted())
                .map(|feature| feature.name.clone())
                .collect();
            assert_eq!(report.faceted_features, lost, "{}", known.name);
            let allowed = chord * mesh.diagonal() * 1.01;
            // Every facet of a curved face lies within a chord of it, and turns from the next one by no more than the angle.
            for run in &report.faces {
                let faces = run.first_face as usize..(run.first_face + run.faces) as usize;
                assert!(
                    run.declared.is_some(),
                    "{}: a face lies on no declared surface",
                    known.name
                );
                let mut normals = std::collections::BTreeMap::new();
                for face in faces {
                    let corners = mesh.triangles[face];
                    let facing = solid_engine::vector::unit(solid_engine::vector::normal(
                        mesh.corners(face),
                    ))
                    .unwrap();
                    for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                        let edge = [corners[a].min(corners[b]), corners[a].max(corners[b])];
                        if let Some(other) = normals.insert(edge, facing) {
                            let turn = solid_engine::vector::dot(facing, other)
                                .clamp(-1.0, 1.0)
                                .acos()
                                .to_degrees();
                            // The two surfaces of a rim on a round edge turn both ways at once.
                            assert!(
                                turn <= 1.5 * angle,
                                "{}: neighbours turn by {turn} degrees",
                                known.name
                            );
                        }
                    }
                }
            }
            if known.name == "rounded-disc" {
                let torus = Surface::Torus {
                    centre: [0.0, 0.0, 6.5],
                    axis: [0.0, 0.0, 1.0],
                    major: 9.5,
                    minor: 2.5,
                };
                let rim: Vec<_> = report
                    .faces
                    .iter()
                    .filter(|run| run.declared == Some(3))
                    .collect();
                assert!(!rim.is_empty());
                for run in rim {
                    for face in run.first_face..run.first_face + run.faces {
                        for corner in mesh.corners(face as usize) {
                            assert!(torus.offset(corner).0.abs() <= 2.0 * allowed);
                        }
                    }
                }
            }
        }
    }
    // An edge that a mesh cannot round within the tolerances fails, with the feature named.
    let corner = part([
        block("base", BLOCK),
        feature(
            "corner",
            FeatureOperation::Fillet {
                edges: vec![[20.0, 0.0, 10.0], [0.0, 15.0, 10.0], [0.0, 0.0, 5.0]],
                radius: 2.0,
            },
        ),
    ]);
    let told = refused(&default_compiler(), &corner);
    assert_eq!(told.subject.as_deref(), Some("corner"));
    assert!(told.reason.contains("fillet"), "{}", told.reason);
}

#[test]
fn work_units() {
    // One unit for each row of cells, of which there is one more than of pixels.
    let drawn = raster::part();
    let counter = Counter::new();
    trace(&drawn.raster(), &counter).unwrap();
    assert_eq!(counter.units.get(), drawn.size[1] as u64 + 1);
    for stop_after in [0, 5] {
        let counter = Counter::stopping_after(stop_after);
        assert!(trace(&drawn.raster(), &counter).is_err());
        assert_eq!(counter.units.get(), stop_after);
    }

    // One for each feature's own solid and one for each call of the kernel, which reports its own. The rest are the gate's.
    let units = |part: &ParametricRepresentation| {
        let memory = memory();
        let (_, mesh) = compiled(&default_compiler(), &memory, part).unwrap();
        let counter = Counter::new();
        let mesh = mesh.unwrap().placed([1.0, 0.0, 0.0, 0.0], 1.0).unwrap();
        let solid = solid_engine::mesh::Solid::round(&mesh, &counter).unwrap();
        let batch =
            solid_engine::stage::Batches::of(core_contracts::ladder::MemoryTier::Balanced).pairs;
        solid_engine::gate::judge(&solid, &limits().1.gate, batch, &counter).unwrap();
        memory.units.get() - counter.units.get()
    };
    assert_eq!(units(&part([block("base", BLOCK)])), 1);
    assert_eq!(units(&drilled()), 2 + 1);
    let rounded = part([
        block("base", BLOCK),
        feature(
            "rim",
            FeatureOperation::Fillet {
                edges: rim(BLOCK),
                radius: 2.0,
            },
        ),
    ]);
    assert_eq!(units(&rounded), 2 + 1);
}

/// The mesh Booleans with a list of the calls that reach them.
struct Recorded(RefCell<Vec<BooleanOperation>>);

impl Component for Recorded {
    fn info(&self) -> ComponentInfo {
        Manifold.info()
    }
}

impl SolidKernel for Recorded {
    fn boolean<'a>(
        &'a self,
        context: &'a dyn StageContext,
        operation: BooleanOperation,
        left: ArtefactRef<Mesh>,
        right: ArtefactRef<Mesh>,
    ) -> ComponentFuture<'a, ArtefactRef<Mesh>> {
        self.0.borrow_mut().push(operation);
        Manifold.boolean(context, operation, left, right)
    }
}

#[test]
fn marker_before_feature() {
    let kernel = Rc::new(Recorded(RefCell::default()));
    let compiler = compiler(limits(), Rc::clone(&kernel) as _);
    let memory = memory();
    let part = memory.store(&drilled()).unwrap();
    let held = Held::new(&memory, "bore");
    let mut compile = compiler.compile(&held, part);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    let before = memory.units.get();
    for _ in 0..3 {
        assert!(compile.as_mut().poll(&mut context).is_pending());
        assert!(
            kernel.0.borrow().is_empty(),
            "the kernel ran before the marker named the feature"
        );
        // Nor was the feature's own solid made.
        assert_eq!(memory.units.get(), before + 1);
    }
    held.release();
    let ended = compile.as_mut().poll(&mut context);
    assert!(matches!(ended, std::task::Poll::Ready(Ok(_))));
    assert_eq!(*kernel.0.borrow(), [BooleanOperation::Difference]);
    assert_eq!(memory.steps.borrow()[..2], ["base", "bore"]);
}
