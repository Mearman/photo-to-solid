//! The versioned schemas of the artefacts that stages exchange.
//!
//! Bulk numbers live in raw arrays of their own that a schema names by address ([`ArrayRef`]), so an envelope stays small whatever the size of the object.

use serde::{Deserialize, Serialize};

use crate::artefact::{ArtefactRef, ContentAddress, Schema};
use crate::names::{
    CalibrationStatus, ElementType, ExportFormat, ProvenanceTag, SignalType, StageKind, Verdict,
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

/// Where the two endpoints of a measurement were marked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeasurementEndpoints {
    /// Each endpoint marked in two posed views, which triangulate it.
    PosedViews([[ImagePoint; 2]; 2]),
    /// Each endpoint picked on the reconstructed object, in its own frame.
    Object([[f64; 3]; 2]),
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
        /// The four corners in the order that the family defines.
        corners: [ImagePoint; 4],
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
    },
    /// No signal was accepted.
    Uncalibrated,
}

impl CalibrationResult {
    /// The status that the result gives its job (`A-049`).
    #[must_use]
    pub const fn status(&self) -> CalibrationStatus {
        match self {
            Self::Calibrated { .. } => CalibrationStatus::Calibrated,
            Self::Uncalibrated => CalibrationStatus::Uncalibrated,
        }
    }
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

/// Surface normals in one image.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalMap {
    /// The image whose viewpoint the normals share.
    pub image: ContentAddress,
    /// Three `f32` for each pixel, height by width by three, in the camera's frame.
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

/// A triangle mesh whose corners run anticlockwise when seen from outside.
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

/// A predicate of the topological gate (`A-012`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Every defect found. The solid passed exactly when there is none.
    pub defects: Vec<GateDefect>,
}

impl GateVerdict {
    /// Whether the solid may be exported.
    #[must_use]
    pub const fn passed(&self) -> bool {
        self.defects.is_empty()
    }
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

/// The geometric printability report of one solid (`A-013`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintabilityReport {
    /// The mesh that was measured, in its build orientation.
    pub solid: ArtefactRef<Mesh>,
    /// The smallest wall thickness in millimetres.
    pub wall_thickness: Metric,
    /// The thin places that were left out because they taper to an edge or stand out by less than the threshold.
    pub omitted_thin_places: Vec<[f64; 3]>,
    /// The number of thickness samples.
    pub wall_samples: u64,
    /// The widest spacing between thickness samples in millimetres. Absent on an uncalibrated job.
    #[serde(default)]
    pub wall_spacing: Option<f64>,
    /// The share of the surface that overhangs without support.
    pub overhang: Metric,
    /// The number of separate solid bodies.
    pub bodies: Metric,
    /// The number of enclosed voids.
    pub enclosed_voids: u64,
    /// The smallest toppling angle in degrees over all bodies.
    pub stability: Metric,
    /// Whether the part fits the build volume. The value is its largest extent as a share of the space there.
    pub build_volume: Metric,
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

/// The record of a parametric compilation with its repair retries (`A-115`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileReport {
    /// The first attempt and each retry, in order.
    pub attempts: Vec<CompileAttempt>,
    /// The compiled mesh. Absent when every attempt failed.
    #[serde(default)]
    pub solid: Option<ArtefactRef<Mesh>>,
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

/// The provenance of every face of one solid (`A-040`).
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
}
