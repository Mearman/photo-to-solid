//! Nothing but a judged and measured solid is ever exported.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::rc::Rc;

use artefact_store::digest::Sha256;
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, decode};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, Exporter, PrintabilityAnalyser, PrinterThresholds,
    contract_version,
};
use core_contracts::names::{ComponentKind, ExportFormat, JobState, StageKind, Verdict};
use core_contracts::schema::{
    BuildSettings, CalibrationResult, Diagnostic, Export, GatePredicate, GateVerdict, Mesh,
    PrintabilityReport, ProvenanceTags,
};
use core_contracts::stage::{SolidificationOutput, StageContext, StageError, StageOutput};
use orchestrator::supervisor::{Offer, Orchestrator, OwnedJob};
use runtime_testkit::fixture::{Order, anchor, own};
use runtime_testkit::memory_host::{LIMITS, MockHost, World};
use solid_engine::mesh::{Mesh as WorkingMesh, Solid};
use solid_engine::settings::SolidLimits;
use solid_testkit::Counter;
use solid_testkit::checks::{failed, judged};
use solid_testkit::given::{Fate, Part, Plan};
use solid_testkit::shapes::{both, cuboid, prism, refined, without};

const PRINTABLE: [ExportFormat; 2] = [ExportFormat::ThreeMf, ExportFormat::Stl];

fn limits() -> SolidLimits {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join("configs/limits.json")).unwrap();
    solid_testkit::limits(&text).unwrap()
}

/// A process with a job whose fourth stage works on the plan's mesh.
struct Bench {
    host: Rc<MockHost>,
    orchestrator: Orchestrator,
    owned: Box<OwnedJob>,
}

impl Bench {
    fn new(plan: &Rc<Plan>, format: ExportFormat) -> Self {
        let world = World::new();
        Self::on(&world, plan, format)
    }

    fn on(world: &World, plan: &Rc<Plan>, format: ExportFormat) -> Self {
        world.workshop.replace(plan.workshop());
        let weight = pollster::block_on(anchor(&Sha256, "mock/weight-1")).unwrap();
        let (host, orchestrator) = pollster::block_on(world.start(vec![weight])).unwrap();
        let owned = pollster::block_on(own(&orchestrator)).unwrap();
        let mut order = Order::new();
        order.format = format;
        pollster::block_on(order.submit(&orchestrator, &owned)).unwrap();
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

    fn bytes(&self, address: ContentAddress) -> Vec<u8> {
        let record = &self.owned.manifest().artefacts[&address];
        pollster::block_on(self.orchestrator.store().read(record)).unwrap()
    }

    fn read<T: Schema>(&self, reference: ArtefactRef<T>) -> T {
        decode(&self.bytes(reference.address())).unwrap()
    }

    fn solidified(&self) -> SolidificationOutput {
        match &self.owned.manifest().stages[&StageKind::Solidification].output {
            StageOutput::Solidification(output) => output.clone(),
            other => panic!("{other:?}"),
        }
    }

    /// The committed export, if there is one.
    fn exported(&self) -> Option<Export> {
        let manifest = self.owned.manifest();
        let record = manifest.stages.get(&StageKind::Export)?;
        match &record.output {
            StageOutput::Export(output) => Some(self.read(output.export)),
            other => panic!("{other:?}"),
        }
    }

    /// The coordinates and the faces of the solid that the gate judged.
    fn gated(&self) -> (Vec<[f64; 3]>, Vec<[u32; 3]>) {
        let mesh: Mesh = self.read(self.solidified().solid);
        let positions = self.bytes(mesh.positions.address);
        let triangles = self.bytes(mesh.triangles.address);
        let (numbers, _) = positions.as_chunks::<8>();
        let numbers: Vec<_> = numbers
            .iter()
            .map(|bytes| f64::from_le_bytes(*bytes))
            .collect();
        let (corners, _) = triangles.as_chunks::<4>();
        let corners: Vec<_> = corners
            .iter()
            .map(|bytes| u32::from_le_bytes(*bytes))
            .collect();
        (
            numbers.as_chunks::<3>().0.to_vec(),
            corners.as_chunks::<3>().0.to_vec(),
        )
    }

    /// The number of times that the fourth stage ran.
    fn solidifications(&self) -> usize {
        self.host.lines("solidify ").len()
    }
}

/// The corners of every facet, as an independent reader finds them in a file.
fn facets(format: ExportFormat, file: &[u8]) -> Vec<[[f64; 3]; 3]> {
    match format {
        ExportFormat::Stl => {
            let (records, rest) = file[84..].as_chunks::<50>();
            assert!(rest.is_empty());
            let number = |record: &[u8; 50], at: usize| {
                let start = 12 + at * 4;
                f64::from(f32::from_le_bytes(
                    record[start..start + 4].try_into().unwrap(),
                ))
            };
            let corner = |record: &[u8; 50], corner: usize| {
                [0, 1, 2].map(|axis| number(record, corner * 3 + axis))
            };
            records
                .iter()
                .map(|record| [0, 1, 2].map(|at| corner(record, at)))
                .collect()
        }
        ExportFormat::ThreeMf => {
            let mut archive = zip::ZipArchive::new(Cursor::new(file)).unwrap();
            let mut model = String::new();
            archive
                .by_name("3D/3dmodel.model")
                .unwrap()
                .read_to_string(&mut model)
                .unwrap();
            let values = |element: &str, names: [&str; 3]| -> Vec<[String; 3]> {
                let opening = format!("<{element} ");
                let elements = model.split(&opening).skip(1);
                let value = |text: &str, name: &str| {
                    let (_, rest) = text.split_once(&format!("{name}=\"")).unwrap();
                    rest.split_once('"').unwrap().0.to_owned()
                };
                elements
                    .map(|text| names.map(|name| value(text, name)))
                    .collect()
            };
            let vertices: Vec<[f64; 3]> = values("vertex", ["x", "y", "z"])
                .iter()
                .map(|point| [0, 1, 2].map(|axis| point[axis].parse().unwrap()))
                .collect();
            let triangles = values("triangle", ["v1", "v2", "v3"]);
            let corners = triangles
                .iter()
                .map(|face| [0, 1, 2].map(|at| vertices[face[at].parse::<usize>().unwrap()]));
            corners.collect()
        }
        ExportFormat::Step => panic!("no mesh format"),
    }
}

/// Checks that the exported file holds the judged coordinates bit for bit.
fn assert_stored(bench: &Bench, format: ExportFormat) {
    let export = bench.exported().unwrap();
    assert_eq!(export.format, format);
    let (positions, triangles) = bench.gated();
    let found = facets(format, &bench.bytes(export.file));
    assert_eq!(found.len(), triangles.len());
    for (face, corners) in triangles.iter().zip(&found) {
        let gated = face.map(|vertex| positions[vertex as usize].map(f64::to_bits));
        assert_eq!(
            corners.map(|corner| corner.map(f64::to_bits)),
            gated,
            "{format}"
        );
    }
    let verdict = bench.read(bench.solidified().verdict);
    assert!(verdict.passed(), "{:?}", verdict.defects);
}

/// A block whose measures no `f32` holds.
fn block() -> WorkingMesh {
    refined(&cuboid([0.1, 0.2, 0.3], [30.1, 10.7, 20.3]), 1)
}

/// A shape with little surface for its length, whose repair stays small enough for the chunks of the mock store.
fn rod() -> WorkingMesh {
    cuboid([0.1, 0.2, 0.3], [1.0, 1.0, 40.0])
}

/// A plate with a groove that is far narrower than what `f32` tells apart at its place.
fn grooved(width: f64) -> WorkingMesh {
    let at = 1_000.000_01;
    let outline = [
        [0.0, 0.0],
        [2000.0, 0.0],
        [2000.0, 100.0],
        [at + width, 100.0],
        [at + width, 60.0],
        [at, 60.0],
        [at, 100.0],
        [0.0, 100.0],
    ];
    prism(&outline, 0.0, 100.0)
}

#[test]
fn stored_coordinates() {
    for format in PRINTABLE {
        let plan = Plan::new(limits(), block());
        let bench = Bench::new(&plan, format);
        assert_eq!(
            bench.run(),
            JobState::Completed,
            "{:?}",
            bench.owned.manifest()
        );
        assert_stored(&bench, format);
        let first = bench.solidified().solid;

        // Another format, and then another orientation, each need a judgement of their own.
        let other = PRINTABLE[usize::from(format == PRINTABLE[0])];
        assert_eq!(bench.solidifications(), 1);
        assert_eq!(bench.export(other), JobState::Completed);
        assert_eq!(bench.solidifications(), 2);
        assert_stored(&bench, other);

        let quarter = std::f64::consts::FRAC_1_SQRT_2;
        let settings = BuildSettings {
            rotation: [quarter, quarter, 0.0, 0.0],
            thresholds: limits().printer,
        };
        let set = bench.orchestrator.set_build(&bench.owned, Some(&settings));
        bench.host.drive(set).unwrap().unwrap();
        assert_eq!(bench.export(other), JobState::Completed);
        assert_eq!(bench.solidifications(), 3);
        assert_stored(&bench, other);
        assert_ne!(bench.solidified().solid, first);
        let (positions, _) = bench.gated();
        let extent = |axis: usize| {
            positions
                .iter()
                .map(|point| point[axis])
                .fold(0.0, f64::max)
        };
        for (axis, side) in [30.1, 20.3, 10.7].into_iter().enumerate() {
            assert!(
                (extent(axis) - side).abs() < 1e-5,
                "axis {axis}: {}",
                extent(axis)
            );
        }
        for axis in 0..3 {
            let least = positions
                .iter()
                .map(|point| point[axis])
                .fold(f64::MAX, f64::min);
            assert_eq!(least, 0.0, "axis {axis}");
        }
    }

    // In working precision the groove is open and wide enough for the gate. Rounded, its walls fall together.
    let mesh = grooved(2e-5);
    assert!(mesh.volume() > 0.0);
    let gap = mesh.positions[3][0] - mesh.positions[6][0];
    assert!(gap > 0.0);
    let solid = Solid::round(&mesh, &Counter::new()).unwrap();
    let walls = [3, 6].map(|vertex| {
        let wanted = mesh.positions[vertex].map(|part| part as f32);
        solid
            .positions()
            .iter()
            .find(|point| **point == wanted)
            .unwrap()[0]
    });
    assert_eq!(
        walls[0], walls[1],
        "the fixture stays open when it is rounded"
    );
    let (_, refused) = judged(&mesh, &limits()).unwrap();
    assert!(!refused.defects.is_empty());
    for format in PRINTABLE {
        let plan = Plan::new(limits(), mesh.clone());
        let bench = Bench::new(&plan, format);
        bench.run();
        assert_eq!(bench.host.lines("step repair").len(), 1);
        match bench.exported() {
            Some(_) => assert_stored(&bench, format),
            None => assert!(!bench.read(bench.solidified().verdict).passed()),
        }
    }
}

#[test]
fn check_dies_or_hangs() {
    let heartbeat = LIMITS.heartbeat;
    for step in ["rounding", "gate", "repair", "analysis"] {
        for fate in [Fate::Dies, Fate::Hangs] {
            // An open box has to be repaired, so the stage takes every step.
            let mesh = without(&rod(), |face| face == 0);
            let plan = Plan::new(limits(), mesh);
            plan.fate.replace(Some((step, fate)));
            let bench = Bench::new(&plan, ExportFormat::ThreeMf);
            let state = bench.run();
            assert!(plan.fate.borrow().is_none(), "{step} was never reached");
            let tiers = bench.host.lines("solidify ");
            match fate {
                Fate::Dies => {
                    // Row 10: once more, one memory tier lower.
                    let expected = ["solidify balanced 3mf", "solidify reduced 3mf"];
                    assert_eq!(tiers, expected, "{step}");
                    assert_eq!(state, JobState::Completed, "{step}");
                    assert_stored(&bench, ExportFormat::ThreeMf);
                }
                Fate::Hangs => {
                    // Row 4: the job ends, and says so.
                    assert_eq!(state, JobState::TimedOut, "{step}");
                    assert_eq!(tiers.len(), 1, "{step}");
                    assert!(bench.host.waited() >= heartbeat);
                    assert!(bench.exported().is_none(), "{step}");
                    let manifest = bench.owned.manifest();
                    assert!(!manifest.stages.contains_key(&StageKind::Solidification));
                }
            }
            let launches = bench.host.lines("launch export").len();
            assert_eq!(launches, usize::from(fate == Fate::Dies), "{step}");
        }
    }
}

/// An exporter that asks nothing and notes what it is given.
struct Permissive(RefCell<Vec<(ArtefactRef<Mesh>, GateVerdict)>>);

impl Component for Permissive {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "permissive".to_owned(),
            contract: contract_version(ComponentKind::Exporter),
        }
    }
}

impl Exporter for Permissive {
    fn formats(&self) -> &[ExportFormat] {
        &PRINTABLE
    }

    fn export<'a>(
        &'a self,
        context: &'a dyn StageContext,
        format: ExportFormat,
        solid: ArtefactRef<Mesh>,
        verdict: ArtefactRef<GateVerdict>,
        _: ArtefactRef<ProvenanceTags>,
    ) -> ComponentFuture<'a, ArtefactRef<Export>> {
        Box::pin(async move {
            let verdict = core_contracts::stage::read_artefact(context, verdict).await?;
            self.0.borrow_mut().push((solid, verdict));
            let mut writer = context.create().await?;
            writer.append(b"anything").await?;
            let file = writer.finish().await?;
            let export = Export {
                format,
                file,
                sidecar: file,
                kernel: None,
            };
            core_contracts::stage::write_artefact(context, &export).await
        })
    }
}

/// A rod with a fin so thin that no repair can keep it, and with a hole, so that it needs one.
fn unrepairable() -> WorkingMesh {
    let fin = cuboid([0.4, 1.0, 10.0], [0.01, 2.0, 2.0]);
    both(&without(&rod(), |face| face == 0), &fin)
}

#[test]
fn exporter_cannot_bypass() {
    for format in PRINTABLE {
        let exporter = Rc::new(Permissive(RefCell::default()));
        let plan = Plan::new(limits(), unrepairable());
        plan.exporter.replace(Some(exporter.clone()));
        let bench = Bench::new(&plan, format);
        bench.run();
        let verdict = bench.read(bench.solidified().verdict);
        let named: Vec<_> = verdict
            .defects
            .iter()
            .map(|defect| defect.predicate)
            .collect();
        assert!(
            named.contains(&GatePredicate::SurfaceKept),
            "{:?}",
            verdict.defects
        );
        assert!(exporter.0.borrow().is_empty());
        assert!(bench.exported().is_none());
        assert!(
            bench
                .owned
                .last_failure()
                .unwrap()
                .reason
                .contains("did not pass its gate")
        );
        let offers = pollster::block_on(bench.orchestrator.offers(&bench.owned)).unwrap();
        assert!(!offers.contains(&Offer::PrintableExport), "{offers:?}");
        // Asking again does not wear the gate down.
        bench.export(format);
        assert!(exporter.0.borrow().is_empty());

        let plan = Plan::new(limits(), block());
        plan.exporter.replace(Some(exporter.clone()));
        let bench = Bench::new(&plan, format);
        assert_eq!(bench.run(), JobState::Completed);
        let given = exporter.0.borrow();
        let [(solid, verdict)] = given.as_slice() else {
            panic!("{given:?}");
        };
        assert_eq!(*solid, bench.solidified().solid);
        assert!(verdict.passed() && verdict.solid == *solid);
        assert!(bench.exported().is_some());
    }
    let (_, sound) = judged(&unrepairable(), &limits()).unwrap();
    assert!(failed(&sound).contains(&GatePredicate::Watertight));
}

/// An analyser that cannot measure.
struct NoReport;

impl Component for NoReport {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "no-report".to_owned(),
            contract: contract_version(ComponentKind::PrintabilityAnalyser),
        }
    }
}

impl PrintabilityAnalyser for NoReport {
    fn analyse<'a>(
        &'a self,
        _: &'a dyn StageContext,
        _: ArtefactRef<Mesh>,
        _: ArtefactRef<CalibrationResult>,
        _: PrinterThresholds,
    ) -> ComponentFuture<'a, ArtefactRef<PrintabilityReport>> {
        Box::pin(async {
            Err(StageError::Diagnosed(Diagnostic {
                stage: StageKind::Solidification,
                reason: "the analyser gives no report".to_owned(),
                subject: None,
            }))
        })
    }
}

#[test]
fn report_required() {
    for format in PRINTABLE {
        let plan = Plan::new(limits(), block());
        plan.analyser.replace(Some(Rc::new(NoReport)));
        let bench = Bench::new(&plan, format);
        assert_eq!(bench.run(), JobState::Failed);
        assert!(bench.exported().is_none());
        let failure = bench.owned.manifest().diagnostic.unwrap();
        assert_eq!(failure.reason, "the analyser gives no report");

        for (part, name) in [
            (Part::Verdict, "gate verdict"),
            (Part::Report, "printability report"),
            (Part::Provenance, "provenance"),
        ] {
            let plan = Plan::new(limits(), block());
            plan.stray.set(Some(part));
            let bench = Bench::new(&plan, format);
            bench.run();
            assert!(bench.exported().is_none(), "{part:?}");
            assert!(bench.host.lines("launch export").is_empty(), "{part:?}");
            let reason = bench.owned.last_failure().unwrap().reason;
            assert_eq!(reason, format!("the {name} describes another solid"));
        }

        // Thresholds belong to the report, so new ones make a new report before the export.
        let bench = Bench::new(&Plan::new(limits(), block()), format);
        assert_eq!(bench.run(), JobState::Completed);
        let bodies = |bench: &Bench| {
            let report = bench.read(bench.solidified().report);
            (
                report.stability.verdict,
                report.solid == bench.solidified().solid,
            )
        };
        assert_eq!(bodies(&bench), (Verdict::Pass, true));
        let mut settings = BuildSettings {
            rotation: [1.0, 0.0, 0.0, 0.0],
            thresholds: limits().printer,
        };
        settings.thresholds.topple_min = 80.0;
        let set = bench.orchestrator.set_build(&bench.owned, Some(&settings));
        bench.host.drive(set).unwrap().unwrap();
        assert_eq!(bench.export(format), JobState::Completed);
        assert_eq!(bench.solidifications(), 2);
        assert_eq!(bodies(&bench), (Verdict::Fail, true));
        // The same thresholds again need no new run.
        assert_eq!(bench.export(format), JobState::Completed);
        assert_eq!(bench.solidifications(), 2);
    }
}
