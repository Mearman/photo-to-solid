//! The conformance fixture that every exact kernel passes through the shared trait (`A-146`), and an export of one part without an orchestrator.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use cad_ir::exact::{
    Beside, Description, ExactKernel, ExactSolid, ExactStage, Identity, KernelFuture, Operation,
    Tessellation,
};
use cad_ir::matching::{Face, Reach, file_tags};
use cad_ir::settings::CadLimits;
use cad_ir::surface::Surface;
use core_contracts::artefact::decode;
use core_contracts::names::{ExportFormat, ProvenanceTag};
use core_contracts::schema::{
    BuildSettings, CalibrationResult, Export, ExportSidecar, GateVerdict, ParametricRepresentation,
    PrintabilityReport, ProvenanceRegion, ProvenanceTags,
};
use core_contracts::stage::{ExportInput, ExportStage, PartExport, StageContext, StageError};
use serde::{Deserialize, Serialize};
use solid_engine::components::RayCastAnalyser;
use solid_engine::settings::SolidLimits;
use solid_testkit::context::Memory;

use crate::checks::memory;
use crate::parts::known;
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
    /// What the kernel stated about itself.
    pub identity: Rc<RefCell<Option<Identity>>>,
}

impl Observed {
    /// Watches a kernel.
    #[must_use]
    pub fn new(kernel: Rc<dyn ExactKernel>) -> Rc<Self> {
        Rc::new(Self {
            kernel,
            calls: Rc::default(),
            last: Rc::default(),
            identity: Rc::default(),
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
            self.identity.replace(Some(identity.clone()));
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
    let missing = || "the export has no verdict or no report".to_owned();
    Ok(Ok(Exported {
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
    for (from, faces) in [("solid", &last.faces), ("file", &read)] {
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
            let low = faces
                .iter()
                .map(|face| face.bounds[0][axis])
                .fold(f64::MAX, f64::min);
            let high = faces
                .iter()
                .map(|face| face.bounds[1][axis])
                .fold(f64::MIN, f64::max);
            ensure((high - low - right).abs() <= 1e-5 * right, || {
                format!(
                    "{name}: the {from} is {} long where {right} is right",
                    high - low
                )
            })?;
        }
    }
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
