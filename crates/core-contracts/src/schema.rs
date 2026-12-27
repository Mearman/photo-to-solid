//! The versioned schemas of the artefacts that stages exchange.
//!
//! Bulk numbers live in raw arrays of their own that a schema names by address ([`ArrayRef`]), so an envelope stays small whatever the size of the object.

use serde::{Deserialize, Serialize};

use crate::artefact::{ArtefactRef, ContentAddress, Schema};
use crate::choices::{Placement, RouteReport, UserChoices};
use crate::names::{
    CalibrationStatus, ElementType, ExportFormat, Notice, ProvenanceTag, SignalType, StageKind,
    Verdict,
};
use crate::version::ContractVersion;

/// Declares the schemas with their stable names, and the closed list of them.
macro_rules! schemas {
    ($($name:ident = $text:literal,)+) => {
        $(impl Schema for $name {
            const NAME: &'static str = $text;
            const VERSION: ContractVersion = ContractVersion::new(1, 0);
        })+

        /// The name and written version of every schema.
        pub const ALL: &[(&str, ContractVersion)] = &[$(($text, $name::VERSION),)+];
    };
}

schemas! {
    RawInput = "raw-input",
    RejectedInput = "rejected-input",
    ClickPrompts = "click-prompts",
    Mask = "mask",
    CalibrationSignal = "calibration-signal",
    CalibrationResult = "calibration-result",
    CameraPoses = "camera-poses",
    DepthPrior = "depth-prior",
    NormalMap = "normal-map",
    SignedDistanceField = "signed-distance-field",
    OccupancyField = "occupancy-field",
    Mesh = "mesh",
    ParametricRepresentation = "parametric-representation",
    GateVerdict = "topological-gate-verdict",
    PrintabilityReport = "printability-report",
    CompileReport = "compile-report",
    Diagnostic = "diagnostic",
    ProvenanceTags = "provenance-tags",
    Export = "export",
    BuildSettings = "build-settings",
    ExportSidecar = "export-sidecar",
    UserChoices = "user-choices",
    Placement = "placement",
    RouteReport = "route-report",
}

/// A dense little-endian array stored as an artefact of its own, in row-major order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrayRef {
    /// Where the elements are stored.
    pub address: ContentAddress,
    /// The type of each element.
    pub element: ElementType,
    /// The length along each axis, outermost first.
    pub shape: Vec<u64>,
}

/// An accepted input image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawInput {
    /// The encoded bytes, as the user supplied them.
    pub image: ContentAddress,
    /// The name under which the user supplied it, for display only.
    pub display_name: String,
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The focal length in pixels, where metadata gives one.
    #[serde(default)]
    pub focal_length_px: Option<f64>,
    /// The distance to the subject in metres, where metadata gives one.
    #[serde(default)]
    pub subject_distance_m: Option<f64>,
}

impl RawInput {
    /// The mark that ingestion gives the image: only one whose metadata gives both a focal length and a distance is `calibrated` (`A-046`). It decides nothing about the job (`A-049`).
    #[must_use]
    pub const fn mark(&self) -> CalibrationStatus {
        match (self.focal_length_px, self.subject_distance_m) {
            (Some(_), Some(_)) => CalibrationStatus::Calibrated,
            _ => CalibrationStatus::Uncalibrated,
        }
    }
}

/// An input that ingestion refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedInput {
    /// The digest of the submitted bytes.
    pub image: ContentAddress,
    /// The name under which the user supplied it, for display only.
    pub display_name: String,
    /// Why it was refused.
    pub reason: String,
}

/// The object's silhouette in one image.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mask {
    /// The masked image.
    pub image: ContentAddress,
    /// One `u8` for each pixel, height by width: zero outside the object and 255 inside it.
    pub coverage: ArrayRef,
}

/// A point in one image, in pixels, with the centre of the first pixel at (0.5, 0.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImagePoint {
    /// The image.
    pub image: ContentAddress,
    /// The position from the left and from the top.
    pub position: [f64; 2],
}

/// A click that says whether a point belongs to the object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Click {
    /// Where the user clicked.
    pub point: ImagePoint,
    /// Whether the point is on the object.
    pub foreground: bool,
}

/// Every click that the user has made, on any image of the job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClickPrompts {
    /// The clicks in the order in which they were made.
    pub clicks: Vec<Click>,
}

/// The view of the reconstructed object in which the user picked points on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickView {
    /// The rotation from the reconstruction frame to the view, row by row.
    pub rotation: [[f64; 3]; 3],
    /// The translation from the reconstruction frame to the view.
    pub translation: [f64; 3],
    /// The focal length in pixels.
    pub focal_length_px: f64,
}

/// Where the two endpoints of a measurement were marked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeasurementEndpoints {
    /// Each endpoint marked in two posed views, which triangulate it.
    PosedViews([[ImagePoint; 2]; 2]),
    /// Each endpoint picked on the reconstructed object.
    Object {
        /// The endpoints in the reconstruction frame.
        points: [[f64; 3]; 2],
        /// The view in which both were picked, which decides how exact they are.
        view: PickView,
    },
}

/// What a calibration signal states.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignalReading {
    /// A length that the user entered.
    Measurement {
        /// The length in millimetres.
        millimetres: f64,
        /// What it was measured between.
        endpoints: MeasurementEndpoints,
    },
    /// A detected printed target.
    Target {
        /// The marker family.
        family: String,
        /// The marker's identifier within the family.
        identifier: u32,
        /// The declared side length in millimetres.
        side_millimetres: f64,
        /// The four outer corners of the black border, clockwise from the one at the top left of the upright marker.
        corners: [ImagePoint; 4],
        /// The difference between the mean brightness of its white and of its black cells, divided by their sum.
        contrast: f64,
        /// The most by which one of its edges bows in the image, in pixels, which shows a lens that distorts.
        bow_px: f64,
    },
    /// A depth prior whose own scale is offered as the signal.
    Depth {
        /// The prior.
        prior: ArtefactRef<DepthPrior>,
    },
}

/// One explicit scale signal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationSignal {
    /// The signal's value.
    pub reading: SignalReading,
}

impl CalibrationSignal {
    /// The kind of signal that the reading is.
    #[must_use]
    pub const fn signal_type(&self) -> SignalType {
        match self.reading {
            SignalReading::Measurement { .. } => SignalType::UserMeasurement,
            SignalReading::Target { .. } => SignalType::PrintedTarget,
            SignalReading::Depth { .. } => SignalType::NativeDepthPrior,
        }
    }
}

/// What calibration decided about one signal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignalDecision {
    /// The signal sets scale.
    Accepted {
        /// Millimetres for one unit of the reconstruction frame, by this signal alone.
        millimetres_per_unit: f64,
    },
    /// A signal that cannot be judged before the object is reconstructed, such as a measurement, of which nobody can tell yet how much of the object it spans (`A-091`). Printable and exact exports stay blocked until it is judged again.
    Provisional {
        /// Millimetres for one unit of the reconstruction frame, by this signal alone, where it already gives one.
        millimetres_per_unit: Option<f64>,
    },
    /// The signal sets no scale.
    Refused {
        /// What is wrong with it, and what the user can do instead.
        reason: String,
    },
}

/// One signal with what calibration decided about it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignalVerdict {
    /// The signal.
    pub signal: ArtefactRef<CalibrationSignal>,
    /// The decision.
    pub decision: SignalDecision,
}

/// The scale that calibration established.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum CalibrationResult {
    /// At least one signal was accepted.
    Calibrated {
        /// Millimetres for one unit of the reconstruction frame.
        millimetres_per_unit: f64,
        /// Every accepted signal.
        signals: Vec<ArtefactRef<CalibrationSignal>>,
        /// What was decided about each signal, the refused ones among them.
        #[serde(default)]
        verdicts: Vec<SignalVerdict>,
    },
    /// Two signals disagree, and the user has to say which is right (`A-036`).
    Conflicting {
        /// What was decided about each signal.
        verdicts: Vec<SignalVerdict>,
        /// Each pair that disagrees, by the places of both in `verdicts`.
        pairs: Vec<[u32; 2]>,
    },
    /// No signal was accepted, and each was refused or is provisional.
    Unsettled {
        /// What was decided about each signal.
        verdicts: Vec<SignalVerdict>,
    },
    /// There was no signal.
    Uncalibrated,
}

impl CalibrationResult {
    /// The status that the result gives its job (`A-049`).
    #[must_use]
    pub fn status(&self) -> CalibrationStatus {
        match self {
            Self::Calibrated { .. } => CalibrationStatus::Calibrated,
            Self::Conflicting { verdicts, .. } if any_accepted(verdicts) => {
                CalibrationStatus::Calibrated
            }
            Self::Conflicting { .. } | Self::Unsettled { .. } | Self::Uncalibrated => {
                CalibrationStatus::Uncalibrated
            }
        }
    }
}

impl CalibrationResult {
    /// The same result with further signals that were refused beforehand.
    #[must_use]
    pub fn with(self, refused: Vec<SignalVerdict>) -> Self {
        let joined = |mut verdicts: Vec<SignalVerdict>| {
            verdicts.extend(refused.iter().cloned());
            verdicts
        };
        match self {
            Self::Calibrated {
                millimetres_per_unit,
                signals,
                verdicts,
            } => Self::Calibrated {
                millimetres_per_unit,
                signals,
                verdicts: joined(verdicts),
            },
            Self::Conflicting { verdicts, pairs } => Self::Conflicting {
                verdicts: joined(verdicts),
                pairs,
            },
            Self::Unsettled { verdicts } => Self::Unsettled {
                verdicts: joined(verdicts),
            },
            Self::Uncalibrated => Self::Unsettled {
                verdicts: joined(Vec::new()),
            },
        }
    }

    /// What was decided about each signal.
    #[must_use]
    pub fn verdicts(&self) -> &[SignalVerdict] {
        match self {
            Self::Calibrated { verdicts, .. }
            | Self::Conflicting { verdicts, .. }
            | Self::Unsettled { verdicts } => verdicts,
            Self::Uncalibrated => &[],
        }
    }

    /// Millimetres for one unit of the reconstruction frame, or `None` where no one scale is established: without an accepted signal, and while two disagree.
    #[must_use]
    pub const fn scale(&self) -> Option<f64> {
        match self {
            Self::Calibrated {
                millimetres_per_unit,
                ..
            } => Some(*millimetres_per_unit),
            Self::Conflicting { .. } | Self::Unsettled { .. } | Self::Uncalibrated => None,
        }
    }

    /// Whether the job may be exported in millimetres: a signal is accepted, no two disagree, and none waits for the object (`A-036`, `A-050`, `A-091`).
    #[must_use]
    pub fn is_settled(&self) -> bool {
        let Self::Calibrated { verdicts, .. } = self else {
            return false;
        };
        let mut decisions = verdicts.iter().map(|verdict| &verdict.decision);
        !decisions.any(|decision| matches!(decision, SignalDecision::Provisional { .. }))
    }
}

fn any_accepted(verdicts: &[SignalVerdict]) -> bool {
    let mut decisions = verdicts.iter().map(|verdict| &verdict.decision);
    decisions.any(|decision| matches!(decision, SignalDecision::Accepted { .. }))
}

/// The pose and intrinsics of one view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraPose {
    /// The image.
    pub image: ContentAddress,
    /// The rotation from the reconstruction frame to the camera, row by row.
    pub rotation: [[f64; 3]; 3],
    /// The translation from the reconstruction frame to the camera.
    pub translation: [f64; 3],
    /// The focal length in pixels.
    pub focal_length_px: f64,
    /// The principal point in pixels.
    pub principal_point: [f64; 2],
    /// The mean reprojection error in pixels, where features were matched.
    #[serde(default)]
    pub reprojection_error_px: Option<f64>,
}

/// The poses of the registered views.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraPoses {
    /// One entry for each registered view.
    pub views: Vec<CameraPose>,
    /// The accepted views that could not be registered.
    #[serde(default)]
    pub unregistered: Vec<ContentAddress>,
}

/// Depth and, where the sensor gives one, a pose for one view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DepthPrior {
    /// The image that the readings belong to.
    pub image: ContentAddress,
    /// The sensor model that the operating system names.
    pub sensor_model: String,
    /// One `f32` in metres for each reading, height by width. Zero marks an unmeasured one.
    pub depth: ArrayRef,
    /// The focal length of the depth image in pixels.
    pub focal_length_px: f64,
    /// The camera pose that the sensor reports, up to drift.
    #[serde(default)]
    pub pose: Option<CameraPose>,
}

/// Surface normals in one image, as an orthographic camera sees them (`A-140`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalMap {
    /// The image whose viewpoint the normals share.
    pub image: ContentAddress,
    /// Three `f32` for each pixel, height by width by three, in the camera's frame: to the right, down, and into the scene, so a visible surface has a negative third part. Three zeros mark a pixel without a surface.
    pub normals: ArrayRef,
}

/// Where the samples of a field lie.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    /// The position of the first sample in the reconstruction frame.
    pub origin: [f64; 3],
    /// The distance between neighbouring samples along every axis.
    pub spacing: f64,
}

/// A closed field of signed distances, negative inside the solid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignedDistanceField {
    /// Where the samples lie.
    pub grid: Grid,
    /// One `f32` for each sample, by the third, second, and first axis.
    pub distances: ArrayRef,
}

/// A closed field of occupancies from zero outside the solid to one inside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OccupancyField {
    /// Where the samples lie.
    pub grid: Grid,
    /// One `f32` for each sample, by the third, second, and first axis.
    pub occupancies: ArrayRef,
}

/// A triangle mesh whose corners run anticlockwise when seen from outside. One that the fourth stage gives has coordinates that `f32` holds exactly, in millimetres on a calibrated job, with its lowest point on the plate at zero of the third axis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mesh {
    /// Three `f64` for each vertex.
    pub positions: ArrayRef,
    /// Three `u32` for each triangle.
    pub triangles: ArrayRef,
}

/// One curve of a sketch profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SketchCurve {
    /// A straight line from the end of the previous curve.
    Line {
        /// The end point.
        to: [f64; 2],
    },
    /// A circular arc from the end of the previous curve.
    Arc {
        /// A point that the arc passes through.
        through: [f64; 2],
        /// The end point.
        to: [f64; 2],
    },
}

/// One closed loop of a sketch profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SketchLoop {
    /// Connected curves that end where they start.
    Path {
        /// Where the first curve starts and the last one ends.
        start: [f64; 2],
        /// The curves in order.
        curves: Vec<SketchCurve>,
    },
    /// A full circle.
    Circle {
        /// The centre.
        centre: [f64; 2],
        /// The radius.
        radius: f64,
    },
}

/// A planar profile with holes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sketch {
    /// The origin of the sketch plane.
    pub origin: [f64; 3],
    /// The direction of the sketch's first axis.
    pub x_axis: [f64; 3],
    /// The direction in which the plane faces.
    pub normal: [f64; 3],
    /// The outer loop.
    pub outer: SketchLoop,
    /// The loops that are cut out of it.
    #[serde(default)]
    pub inner: Vec<SketchLoop>,
}

/// How a feature's solid joins the part so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BooleanOperation {
    /// Add it.
    Union,
    /// Cut it away.
    Difference,
    /// Keep only what both share.
    Intersection,
}

/// One operation of a parametric part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case")]
pub enum FeatureOperation {
    /// Sweep a profile along its normal.
    Extrusion {
        /// The profile.
        sketch: Sketch,
        /// The distance along the normal.
        depth: f64,
        /// How the result joins the part.
        boolean: BooleanOperation,
    },
    /// Sweep a profile round an axis in its plane.
    Revolution {
        /// The profile.
        sketch: Sketch,
        /// A point on the axis, in sketch coordinates.
        axis_origin: [f64; 2],
        /// The direction of the axis, in sketch coordinates.
        axis_direction: [f64; 2],
        /// The angle of the sweep.
        angle_degrees: f64,
        /// How the result joins the part.
        boolean: BooleanOperation,
    },
    /// Round the edges nearest to the given points.
    Fillet {
        /// A point on each edge.
        edges: Vec<[f64; 3]>,
        /// The radius.
        radius: f64,
    },
    /// Bevel the edges nearest to the given points.
    Chamfer {
        /// A point on each edge.
        edges: Vec<[f64; 3]>,
        /// The distance from the edge along both faces.
        distance: f64,
    },
}

/// A named operation of a parametric part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    /// The name under which diagnostics refer to it.
    pub name: String,
    /// What it does.
    #[serde(flatten)]
    pub operation: FeatureOperation,
}

/// A parametric part as data, never as a script (`A-010`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParametricRepresentation {
    /// The features in the order in which they apply.
    pub features: Vec<Feature>,
}

impl SketchLoop {
    /// The number of curves, of which each sweeps one face.
    #[must_use]
    pub const fn curves(&self) -> usize {
        match self {
            Self::Path { curves, .. } => curves.len(),
            Self::Circle { .. } => 1,
        }
    }

    /// Whether any curve is an arc or a circle.
    #[must_use]
    pub fn is_curved(&self) -> bool {
        match self {
            Self::Path { curves, .. } => curves
                .iter()
                .any(|curve| matches!(curve, SketchCurve::Arc { .. })),
            Self::Circle { .. } => true,
        }
    }
}

impl Sketch {
    /// The outer loop and then the inner ones.
    pub fn loops(&self) -> impl Iterator<Item = &SketchLoop> {
        std::iter::once(&self.outer).chain(&self.inner)
    }
}

impl Feature {
    /// The number of faces that the feature declares: for a profile the one where the sweep starts, the one where it ends, and one for each curve, loop by loop, and for a fillet or a chamfer one for each point given.
    #[must_use]
    pub fn faces(&self) -> usize {
        match &self.operation {
            FeatureOperation::Extrusion { sketch, .. }
            | FeatureOperation::Revolution { sketch, .. } => {
                2 + sketch.loops().map(SketchLoop::curves).sum::<usize>()
            }
            FeatureOperation::Fillet { edges, .. } | FeatureOperation::Chamfer { edges, .. } => {
                edges.len()
            }
        }
    }

    /// The name of the operation, as the stored form gives it.
    #[must_use]
    pub const fn operation_name(&self) -> &'static str {
        match self.operation {
            FeatureOperation::Extrusion { .. } => "extrusion",
            FeatureOperation::Revolution { .. } => "revolution",
            FeatureOperation::Fillet { .. } => "fillet",
            FeatureOperation::Chamfer { .. } => "chamfer",
        }
    }

    /// Whether the feature loses analytic surfaces in a mesh: every fillet, chamfer, and revolution, and an extrusion with an arc or a circle (`A-148`).
    #[must_use]
    pub fn is_faceted(&self) -> bool {
        match &self.operation {
            FeatureOperation::Extrusion { sketch, .. } => sketch.loops().any(SketchLoop::is_curved),
            _ => true,
        }
    }
}

impl ParametricRepresentation {
    /// The number of faces that each feature declares. The tags of a part count its faces in this order, feature by feature.
    #[must_use]
    pub fn face_counts(&self) -> Vec<usize> {
        self.features.iter().map(Feature::faces).collect()
    }

    /// The names of the features that lose analytic surfaces in a mesh.
    #[must_use]
    pub fn faceted_features(&self) -> Vec<String> {
        let faceted = self.features.iter().filter(|feature| feature.is_faceted());
        faceted.map(|feature| feature.name.clone()).collect()
    }
}

/// A condition for printable export: a predicate of the topological gate (`A-012`), or the limit of repair (`A-042`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GatePredicate {
    /// The solid has no opening.
    Watertight,
    /// Every edge joins two faces and every vertex one fan of them.
    TwoManifold,
    /// Every face looks outwards.
    ConsistentlyOriented,
    /// No two faces cross or touch where they should not.
    NoSelfIntersection,
    /// No edge, face, vertex pair, or fold is degenerate.
    NoDegenerateElement,
    /// The solid encloses a volume.
    PositiveVolume,
    /// Repair moved no surface further than `repair_deviation_max`.
    SurfaceKept,
}

/// Why the gate refused a solid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateDefect {
    /// The predicate that failed.
    pub predicate: GatePredicate,
    /// Where or how it failed.
    pub detail: String,
}

/// The gate's decision on one solid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateVerdict {
    /// The mesh that was checked.
    pub solid: ArtefactRef<Mesh>,
    /// Every defect found, a check that could not finish among them. The solid passed exactly when there is none.
    pub defects: Vec<GateDefect>,
    /// The number of facet pairs that were tested for self-intersection (`A-137`).
    pub tested_pairs: u64,
}

impl GateVerdict {
    /// Whether the solid may be exported.
    #[must_use]
    pub const fn passed(&self) -> bool {
        self.defects.is_empty()
    }
}

/// The user's printer thresholds (`A-013`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrinterThresholds {
    /// The smallest wall thickness in millimetres.
    pub wall_min: f64,
    /// The steepest unsupported overhang in degrees from vertical.
    pub overhang_max: f64,
    /// The largest number of separate bodies.
    pub components_max: u32,
    /// The smallest toppling angle in degrees.
    pub topple_min: f64,
    /// The largest extents in millimetres.
    pub build_volume: [f64; 3],
}

/// How the user wants the solid built and judged. A job without this artefact is built as it lies, at the default thresholds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuildSettings {
    /// The declared build orientation: a rotation as a quaternion of any length but zero, scalar part first.
    pub rotation: [f64; 4],
    /// The thresholds of the printability verdicts.
    pub thresholds: PrinterThresholds,
}

/// One metric of the printability report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    /// The verdict against the user's threshold.
    pub verdict: Verdict,
    /// The measured figure. Absent where the verdict is blocked or incomplete.
    #[serde(default)]
    pub value: Option<f64>,
}

/// How wall thickness was sampled (`A-138`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallSampling {
    /// The number of samples taken.
    pub samples: u64,
    /// The widest spacing between neighbouring samples in millimetres.
    pub spacing: f64,
    /// A point in each connected thin place that was left out, because it tapers to an edge or stands out by less than the threshold.
    pub omitted: Vec<[f64; 3]>,
}

/// One connected part of the surface that overhangs without support.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverhangZone {
    /// The centre of its area.
    pub centre: [f64; 3],
    /// Its share of the whole surface.
    pub share: f64,
}

/// The geometric printability report of one solid (`A-013`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintabilityReport {
    /// The mesh that was measured, in its build orientation.
    pub solid: ArtefactRef<Mesh>,
    /// The smallest wall thickness in millimetres.
    pub wall_thickness: Metric,
    /// The samples behind the wall thickness. Absent on an uncalibrated job.
    #[serde(default)]
    pub wall_sampling: Option<WallSampling>,
    /// The share of the surface that overhangs without support.
    pub overhang: Metric,
    /// The places that make up that share.
    pub overhang_zones: Vec<OverhangZone>,
    /// The number of separate solid bodies.
    pub bodies: Metric,
    /// The number of enclosed voids.
    pub enclosed_voids: u64,
    /// The smallest toppling angle in degrees over all bodies.
    pub stability: Metric,
    /// The toppling angle of each body in degrees, in the order of the bodies' first faces.
    pub body_stability: Vec<f64>,
    /// Whether the part fits the build volume. The value is its largest extent as a share of the space there.
    pub build_volume: Metric,
    /// What else the user is told about the solid. The fourth stage adds these to what the analyser gives.
    pub notices: Vec<Notice>,
}

/// One attempt of a parametric compilation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileAttempt {
    /// The representation that was compiled.
    pub representation: ArtefactRef<ParametricRepresentation>,
    /// The error that ended the attempt. Absent when it succeeded.
    #[serde(default)]
    pub error: Option<Diagnostic>,
}

/// A run of faces of a compiled mesh that lie on one declared face of its part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledFace {
    /// The number of the declared face, in the order of [`ParametricRepresentation::face_counts`]. Absent for faces that lie on none.
    #[serde(default)]
    pub declared: Option<u64>,
    /// The index of the first face of the mesh.
    pub first_face: u64,
    /// The number of faces.
    pub faces: u64,
}

/// The record of a parametric compilation with its repair retries (`A-115`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileReport {
    /// The first attempt and each retry, in order.
    pub attempts: Vec<CompileAttempt>,
    /// The compiled mesh. Absent when every attempt failed.
    #[serde(default)]
    pub solid: Option<ArtefactRef<Mesh>>,
    /// The declared face on which each face of the mesh lies.
    #[serde(default)]
    pub faces: Vec<CompiledFace>,
    /// The features whose analytic surfaces the mesh only approximates.
    #[serde(default)]
    pub faceted_features: Vec<String>,
}

/// A failure that the user is told about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// The stage that failed.
    pub stage: StageKind,
    /// The reason in words.
    pub reason: String,
    /// The feature, input, or step that the failure belongs to, where it has one.
    #[serde(default)]
    pub subject: Option<String>,
}

/// A run of faces that share a tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceRegion {
    /// The index of the first face.
    pub first_face: u64,
    /// The number of faces.
    pub faces: u64,
    /// The tag. A region without one is `inferred`.
    #[serde(default)]
    pub tag: ProvenanceTag,
}

/// The provenance of every face of one solid (`A-040`). Of a field a face is one sample, in storage order, of a normal map one pixel, and of a parametric part one declared face, in the order of [`ParametricRepresentation::face_counts`].
///
/// The fourth stage puts the `measured` faces of its solid first, so that the list keeps its size whatever the mesh (`A-082`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceTags {
    /// The solid that the tags belong to.
    pub solid: ContentAddress,
    /// The regions. A face in none of them is `inferred`.
    pub regions: Vec<ProvenanceRegion>,
}

impl ProvenanceTags {
    /// The tag of one face.
    #[must_use]
    pub fn tag(&self, face: u64) -> ProvenanceTag {
        self.regions
            .iter()
            .find(|region| {
                face.checked_sub(region.first_face)
                    .is_some_and(|offset| offset < region.faces)
            })
            .map_or_else(ProvenanceTag::default, |region| region.tag)
    }

    /// Adds a region that a stage created, which rests on no measurement.
    pub fn add_region(&mut self, first_face: u64, faces: u64) {
        self.regions.push(ProvenanceRegion {
            first_face,
            faces,
            tag: ProvenanceTag::default(),
        });
    }
}

/// A finished export with its sidecar (`A-141`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Export {
    /// The format of the file.
    pub format: ExportFormat,
    /// The exported file.
    pub file: ContentAddress,
    /// The provenance sidecar that belongs to the file.
    pub sidecar: ContentAddress,
    /// The kernel that made an exact file. Absent for a printable one.
    #[serde(default)]
    pub kernel: Option<ExactKernelRecord>,
}

/// What made an exact file, so that a user who replaced the kernel sees which one ran (`A-016`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExactKernelRecord {
    /// The kernel's name.
    pub kernel: String,
    /// Its version, as the files that were loaded give it.
    pub version: String,
    /// The SHA-256 digest of the kernel's module or library, in hexadecimal digits.
    pub digest: String,
    /// The size of all files that were loaded, in bytes.
    pub payload: u64,
    /// Where it ran, such as `helper-process`, `thread`, or `worker`.
    pub boundary: String,
    /// Why a kernel that the user picked was not used.
    #[serde(default)]
    pub refused: Option<String>,
}

/// The provenance sidecar of an exported file (`A-141`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSidecar {
    /// The format of the file.
    pub format: ExportFormat,
    /// The digest of the file, formed from the digests of its chunks where it is larger than one (`A-059`).
    pub file: ContentAddress,
    /// The size of the file in bytes.
    pub size: u64,
    /// The size of every chunk but the last, in bytes.
    pub chunk_size: u64,
    /// The number of facets in a printable file, or of faces in an exact one.
    pub facets: u64,
    /// The tags by facet index in the file. A facet in no region is `inferred`.
    pub regions: Vec<ProvenanceRegion>,
}
