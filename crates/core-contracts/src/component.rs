//! The nine component contracts (`A-007`).
//!
//! A component reads and writes artefacts through the [`StageContext`] of the stage that calls it, so a replacement needs no knowledge of its neighbours.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::LocalFuture;
use crate::artefact::{ArtefactRef, ContentAddress};
use crate::choices::UserChoices;
use crate::model_slot::ModelLease;
use crate::names::{ComponentKind, ExportFormat, Route};
pub use crate::schema::PrinterThresholds;
use crate::schema::{
    ArrayRef, BooleanOperation, CalibrationResult, CalibrationSignal, CameraPoses, Click,
    CompileReport, DepthPrior, Export, GateVerdict, Mask, Mesh, ParametricRepresentation,
    PrintabilityReport, ProvenanceTags, RawInput,
};
use crate::stage::{ReconstructionOutput, StageContext, StageError};
use crate::version::ContractVersion;

/// The version of each component contract that this build defines.
#[must_use]
pub const fn contract_version(kind: ComponentKind) -> ContractVersion {
    match kind {
        ComponentKind::Segmenter
        | ComponentKind::CalibrationSolver
        | ComponentKind::ReconstructionModel
        | ComponentKind::InferenceRuntime
        | ComponentKind::ParametricCompiler
        | ComponentKind::SolidKernel
        | ComponentKind::PrintabilityAnalyser
        | ComponentKind::Exporter
        | ComponentKind::ComputeBackend => ContractVersion::new(1, 0),
    }
}

/// The identity of one implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentInfo {
    /// The name by which configuration selects it.
    pub id: String,
    /// The version of the component contract that it was built against.
    pub contract: ContractVersion,
}

/// What every component states about itself.
pub trait Component {
    /// The implementation's identity.
    fn info(&self) -> ComponentInfo;
}

/// The result of a call that runs inside a stage.
pub type ComponentFuture<'a, T> = LocalFuture<'a, Result<T, StageError>>;

/// The image that a segmenter gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmenterImage {
    /// The accepted image.
    pub image: ArtefactRef<RawInput>,
    /// Red, green, and blue as one `u8` each, height by width by three. They may be a scaled copy of the image.
    pub pixels: ArrayRef,
}

/// Separates the object from its background.
pub trait Segmenter: Component {
    /// Masks one image, guided by `clicks` where there are any. The mask has the size of the pixels given, and each click is at its place on them.
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        clicks: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>>;
}

/// What a calibration solver knows besides the signals.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CalibrationEvidence {
    /// The accepted images.
    pub images: Vec<ArtefactRef<RawInput>>,
    /// Their masks.
    pub masks: Vec<ArtefactRef<Mask>>,
    /// The camera poses, where any view has one.
    pub poses: Option<ArtefactRef<CameraPoses>>,
    /// The reconstructed object, once there is one.
    pub object: Option<ArtefactRef<Mesh>>,
}

/// Turns explicit signals into a scale.
pub trait CalibrationSolver: Component {
    /// Decides about each of `signals`, given what else is known of the job.
    fn solve<'a>(
        &'a self,
        context: &'a dyn StageContext,
        signals: &'a [ArtefactRef<CalibrationSignal>],
        evidence: &'a CalibrationEvidence,
    ) -> ComponentFuture<'a, ArtefactRef<CalibrationResult>>;
}

/// The views from which a shape is reconstructed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconstructionViews {
    /// The accepted images.
    pub images: Vec<ArtefactRef<RawInput>>,
    /// Their masks.
    pub masks: Vec<ArtefactRef<Mask>>,
    /// The camera poses, where any view has one.
    pub poses: Option<ArtefactRef<CameraPoses>>,
    /// The depth and pose priors of native sensors.
    pub priors: Vec<ArtefactRef<DepthPrior>>,
    /// What the user has said about the shape: the relief that they chose among those offered, and a part's depth, axes, and rectangle.
    pub choices: Option<ArtefactRef<UserChoices>>,
    /// The scale, by which a part's depth in millimetres becomes one in the units of the frame.
    pub calibration: Option<ArtefactRef<CalibrationResult>>,
}

/// Turns views into a shape.
pub trait ReconstructionModel: Component {
    /// The organic routes that the model can serve. Empty for a model that emits the parametric representation.
    fn routes(&self) -> &[Route];

    /// Reconstructs the object with a pinned `seed`.
    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput>;
}

/// A dense array in memory with its shape, outermost axis first.
#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    /// The length along each axis.
    pub shape: Vec<u64>,
    /// The elements in row-major order.
    pub values: Vec<f32>,
}

/// A neural graph that is resident for as long as this value lives.
pub trait LoadedModel {
    /// The lease under which the model is loaded.
    fn lease(&self) -> &ModelLease;

    /// Runs the graph once on named inputs and returns its named outputs.
    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        inputs: &'a [(&'a str, Tensor)],
    ) -> ComponentFuture<'a, Vec<(String, Tensor)>>;
}

/// Executes neural graphs.
pub trait InferenceRuntime: Component {
    /// Loads the weight at `weight`. The lease is consumed, so a model cannot be loaded without the runner's slot or outlive it.
    fn load<'a>(
        &'a self,
        context: &'a dyn StageContext,
        weight: ContentAddress,
        lease: ModelLease,
    ) -> ComponentFuture<'a, Box<dyn LoadedModel + 'a>>;
}

/// Compiles the parametric representation into a solid.
pub trait ParametricCompiler: Component {
    /// Compiles `representation`. A failed compilation is a report without a solid.
    fn compile<'a>(
        &'a self,
        context: &'a dyn StageContext,
        representation: ArtefactRef<ParametricRepresentation>,
    ) -> ComponentFuture<'a, ArtefactRef<CompileReport>>;
}

/// Computes solid Booleans.
pub trait SolidKernel: Component {
    /// Combines two solids.
    fn boolean<'a>(
        &'a self,
        context: &'a dyn StageContext,
        operation: BooleanOperation,
        left: ArtefactRef<Mesh>,
        right: ArtefactRef<Mesh>,
    ) -> ComponentFuture<'a, ArtefactRef<Mesh>>;
}

/// Measures printability.
pub trait PrintabilityAnalyser: Component {
    /// Measures `solid`, which lies in its build orientation with its lowest point at zero of the third axis. Its coordinates are millimetres if `calibration` holds a scale, and are never scaled again.
    fn analyse<'a>(
        &'a self,
        context: &'a dyn StageContext,
        solid: ArtefactRef<Mesh>,
        calibration: ArtefactRef<CalibrationResult>,
        thresholds: PrinterThresholds,
    ) -> ComponentFuture<'a, ArtefactRef<PrintabilityReport>>;
}

/// Writes export files.
pub trait Exporter: Component {
    /// The formats that it writes.
    fn formats(&self) -> &[ExportFormat];

    /// Writes `solid` with its sidecar. The verdict is one that passed.
    fn export<'a>(
        &'a self,
        context: &'a dyn StageContext,
        format: ExportFormat,
        solid: ArtefactRef<Mesh>,
        verdict: ArtefactRef<GateVerdict>,
        provenance: ArtefactRef<ProvenanceTags>,
    ) -> ComponentFuture<'a, ArtefactRef<Export>>;
}

/// One dispatch of a named kernel. Buffers are plain bytes, so no vendor type crosses the contract (`A-127`).
#[derive(Clone, Copy, Debug)]
pub struct KernelCall<'a> {
    /// The registered name of the kernel.
    pub kernel: &'a str,
    /// The input buffers in the order that the kernel defines.
    pub inputs: &'a [&'a [u8]],
    /// The kernel's scalar parameters in the order that it defines.
    pub parameters: &'a [u32],
    /// The size of the output buffer in bytes.
    pub output_bytes: u64,
    /// The number that the device writes as the last step of this submission. No other submission of the attempt has it (`A-110`).
    pub submission: u32,
}

/// What shows that a submission ran to its end (`A-110`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    /// The number that the device wrote after the output.
    Number(u32),
    /// The runtime cannot write a number and returned the output itself with a success status.
    Status,
}

/// The result of one dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelOutput {
    /// The output buffer.
    pub bytes: Vec<u8>,
    /// The proof that it is this submission's own output.
    pub completion: Completion,
}

/// Where a backend stands in the order of `A-056`, from the first to the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendRank {
    /// The path to a neural accelerator.
    Neural,
    /// A GPU through its vendor's own compute interface.
    VendorGpu,
    /// A GPU through the platform's native graphics interface.
    NativeGpu,
    /// A GPU through the portable interface.
    PortableGpu,
    /// The processor.
    Cpu,
}

/// What a backend runs on. The texts are for logs, evidence records, and the key of a stored measurement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceReport {
    /// The place of the backend in the dispatch order.
    pub rank: BackendRank,
    /// The device as its driver names it.
    pub device: String,
    /// The version of the driver, or of the runtime or execution provider that comes from outside the build. `None` where it cannot be read, which keeps the backend off (`A-080`).
    pub version: Option<String>,
    /// Whether the device is a software stand-in for a GPU.
    pub software: bool,
}

/// Why a backend did not return an output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    /// The backend does not register the kernel.
    UnknownKernel(String),
    /// The driver, the runtime, or a device is missing or did not initialise. The text gives the driver's own result.
    Unavailable(String),
    /// The device grants fewer bytes for a buffer or binding than the kernels need.
    LimitTooLow {
        /// The bytes that a tile needs.
        needed: u64,
        /// The bytes that the device grants.
        granted: u64,
    },
    /// A shader or pipeline could not be created.
    Pipeline(String),
    /// The device refused a call as invalid.
    Validation(String),
    /// The device refused an allocation of this many bytes.
    AllocationFailed(u64),
    /// The device context was lost.
    ContextLost,
    /// Any other error, which the caller treats as fatal for the backend (`A-020`).
    Opaque(String),
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKernel(kernel) => write!(f, "no kernel is called {kernel}"),
            Self::Unavailable(reason) => write!(f, "the device is unavailable: {reason}"),
            Self::LimitTooLow { needed, granted } => {
                write!(
                    f,
                    "a tile needs {needed} bytes and the device grants {granted}"
                )
            }
            Self::Pipeline(reason) => write!(f, "a pipeline could not be created: {reason}"),
            Self::Validation(reason) => write!(f, "the device refused a call: {reason}"),
            Self::AllocationFailed(bytes) => {
                write!(f, "the device refused an allocation of {bytes} bytes")
            }
            Self::ContextLost => f.write_str("the device context was lost"),
            Self::Opaque(reason) => write!(f, "the device failed: {reason}"),
        }
    }
}

impl std::error::Error for BackendError {}

/// Dispatches compute kernels.
pub trait ComputeBackend: Component {
    /// The names of the kernels that it registers.
    fn kernels(&self) -> Vec<String>;

    /// The device that it runs on.
    fn device(&self) -> DeviceReport;

    /// The largest buffer in bytes that one dispatch may bind, or `None` where only memory limits it (`A-173`).
    fn largest_buffer(&self) -> Option<u64>;

    /// The bytes that a dispatch of `call` allocates beside the caller's own buffers. The caller reserves them first, so that a budget can refuse them (`A-079`, `A-121`).
    fn footprint(&self, call: &KernelCall<'_>) -> u64;

    /// Gets a new device after the context was lost. The caller allows one such attempt for each stage (`A-020`).
    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>>;

    /// Runs one kernel and returns its output buffer.
    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>>;
}
