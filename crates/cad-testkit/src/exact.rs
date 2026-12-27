//! The conformance fixture that every exact kernel passes through the shared trait (`A-146`), and an export of one part without an orchestrator.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, poll_fn};
use std::rc::Rc;

use cad_ir::exact::{
    Beside, Description, ExactKernel, ExactSolid, ExactStage, Identity, KernelFuture, Operation,
    Tessellation, welded,
};
use cad_ir::matching::{Face, Reach, file_tags};
use cad_ir::settings::CadLimits;
use cad_ir::surface::Surface;
use core_contracts::artefact::decode;
use core_contracts::names::{ExportFormat, ProvenanceTag, Verdict};
use core_contracts::schema::{
    BooleanOperation, BuildSettings, CalibrationResult, ExactKernelRecord, Export, ExportSidecar,
    Feature, FeatureOperation, GateVerdict, ParametricRepresentation, PrintabilityReport,
    ProvenanceRegion, ProvenanceTags,
};
use core_contracts::stage::{ExportInput, ExportStage, PartExport, StageContext, StageError};
use serde::{Deserialize, Serialize};
use solid_engine::components::RayCastAnalyser;
use solid_engine::mesh::Mesh;
use solid_engine::settings::SolidLimits;
use solid_testkit::checks::{hopeless, judged, told};
use solid_testkit::context::Memory;

use crate::checks::memory;
use crate::held::Held;
use crate::kernel::BLOCK;
use crate::parts::{block, circle, extrusion, feature, known, level, part, rectangle, rim};
use crate::{Checked, ensure};

/// One case of the fixture.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Case {
    /// Its name.
    pub name: String,
    /// The stored form of the part.
    pub part: serde_json::Value,
    /// The volume.
    pub volume: f64,
    /// The extents along the three axes.
    pub extents: [f64; 3],
    /// How many faces lie on each kind of surface.
    pub surfaces: BTreeMap<String, usize>,
}

/// The text of the fixture, from the parts of known measures.
///
/// # Errors
/// Returns the part that cannot be stored.
pub fn cases() -> Checked<String> {
    let cases = known().into_iter().map(|known| {
        let part =
            core_contracts::artefact::encode(&known.part).map_err(|error| error.to_string())?;
        let surfaces = known.surfaces.iter();
        Ok(Case {
            name: known.name.to_owned(),
            part: serde_json::from_slice(&part).map_err(|error| error.to_string())?,
            volume: known.volume,
            extents: known.extents,
            surfaces: surfaces
                .map(|(kind, count)| ((*kind).to_owned(), *count))
                .collect(),
        })
    });
    let cases = cases.collect::<Checked<Vec<_>>>()?;
    serde_json::to_string_pretty(&cases).map_err(|error| error.to_string())
}

/// A kernel with a list of what it was asked and what it last said of its solid.
pub struct Observed {
    /// The kernel.
    pub kernel: Rc<dyn ExactKernel>,
    /// Every call, by name.
    pub calls: Rc<RefCell<Vec<&'static str>>>,
    /// The last description.
    pub last: Rc<RefCell<Option<Description>>>,
}

impl Observed {
    /// Watches a kernel.
    #[must_use]
    pub fn new(kernel: Rc<dyn ExactKernel>) -> Rc<Self> {
        Rc::new(Self {
            kernel,
            calls: Rc::default(),
            last: Rc::default(),
        })
    }
}

struct ObservedSolid<'a> {
    solid: Box<dyn ExactSolid + 'a>,
    calls: Rc<RefCell<Vec<&'static str>>>,
    last: Rc<RefCell<Option<Description>>>,
}

impl ExactKernel for Observed {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        self.calls.borrow_mut().push("open");
        Box::pin(async move {
            let (identity, solid) = self.kernel.open().await?;
            let solid: Box<dyn ExactSolid + '_> = Box::new(ObservedSolid {
                solid,
                calls: Rc::clone(&self.calls),
                last: Rc::clone(&self.last),
            });
            Ok((identity, solid))
        })
    }
}

impl ExactSolid for ObservedSolid<'_> {
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()> {
        self.calls.borrow_mut().push("apply");
        self.solid.apply(operation)
    }

    fn edges(&self) -> KernelFuture<'_, Vec<Beside>> {
        self.solid.edges()
    }

    fn describe(&self) -> KernelFuture<'_, Description> {
        Box::pin(async move {
            let description = self.solid.describe().await?;
            self.last.replace(Some(description.clone()));
            Ok(description)
        })
    }

    fn tessellate(&self, chord: f64, degrees: f64) -> KernelFuture<'_, Tessellation> {
        self.calls.borrow_mut().push("tessellate");
        self.solid.tessellate(chord, degrees)
    }

    fn write(&self) -> KernelFuture<'_, Vec<u8>> {
        self.calls.borrow_mut().push("write");
        self.solid.write()
    }

    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>> {
        self.solid.read(file)
    }
}

/// Everything that an exact export gives.
#[derive(Debug)]
pub struct Exported {
    /// The STEP file.
    pub file: Vec<u8>,
    /// Its sidecar.
    pub sidecar: ExportSidecar,
    /// The verdict on its tessellation.
    pub verdict: GateVerdict,
    /// Its printability report.
    pub report: PrintabilityReport,
    /// The kernel that made the file.
    pub kernel: ExactKernelRecord,
}

/// How a part is exported.
#[derive(Clone, Debug)]
pub struct Order {
    /// The declared faces that are `measured`.
    pub measured: Vec<u64>,
    /// The millimetres for each unit.
    pub scale: f64,
    /// How to build it, where the user has said so.
    pub settings: Option<BuildSettings>,
}

impl Default for Order {
    fn default() -> Self {
        Self {
            measured: Vec::new(),
            scale: 1.0,
            settings: None,
        }
    }
}

/// Exports one part through the shared stage. The outer error is a fault of the harness.
///
/// # Errors
/// Returns what could not be stored or read.
pub async fn export(
    kernel: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
    memory: &Memory,
    part: &ParametricRepresentation,
    order: &Order,
) -> Checked<Result<Exported, StageError>> {
    export_in(kernel, limits, memory, memory, part, order).await
}

/// As [`export`], with another context round the store.
///
/// # Errors
/// As for [`export`].
pub async fn export_in(
    kernel: Rc<dyn ExactKernel>,
    (cad, solid): (CadLimits, SolidLimits),
    memory: &Memory,
    context: &dyn StageContext,
    part: &ParametricRepresentation,
    order: &Order,
) -> Checked<Result<Exported, StageError>> {
    let stage = ExactStage {
        cad,
        solid,
        kernel,
        analyser: Rc::new(RayCastAnalyser { limits: solid }),
    };
    let part = memory.store(part)?;
    let regions = order.measured.iter().map(|first_face| ProvenanceRegion {
        first_face: *first_face,
        faces: 1,
        tag: ProvenanceTag::Measured,
    });
    let provenance = memory.store(&ProvenanceTags {
        solid: part.address(),
        regions: regions.collect(),
    })?;
    let calibration = memory.store(&CalibrationResult::Calibrated {
        millimetres_per_unit: order.scale,
        signals: Vec::new(),
        verdicts: Vec::new(),
    })?;
    let settings = match &order.settings {
        Some(settings) => Some(memory.store(settings)?),
        None => None,
    };
    let input = ExportInput::Part(PartExport {
        part,
        provenance,
        calibration,
        settings,
        format: ExportFormat::Step,
    });
    let output = match stage.run(context, &input).await {
        Ok(output) => output,
        Err(error) => return Ok(Err(error)),
    };
    let export: Export = memory.load(output.export)?;
    let missing = || "the export has no verdict, no report, or no kernel".to_owned();
    Ok(Ok(Exported {
        kernel: export.kernel.ok_or_else(missing)?,
        file: memory.bytes(export.file)?,
        sidecar: decode(&memory.bytes(export.sidecar)?).map_err(|error| error.to_string())?,
        verdict: memory.load(output.verdict.ok_or_else(missing)?)?,
        report: memory.load(output.report.ok_or_else(missing)?)?,
    }))
}

/// The kinds of the faces of a STEP file, as the kernel reads it back.
///
/// # Errors
/// Returns the kernel's refusal.
pub async fn faces(kernel: &dyn ExactKernel, file: &[u8]) -> Checked<Vec<Face>> {
    let (_, solid) = kernel.open().await.map_err(|error| error.to_string())?;
    solid.read(file).await.map_err(|error| error.to_string())
}

/// Holds the faces of a solid or of a file against the surfaces and the extents of a case.
fn measured(case: &Case, from: &str, faces: &[Face]) -> Checked {
    let name = &case.name;
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for face in faces {
        *kinds.entry(face.surface.kind().to_owned()).or_default() += 1;
    }
    ensure(kinds == case.surfaces, || {
        format!(
            "{name}: the {from} has {kinds:?} where {:?} is right",
            case.surfaces
        )
    })?;
    for (axis, right) in case.extents.iter().enumerate() {
        let low = faces.iter().map(|face| face.bounds[0][axis]);
        let high = faces.iter().map(|face| face.bounds[1][axis]);
        let long = high.fold(f64::MIN, f64::max) - low.fold(f64::MAX, f64::min);
        ensure((long - right).abs() <= 1e-5 * right, || {
            format!("{name}: the {from} is {long} long where {right} is right")
        })?;
    }
    Ok(())
}

/// Judges the STEP file that another kernel wrote for a case, by what `reader` reads in it and in its own file for that case. The outer error is a fault of the reader.
///
/// # Errors
/// Returns why the reader cannot build the case itself.
pub async fn judged_file(
    reader: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
    case: &Case,
    file: &[u8],
) -> Checked<Checked> {
    let own = self::case(Rc::clone(&reader), limits, case).await?;
    let own = faces(reader.as_ref(), &own.file).await?;
    let read = match faces(reader.as_ref(), file).await {
        Ok(read) => read,
        Err(error) => return Ok(Err(format!("{}: the file: {error}", case.name))),
    };
    if let Err(wrong) = measured(case, "file", &read) {
        return Ok(Err(wrong));
    }
    let area = |faces: &[Face]| faces.iter().map(|face| face.area).sum::<f64>();
    let (found, right) = (area(&read), area(&own));
    Ok(ensure((found - right).abs() <= 1e-5 * right, || {
        let name = &case.name;
        format!("{name}: the file has an area of {found} where {right} is right")
    }))
}

/// Runs one case of the fixture.
///
/// # Errors
/// Returns what the kernel gets wrong.
pub async fn case(
    kernel: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
    case: &Case,
) -> Checked<Exported> {
    let name = &case.name;
    let part = decode(case.part.to_string().as_bytes()).map_err(|error| error.to_string())?;
    let observed = Observed::new(kernel);
    let exported = export(
        Rc::clone(&observed) as _,
        limits,
        &memory(),
        &part,
        &Order::default(),
    )
    .await?;
    let exported = exported.map_err(|error| format!("{name}: {error}"))?;
    let last = observed
        .last
        .borrow()
        .clone()
        .ok_or("the kernel described nothing")?;
    // An exact solid has its measures but for rounding.
    ensure(
        (last.volume - case.volume).abs() <= 1e-6 * case.volume,
        || {
            format!(
                "{name}: a volume of {} where {} is right",
                last.volume, case.volume
            )
        },
    )?;
    let read = faces(observed.kernel.as_ref(), &exported.file).await?;
    measured(case, "solid", &last.faces)?;
    measured(case, "file", &read)?;
    ensure(exported.verdict.passed(), || {
        format!("{name}: {:?}", exported.verdict.defects)
    })?;
    Ok(exported)
}

/// Runs the whole fixture, which has to hold every operation and every kind of surface.
///
/// # Errors
/// Returns the first case that fails.
pub async fn conformance(
    kernel: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
    text: &str,
) -> Checked {
    let cases: Vec<Case> = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let stored: String = cases.iter().map(|case| case.part.to_string()).collect();
    for wanted in [
        "\"line\"",
        "\"arc\"",
        "\"circle\"",
        "\"extrusion\"",
        "\"revolution\"",
        "\"angle_degrees\":90.0",
        "\"angle_degrees\":360.0",
        "\"union\"",
        "\"difference\"",
        "\"intersection\"",
        "\"fillet\"",
        "\"chamfer\"",
    ] {
        ensure(stored.contains(wanted), || format!("no case has {wanted}"))?;
    }
    let kinds: BTreeSet<_> = cases
        .iter()
        .flat_map(|case| case.surfaces.keys().map(String::as_str))
        .collect();
    ensure(
        kinds
            .iter()
            .eq(&["cone", "cylinder", "plane", "sphere", "torus"]),
        || format!("the cases have only {kinds:?}"),
    )?;
    for one in &cases {
        case(Rc::clone(&kernel), limits, one).await?;
    }
    Ok(())
}

/// Checks which tag a face of a file gets that is like several faces of the solid, or like none.
///
/// # Errors
/// Returns the case that is judged wrongly.
pub fn ambiguous_faces() -> Checked {
    use ProvenanceTag::{Inferred, Measured};
    let face = |height: f64| Face {
        surface: Surface::Plane {
            point: [0.0, 0.0, height],
            normal: [0.0, 0.0, 1.0],
        },
        bounds: [[0.0, 0.0, height], [10.0, 10.0, height]],
        area: 100.0,
    };
    let reach = Reach {
        length: 1e-5,
        size: 17.0,
    };
    let cases = [
        (
            "one",
            vec![(face(0.0), Measured), (face(5.0), Inferred)],
            Measured,
        ),
        (
            "two alike",
            vec![(face(0.0), Measured), (face(0.0), Measured)],
            Measured,
        ),
        (
            "two apart",
            vec![(face(0.0), Measured), (face(0.0), Inferred)],
            Inferred,
        ),
        ("none", vec![(face(5.0), Measured)], Inferred),
    ];
    for (name, solid, right) in cases {
        let found = file_tags(&[face(0.0)], &solid, reach);
        ensure(found == [right], || {
            format!("a face that matches {name} is {found:?}")
        })?;
    }
    Ok(())
}

fn bore() -> Feature {
    let sketch = level(-1.0, circle([20.0, 15.0], 6.0), Vec::new());
    feature(
        "bore",
        extrusion(sketch, 12.0, BooleanOperation::Difference),
    )
}

/// A block with a bore and a rounded rim. Its declared faces are numbered feature by feature. No source that a browser compiles may hold the rim's name or its radius, which is a number that nothing else has.
#[must_use]
pub fn filleted() -> ParametricRepresentation {
    let edges = rim(BLOCK);
    part([
        block("base", BLOCK),
        bore(),
        feature(
            "PLANTED-MARKER",
            FeatureOperation::Fillet {
                edges,
                radius: 2.015625,
            },
        ),
    ])
}

/// Exports the filleted block, whose front a photo showed, and checks the tag of each face of its file.
///
/// # Errors
/// Returns the first face with a wrong tag.
pub async fn step_sidecar(
    kernel: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
) -> Checked<Exported> {
    let order = Order {
        measured: vec![1],
        ..Order::default()
    };
    let memory = memory();
    let made = export(Rc::clone(&kernel), limits, &memory, &filleted(), &order).await?;
    let made = made.map_err(|error| error.to_string())?;
    let read = faces(kernel.as_ref(), &made.file).await?;
    ensure(made.sidecar.facets == read.len() as u64, || {
        "the sidecar has not one tag for each face".to_owned()
    })?;
    let mut measured = 0;
    for (index, face) in read.iter().enumerate() {
        // Only what is left of the front is measured: the side faces, the back, the bore, and the blend are not.
        let top = face
            .bounds
            .iter()
            .all(|corner| (corner[2] - BLOCK[2]).abs() < 1e-6);
        let front = face.surface.kind() == "plane" && top;
        measured += usize::from(front);
        let mut runs = made.sidecar.regions.iter();
        let own =
            runs.find(|run| (run.first_face..run.first_face + run.faces).contains(&(index as u64)));
        let tagged = own.map(|run| run.tag);
        let right = if front {
            ProvenanceTag::Measured
        } else {
            ProvenanceTag::Inferred
        };
        ensure(tagged == Some(right), || format!("{tagged:?} on {face:?}"))?;
    }
    ensure(measured == 1, || format!("{measured} faces are measured"))?;
    ambiguous_faces()?;
    // The sidecar is bound to this file and no other.
    let mut other = made.file.clone();
    other[100] ^= 1;
    let file = made.sidecar.file;
    let own = memory.put(&made.file)? == file && memory.put(&other)? != file;
    ensure(own, || "the sidecar belongs to another file".to_owned())?;
    Ok(made)
}

/// Exports a part with known answers as given and turned, and holds the report and the file against them.
///
/// # Errors
/// Returns the first difference.
pub async fn exact_report(
    kernel: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
) -> Checked {
    let part = crate::parts::part([block("base", BLOCK), bore()]);
    let near = |what: &str, found: Option<f64>, right: f64| {
        let holds = found.is_some_and(|found| (found - right).abs() <= 0.01 * right);
        ensure(holds, || {
            format!("{what}: {found:?} where {right} is right")
        })
    };
    let quarter = std::f64::consts::FRAC_1_SQRT_2;
    let mut thresholds = limits.1.printer;
    thresholds.topple_min = 20.0;
    let turned = |rotation| {
        Some(BuildSettings {
            rotation,
            thresholds,
        })
    };
    // On its short side the bore overhangs, and the part stands on a narrow base.
    let standing = turned([quarter, 0.0, quarter, 0.0]);
    let cases = [
        (
            turned([1.0, 0.0, 0.0, 0.0]),
            [80.0, 60.0, 20.0],
            3.0_f64,
            Verdict::Pass,
        ),
        (standing, [20.0, 60.0, 80.0], 0.25, Verdict::Fail),
        (
            turned([1.0, 0.0, 0.0, 0.0]),
            [80.0, 60.0, 20.0],
            3.0,
            Verdict::Pass,
        ),
    ];
    let mut reports = Vec::new();
    for (settings, sides, slope, verdict) in cases {
        let order = Order {
            settings,
            scale: 2.0,
            ..Order::default()
        };
        let made = export(Rc::clone(&kernel), limits, &memory(), &part, &order).await?;
        let made = made.map_err(|error| error.to_string())?;
        let report = made.report;
        near("wall", report.wall_thickness.value, 18.0)?;
        near(
            "stability",
            report.stability.value,
            slope.atan().to_degrees(),
        )?;
        ensure(
            report.bodies.value == Some(1.0) && report.enclosed_voids == 0,
            || format!("{:?} bodies", report.bodies),
        )?;
        ensure(
            report.overhang.verdict == verdict && report.stability.verdict == verdict,
            || format!("{:?} and {:?}", report.overhang, report.stability),
        )?;
        // The file itself is turned and scaled too.
        let read = faces(kernel.as_ref(), &made.file).await?;
        for (axis, side) in sides.into_iter().enumerate() {
            let low = read.iter().map(|face| face.bounds[0][axis]);
            let high = read.iter().map(|face| face.bounds[1][axis]);
            let long = high.fold(f64::MIN, f64::max) - low.fold(f64::MAX, f64::min);
            near("extent", Some(long), side)?;
        }
        reports.push(report);
    }
    ensure(reports[0] == reports[2], || {
        "a repeat gives another report".to_owned()
    })
}

/// What a spoiled kernel says in the place of the truth.
#[derive(Clone)]
enum Spoil {
    Invalid,
    Tolerance,
    Mesh(Mesh),
}

struct SpoiledKernel(Rc<dyn ExactKernel>, Spoil);

struct SpoiledSolid<'a>(Box<dyn ExactSolid + 'a>, Spoil);

impl ExactKernel for SpoiledKernel {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        Box::pin(async move {
            let (identity, solid) = self.0.open().await?;
            let solid: Box<dyn ExactSolid + '_> = Box::new(SpoiledSolid(solid, self.1.clone()));
            Ok((identity, solid))
        })
    }
}

impl ExactSolid for SpoiledSolid<'_> {
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()> {
        self.0.apply(operation)
    }

    fn edges(&self) -> KernelFuture<'_, Vec<Beside>> {
        self.0.edges()
    }

    fn describe(&self) -> KernelFuture<'_, Description> {
        Box::pin(async move {
            let mut description = self.0.describe().await?;
            match self.1 {
                Spoil::Invalid => description.valid = false,
                Spoil::Tolerance => description.tolerance = 1.0,
                Spoil::Mesh(_) => {}
            }
            Ok(description)
        })
    }

    fn tessellate(&self, chord: f64, degrees: f64) -> KernelFuture<'_, Tessellation> {
        let Spoil::Mesh(mesh) = &self.1 else {
            return self.0.tessellate(chord, degrees);
        };
        Box::pin(std::future::ready(Ok(Tessellation {
            faces: vec![0; mesh.triangles.len()],
            positions: mesh.positions.clone(),
            triangles: mesh.triangles.clone(),
        })))
    }

    fn write(&self) -> KernelFuture<'_, Vec<u8>> {
        self.0.write()
    }

    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>> {
        self.0.read(file)
    }
}

/// Lets the kernel build a sound solid and fail each test of the gate in turn, in the exact solid or in its tessellation alone. No file may be written.
///
/// # Errors
/// Returns the first failure that does not block the export.
pub async fn exact_gate(kernel: Rc<dyn ExactKernel>, limits: (CadLimits, SolidLimits)) -> Checked {
    let mut cases = vec![
        (
            "an invalid solid".to_owned(),
            Spoil::Invalid,
            "valid shape".to_owned(),
        ),
        (
            "a wide tolerance".to_owned(),
            Spoil::Tolerance,
            "tolerance".to_owned(),
        ),
    ];
    let mut predicates = BTreeSet::new();
    for (name, predicate, _, mesh) in hopeless() {
        // Joining the faces along their edges heals a mesh whose only fault is that it has one point twice, as every kernel's triangles do.
        let pieces = Tessellation {
            faces: vec![0; mesh.triangles.len()],
            positions: mesh.positions.clone(),
            triangles: mesh.triangles.clone(),
        };
        let (joined, _) = welded(&pieces, limits.0.edge_min * mesh.diagonal() / 2.0);
        let placed = told(joined.placed([1.0, 0.0, 0.0, 0.0], 1.0))?;
        let (_, judgement) = judged(&placed, &limits.1)?;
        if judgement.defects.is_empty() {
            let points: BTreeSet<_> = mesh
                .positions
                .iter()
                .map(|point| point.map(f64::to_bits))
                .collect();
            ensure(points.len() < mesh.positions.len(), || {
                format!("{name}: joining the faces hides it from the gate")
            })?;
            continue;
        }
        predicates.insert(predicate);
        cases.push((name.to_owned(), Spoil::Mesh(mesh), "gate".to_owned()));
    }
    ensure(predicates.len() == 6, || {
        format!("only {predicates:?} are tried")
    })?;
    let part = crate::parts::part([block("base", BLOCK)]);
    for (name, spoil, words) in cases {
        let observed = Observed::new(Rc::new(SpoiledKernel(Rc::clone(&kernel), spoil)));
        let (memory, order) = (memory(), Order::default());
        let ended = export(Rc::clone(&observed) as _, limits, &memory, &part, &order).await?;
        let reason = match ended {
            Err(StageError::Diagnosed(diagnostic)) => diagnostic.reason,
            Err(error) => return Err(format!("{name}: {error}")),
            Ok(_) => return Err(format!("{name}: it is exported")),
        };
        ensure(reason.contains(&words), || format!("{name}: {reason}"))?;
        ensure(!observed.calls.borrow().contains(&"write"), || {
            format!("{name}: a file was written")
        })?;
    }
    // Two blocks that touch in one edge are what the kernel itself builds and no slicer could take.
    let beside = level(0.0, rectangle([40.0, 30.0], [40.0, 30.0]), Vec::new());
    let pinched = crate::parts::part([
        block("base", BLOCK),
        feature("beside", extrusion(beside, 10.0, BooleanOperation::Union)),
    ]);
    let (memory, order) = (memory(), Order::default());
    let ended = export(kernel, limits, &memory, &pinched, &order).await?;
    ensure(
        matches!(&ended, Err(StageError::Diagnosed(told)) if told.reason.contains("gate")),
        || format!("two blocks on one edge: {ended:?}"),
    )
}

/// Holds back the write that names the second feature, and watches what the kernel hears meanwhile.
///
/// # Errors
/// Returns what it heard too early.
pub async fn marker_before_feature(
    kernel: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
) -> Checked {
    let observed = Observed::new(kernel);
    let memory = memory();
    let held = Held::new(&memory, "bore");
    let (part, order) = (filleted(), Order::default());
    let kernel = Rc::clone(&observed) as _;
    let mut stage = Box::pin(export_in(kernel, limits, &memory, &held, &part, &order));
    let mut waits = 0;
    let mut early = None;
    let ended = poll_fn(|context| {
        let polled = stage.as_mut().poll(context);
        // After the release the kernel is waited for in the ordinary way, since a browser does nothing else while a task keeps waking itself.
        if polled.is_pending() && held.reached() && waits < 3 {
            let calls = observed.calls.borrow().clone();
            if calls != ["open", "apply"] {
                early = Some(calls);
            }
            waits += 1;
            if waits == 3 {
                held.release();
            }
            context.waker().wake_by_ref();
        }
        polled
    });
    let ended = ended.await?.map_err(|error| error.to_string());
    ensure(waits == 3, || {
        format!("the write was awaited {waits} times")
    })?;
    if let Some(calls) = early {
        return Err(format!(
            "before the marker named the bore the kernel heard {calls:?}"
        ));
    }
    ended?;
    let calls = observed.calls.borrow();
    ensure(
        calls.starts_with(&["open", "apply", "apply", "apply"]),
        || format!("{calls:?}"),
    )
}

/// Cancels an export while the kernel builds the second of three features. The stage has to see that before the next one, as it must where nothing can end the kernel from outside.
///
/// # Errors
/// Returns what the kernel heard after the cancellation.
pub async fn cancelled_between_features(
    kernel: Rc<dyn ExactKernel>,
    limits: (CadLimits, SolidLimits),
) -> Checked {
    let observed = Observed::new(kernel);
    let calls = Rc::clone(&observed.calls);
    let built = move || {
        calls
            .borrow()
            .iter()
            .filter(|call| **call == "apply")
            .count()
    };
    let memory = memory();
    let context = Held::cancelled_once(&memory, Box::new(move || built() == 2));
    let (part, order) = (crate::cases::bored(), Order::default());
    let kernel = Rc::clone(&observed) as _;
    let ended = export_in(kernel, limits, &memory, &context, &part, &order).await?;
    ensure(matches!(ended, Err(StageError::Cancelled)), || {
        format!(
            "a cancelled export ended with {:?}",
            ended.map(|_| "a file")
        )
    })?;
    let calls = observed.calls.borrow();
    ensure(*calls == ["open", "apply", "apply"], || {
        format!("the kernel heard {calls:?}")
    })
}
