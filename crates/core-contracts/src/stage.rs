//! The five stage contracts and what the runner offers a stage while it runs.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Serialize};

use crate::LocalFuture;
use crate::artefact::{ArtefactRef, ContentAddress, Schema, decode, encode};
use crate::choices::{Placement, Question, RouteReport, UserChoices, made};
use crate::ladder::Configuration;
use crate::model_slot::{ModelLease, SlotOccupied};
use crate::names::{ExportFormat, JobMode, MemoryKind, Route, StageKind, StepKind};
use crate::schema::{
    BuildSettings, CalibrationResult, CalibrationSignal, CameraPoses, ClickPrompts, CompileReport,
    DepthPrior, Diagnostic, Export, GateVerdict, Mask, Mesh, NormalMap, OccupancyField,
    ParametricRepresentation, PrintabilityReport, ProvenanceTags, RawInput, RejectedInput,
    SignedDistanceField,
};
use crate::version::ContractVersion;

/// The version of the stage contracts in this module.
pub const STAGE_CONTRACT: ContractVersion = ContractVersion::new(1, 0);

/// How much memory a stage plans to hold at once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeakEstimate {
    /// The estimated peak in bytes.
    pub bytes: u64,
    /// How the figure follows from the inputs and the configuration.
    pub derivation: String,
}

/// How a stage shows that it is alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// The stage reports each finished work unit: one item, tile, block, or batch of a data loop, one iteration of a solver, or one library call that reports nothing until it returns.
    WorkUnits {
        /// The number of units that the stage expects to finish.
        expected: u64,
    },
    /// The stage reports nothing and runs under a deadline.
    Deadline,
}

/// What a stage states about one run before it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageDeclaration {
    /// The estimated peak allocation.
    pub peak: PeakEstimate,
    /// The estimated work in multiply-accumulate operations.
    pub work: u64,
    /// How the stage reports progress.
    pub progress: Progress,
}

/// Why a declaration is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidDeclaration {
    /// The peak estimate is zero.
    MissingPeak,
    /// The peak estimate has no derivation.
    MissingDerivation,
    /// The work count is zero.
    MissingWork,
    /// A heavy stage does not report work units.
    MissingProgress,
}

impl fmt::Display for InvalidDeclaration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingPeak => "the stage declares no peak allocation",
            Self::MissingDerivation => "the stage declares a peak allocation without a derivation",
            Self::MissingWork => "the stage declares no work count",
            Self::MissingProgress => "the heavy stage declares no work units",
        })
    }
}

impl std::error::Error for InvalidDeclaration {}

impl StageDeclaration {
    /// Checks that a stage of `kind` may start on this declaration.
    ///
    /// # Errors
    /// Returns the first part that is missing.
    pub fn validate(&self, kind: StageKind) -> Result<(), InvalidDeclaration> {
        if self.peak.bytes == 0 {
            return Err(InvalidDeclaration::MissingPeak);
        }
        if self.peak.derivation.trim().is_empty() {
            return Err(InvalidDeclaration::MissingDerivation);
        }
        if self.work == 0 {
            return Err(InvalidDeclaration::MissingWork);
        }
        match self.progress {
            Progress::WorkUnits { expected: 1.. } => Ok(()),
            Progress::Deadline if !kind.is_heavy() => Ok(()),
            _ => Err(InvalidDeclaration::MissingProgress),
        }
    }
}

/// Why a stage ended without its output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageError {
    /// The stage found a fault that it can explain.
    Diagnosed(Diagnostic),
    /// Only the user can settle this question, and the job waits for the answer.
    Question(Question, Diagnostic),
    /// The stage saw that it was cancelled.
    Cancelled,
    /// The host refused an allocation.
    AllocationFailed {
        /// The size of the refused request in bytes.
        requested: u64,
    },
    /// The device failed in a way that its backend cannot classify as a lost context, so the worker ends and the stage goes on without the device (`A-020`).
    Device(String),
    /// No exact file can be had, since the exact kernel is disabled, missing, or does not load (`A-147`), or the part has no exact form. The export goes on without it.
    NoExactFile(String),
    /// The store refused a read or a write.
    Store(String),
    /// A model was requested before the previous one was released.
    ModelSlot(SlotOccupied),
    /// An artefact is not what its reference claims.
    Artefact(String),
}

impl fmt::Display for StageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Diagnosed(diagnostic) | Self::Question(_, diagnostic) => {
                f.write_str(&diagnostic.reason)
            }
            Self::Cancelled => f.write_str("cancelled"),
            Self::AllocationFailed { requested } => {
                write!(f, "the host refused an allocation of {requested} bytes")
            }
            Self::Device(reason)
            | Self::NoExactFile(reason)
            | Self::Store(reason)
            | Self::Artefact(reason) => f.write_str(reason),
            Self::ModelSlot(occupied) => occupied.fmt(f),
        }
    }
}

impl std::error::Error for StageError {}

impl From<SlotOccupied> for StageError {
    fn from(occupied: SlotOccupied) -> Self {
        Self::ModelSlot(occupied)
    }
}

/// Bytes of a stored chunk, either copied into memory or mapped from the store.
pub struct Chunk(Box<dyn AsRef<[u8]>>);

impl Chunk {
    /// Wraps whatever holds the bytes.
    #[must_use]
    pub fn new(bytes: impl AsRef<[u8]> + 'static) -> Self {
        Self(Box::new(bytes))
    }
}

impl Deref for Chunk {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        (*self.0).as_ref()
    }
}

impl fmt::Debug for Chunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Chunk({} bytes)", self.len())
    }
}

impl PartialEq for Chunk {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Chunk {}

/// Memory that a stage holds. Dropping it releases the memory.
pub trait Allocation {
    /// The bytes, where the kind of memory can be addressed by the processor.
    fn bytes(&mut self) -> Option<&mut [u8]>;
}

/// What the runner offers a running stage. A stage has no other way to reach data, models, or the user.
pub trait StageContext {
    /// The tiers and the backend of this attempt.
    fn configuration(&self) -> &Configuration;

    /// The size of a stored payload in bytes.
    fn size<'a>(&'a self, address: ContentAddress) -> LocalFuture<'a, Result<u64, StageError>>;

    /// The size in bytes of every chunk of a stored payload but the last.
    fn chunk_size(&self) -> u64;

    /// The verified chunk of a stored payload that begins at `index` times the store's chunk size, or `None` past its end.
    fn read_chunk<'a>(
        &'a self,
        address: ContentAddress,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>>;

    /// The verified chunk of a cached weight that begins at `index` times the store's chunk size, or `None` past its end.
    fn read_weight<'a>(
        &'a self,
        weight: &'a str,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>>;

    /// The component that this attempt runs, where the job chose one for the stage.
    fn component(&self) -> Option<&str>;

    /// The identifiers of the weights that the attempt's component may read, in the order in which they load.
    fn weights(&self) -> Vec<String>;

    /// Records that the attempt is about to take the named step. It is durable when this returns, so a death in the step leaves it named (`A-019`). [`StepKind::Stage`] ends a special step.
    fn step<'a>(
        &'a self,
        kind: StepKind,
        name: Option<&'a str>,
    ) -> LocalFuture<'a, Result<(), StageError>>;

    /// Records the backend and tiers with which the attempt goes on after a context loss, before it does (`A-020`).
    fn continue_with<'a>(
        &'a self,
        configuration: &'a Configuration,
    ) -> LocalFuture<'a, Result<(), StageError>>;

    /// Asks for the stage's single attempt to get a lost device back. The answer is durable: once it was `true`, no later call for the stage gives `true` again, in whatever attempt, worker, or launch (`A-020`).
    fn may_reacquire(&self) -> LocalFuture<'_, Result<bool, StageError>>;

    /// Announces that the attempt is about to submit work to a device, or that the submission is over, so that a hung device can be told from a hung stage (`A-020`).
    fn submitting(&self, active: bool);

    /// Decodes one image in a decoder of its own. The inner error is the reason for which the image is rejected (`A-114`).
    fn decode<'a>(
        &'a self,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<Result<ContentAddress, String>, StageError>>;

    /// Writes a scratch file, which no other attempt reads and which is gone when this one ends.
    fn write_scratch<'a>(
        &'a self,
        name: &'a str,
        bytes: &'a [u8],
    ) -> LocalFuture<'a, Result<(), StageError>>;

    /// Reads a scratch file of this attempt.
    fn read_scratch<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Result<Vec<u8>, StageError>>;

    /// Asks whether `bytes` more fit the attempt's budget, and allocates nothing. A step asks for all that it is about to hold by itself before it holds any of it, so that a budget it would pass is never passed (`A-121`).
    ///
    /// # Errors
    /// Returns [`StageError::AllocationFailed`] if they do not.
    fn admit(&self, bytes: u64) -> Result<(), StageError>;

    /// Allocates working memory within the attempt's budget.
    ///
    /// # Errors
    /// Returns [`StageError::AllocationFailed`] if the budget or the host refuses it.
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Result<Box<dyn Allocation>, StageError>;

    /// Starts a new payload that is written piece by piece.
    fn create<'a>(&'a self) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>>;

    /// As [`StageContext::create`], for a payload that only this attempt reads again, such as the output of one tile. The job does not keep it, and a stage that gives it as output fails. A job can have so many of them that its manifest would outgrow its chunk.
    fn create_transient<'a>(
        &'a self,
    ) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>>;

    /// Reports one finished work unit.
    fn work_unit_done(&self);

    /// Whether the stage should stop at its next checkpoint.
    fn is_cancelled(&self) -> bool;

    /// Asks for the runner's model slot. Drop the lease to release the model.
    ///
    /// # Errors
    /// Returns [`StageError::ModelSlot`] while the stage still holds a lease.
    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError>;
}

/// A payload that is being written. Dropping it unfinished leaves nothing in the store.
pub trait ArtefactWriter {
    /// Appends `bytes`.
    fn append<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), StageError>>;

    /// Publishes the payload and returns its address.
    fn finish<'a>(self: Box<Self>) -> LocalFuture<'a, Result<ContentAddress, StageError>>
    where
        Self: 'a;
}

/// Reads a whole payload. Only for payloads that the stage's peak estimate counts in full.
///
/// # Errors
/// Returns the store's refusal.
pub async fn read_all(
    context: &dyn StageContext,
    address: ContentAddress,
) -> Result<Vec<u8>, StageError> {
    let size = context.size(address).await?;
    // Grown piece by piece, it would hold up to three times the payload while it moves.
    let mut bytes = Vec::with_capacity(size as usize);
    let mut index = 0;
    while let Some(chunk) = context.read_chunk(address, index).await? {
        bytes.extend_from_slice(&chunk);
        index += 1;
    }
    Ok(bytes)
}

/// Reads the artefact that `reference` names.
///
/// # Errors
/// Returns the store's refusal, or [`StageError::Artefact`] if the bytes hold no `T`.
pub async fn read_artefact<T: Schema>(
    context: &dyn StageContext,
    reference: ArtefactRef<T>,
) -> Result<T, StageError> {
    let bytes = read_all(context, reference.address()).await?;
    decode(&bytes).map_err(|error| StageError::Artefact(error.to_string()))
}

/// Publishes `value` and returns a reference to it.
///
/// # Errors
/// Returns the store's refusal, or [`StageError::Artefact`] if the value cannot be encoded.
pub async fn write_artefact<T: Schema>(
    context: &dyn StageContext,
    value: &T,
) -> Result<ArtefactRef<T>, StageError> {
    let bytes = encode(value).map_err(|error| StageError::Artefact(error.to_string()))?;
    let mut writer = context.create().await?;
    writer.append(&bytes).await?;
    writer.finish().await.map(ArtefactRef::new)
}

/// One artefact that a stage reads or writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exchanged {
    /// The schema that the artefact must have.
    pub schema: &'static str,
    /// Where it is stored.
    pub address: ContentAddress,
}

/// The artefacts that a stage takes or gives, which are all that crosses a stage boundary (`A-039`).
pub trait Exchange {
    /// Every artefact named, in a fixed order.
    fn artefacts(&self) -> Vec<Exchanged>;
}

/// Lets one artefact, or an optional or repeated one, be listed alike.
trait Listed {
    fn list(&self, into: &mut Vec<Exchanged>);
}

impl<T: Schema> Listed for ArtefactRef<T> {
    fn list(&self, into: &mut Vec<Exchanged>) {
        into.push(Exchanged {
            schema: T::NAME,
            address: self.address(),
        });
    }
}

impl<T: Listed> Listed for Option<T> {
    fn list(&self, into: &mut Vec<Exchanged>) {
        self.iter().for_each(|item| item.list(into));
    }
}

impl<T: Listed> Listed for Vec<T> {
    fn list(&self, into: &mut Vec<Exchanged>) {
        self.iter().for_each(|item| item.list(into));
    }
}

/// What reconstruction hands to the fourth stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReconstructedShape {
    /// A field of signed distances.
    SignedDistance(ArtefactRef<SignedDistanceField>),
    /// A field of occupancies.
    Occupancy(ArtefactRef<OccupancyField>),
    /// The normals of a relief.
    Relief(ArtefactRef<NormalMap>),
    /// A parametric part.
    Parametric(ArtefactRef<ParametricRepresentation>),
}

impl Listed for ReconstructedShape {
    fn list(&self, into: &mut Vec<Exchanged>) {
        match self {
            Self::SignedDistance(shape) => shape.list(into),
            Self::Occupancy(shape) => shape.list(into),
            Self::Relief(shape) => shape.list(into),
            Self::Parametric(shape) => shape.list(into),
        }
    }
}

/// Declares what a stage takes or gives, and derives the list of its artefacts from the fields before the semicolon.
macro_rules! exchange {
    ($(#[$meta:meta])* $name:ident {
        $($(#[$ameta:meta])* $artefact:ident: $atype:ty,)*
        $(; $($(#[$pmeta:meta])* $parameter:ident: $ptype:ty,)+)?
    }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub struct $name {
            $($(#[$ameta])* pub $artefact: $atype,)*
            $($($(#[$pmeta])* pub $parameter: $ptype,)+)?
        }

        impl Exchange for $name {
            fn artefacts(&self) -> Vec<Exchanged> {
                let mut listed = Vec::new();
                $(self.$artefact.list(&mut listed);)*
                listed
            }
        }
    };
}

exchange! {
    /// What ingestion takes: images whose bytes the intake has already stored.
    IngestionInput {
        /// The submitted images.
        images: Vec<ArtefactRef<RawInput>>,
        /// The clicks that guide the masks, where the user has made any.
        clicks: Option<ArtefactRef<ClickPrompts>>,
    }
}

exchange! {
    /// What ingestion gives.
    IngestionOutput {
        /// The images that later stages may use.
        accepted: Vec<ArtefactRef<RawInput>>,
        /// The images that were refused.
        rejected: Vec<ArtefactRef<RejectedInput>>,
        /// One mask for each accepted image.
        masks: Vec<ArtefactRef<Mask>>,
    }
}

exchange! {
    /// What calibration takes.
    CalibrationInput {
        /// The accepted images.
        images: Vec<ArtefactRef<RawInput>>,
        /// Their masks.
        masks: Vec<ArtefactRef<Mask>>,
        /// The scale signals that the user supplied.
        signals: Vec<ArtefactRef<CalibrationSignal>>,
        /// The depth and pose priors of native sensors.
        priors: Vec<ArtefactRef<DepthPrior>>,
        /// What the user has said about the shape.
        #[serde(default)]
        choices: Option<ArtefactRef<UserChoices>>,
        ;
        /// What the job makes, or `None` for an organic shape.
        #[serde(default)]
        mode: Option<JobMode>,
    }
}

exchange! {
    /// What calibration gives.
    CalibrationOutput {
        /// The camera poses, where any view has one.
        poses: Option<ArtefactRef<CameraPoses>>,
        /// The scale.
        calibration: ArtefactRef<CalibrationResult>,
    }
}

exchange! {
    /// What reconstruction takes.
    ReconstructionInput {
        /// The accepted images.
        images: Vec<ArtefactRef<RawInput>>,
        /// Their masks.
        masks: Vec<ArtefactRef<Mask>>,
        /// The camera poses, where any view has one.
        poses: Option<ArtefactRef<CameraPoses>>,
        /// The scale.
        calibration: ArtefactRef<CalibrationResult>,
        /// The depth and pose priors of native sensors.
        priors: Vec<ArtefactRef<DepthPrior>>,
        /// What the user has said about the shape.
        #[serde(default)]
        choices: Option<ArtefactRef<UserChoices>>,
        ;
        /// The organic route that the user chose, or `None` where the dispatcher chooses one or the job is parametric.
        route: Option<Route>,
        /// What to make, or `None` for what [`made`] gives for the route.
        #[serde(default)]
        mode: Option<JobMode>,
    }
}

exchange! {
    /// What reconstruction gives.
    ReconstructionOutput {
        /// The shape.
        shape: ReconstructedShape,
        /// The provenance of its regions.
        provenance: ArtefactRef<ProvenanceTags>,
        /// Where the shape stands in the frame of the cameras, for a generated one.
        #[serde(default)]
        placement: Option<ArtefactRef<Placement>>,
        /// The parametric part of a hybrid, in the frame of the cameras.
        #[serde(default)]
        part: Option<ArtefactRef<ParametricRepresentation>>,
        /// The provenance of that part's faces.
        #[serde(default)]
        part_provenance: Option<ArtefactRef<ProvenanceTags>>,
        /// The camera poses in whose frame the shape stands, where any view has one.
        #[serde(default)]
        poses: Option<ArtefactRef<CameraPoses>>,
        /// How the shape came about.
        #[serde(default)]
        report: Option<ArtefactRef<RouteReport>>,
    }
}

impl ReconstructionOutput {
    /// A shape by itself, as a model gives it.
    #[must_use]
    pub const fn of(shape: ReconstructedShape, provenance: ArtefactRef<ProvenanceTags>) -> Self {
        Self {
            shape,
            provenance,
            placement: None,
            part: None,
            part_provenance: None,
            poses: None,
            report: None,
        }
    }
}

exchange! {
    /// What the fourth stage takes.
    SolidificationInput {
        /// The shape.
        shape: ReconstructedShape,
        /// The provenance of its regions.
        provenance: ArtefactRef<ProvenanceTags>,
        /// Where the shape stands in the frame of the cameras, for a generated one.
        #[serde(default)]
        placement: Option<ArtefactRef<Placement>>,
        /// The parametric part of a hybrid, in the frame of the cameras.
        #[serde(default)]
        part: Option<ArtefactRef<ParametricRepresentation>>,
        /// The provenance of that part's faces.
        #[serde(default)]
        part_provenance: Option<ArtefactRef<ProvenanceTags>>,
        /// The camera poses in whose frame the shape stands, where any view has one.
        #[serde(default)]
        poses: Option<ArtefactRef<CameraPoses>>,
        /// The accepted images, against which scale signals and a composition are judged.
        #[serde(default)]
        images: Vec<ArtefactRef<RawInput>>,
        /// Their masks.
        #[serde(default)]
        masks: Vec<ArtefactRef<Mask>>,
        /// The scale signals, which are judged again on the object where the second stage left one open (`A-036`, `A-091`).
        #[serde(default)]
        signals: Vec<ArtefactRef<CalibrationSignal>>,
        /// What the user has said about the shape.
        #[serde(default)]
        choices: Option<ArtefactRef<UserChoices>>,
        /// The scale.
        calibration: ArtefactRef<CalibrationResult>,
        /// How to build and judge the solid, where the user has said so.
        settings: Option<ArtefactRef<BuildSettings>>,
        ;
        /// The format whose stored coordinates the gate judges.
        format: ExportFormat,
        /// Whether to rebuild the solid as a thickened shell, which the user has confirmed after the warning (`A-042`).
        thicken: bool,
    }
}

impl SolidificationInput {
    /// A shape that stands where its model put it, with a settled scale and the default settings.
    #[must_use]
    pub const fn of(
        shape: ReconstructedShape,
        provenance: ArtefactRef<ProvenanceTags>,
        calibration: ArtefactRef<CalibrationResult>,
        format: ExportFormat,
    ) -> Self {
        Self {
            shape,
            provenance,
            placement: None,
            part: None,
            part_provenance: None,
            poses: None,
            images: Vec::new(),
            masks: Vec::new(),
            signals: Vec::new(),
            choices: None,
            calibration,
            settings: None,
            format,
            thicken: false,
        }
    }
}

exchange! {
    /// What the fourth stage gives.
    SolidificationOutput {
        /// The solid, rounded as the format stores it.
        solid: ArtefactRef<Mesh>,
        /// The gate's verdict on that solid.
        verdict: ArtefactRef<GateVerdict>,
        /// Its printability report.
        report: ArtefactRef<PrintabilityReport>,
        /// The provenance of its faces.
        provenance: ArtefactRef<ProvenanceTags>,
        /// The compile report of a parametric part.
        compilation: Option<ArtefactRef<CompileReport>>,
        /// The scale as judged on the reconstructed object, where the second stage had left a signal open.
        #[serde(default)]
        calibration: Option<ArtefactRef<CalibrationResult>>,
    }
}

exchange! {
    /// What a printable export takes.
    SolidExport {
        /// The gated solid.
        solid: ArtefactRef<Mesh>,
        /// The gate's verdict on it.
        verdict: ArtefactRef<GateVerdict>,
        /// Its printability report.
        report: ArtefactRef<PrintabilityReport>,
        /// The provenance of its faces.
        provenance: ArtefactRef<ProvenanceTags>,
        ;
        /// The format to write.
        format: ExportFormat,
    }
}

exchange! {
    /// What an exact export takes: the representation itself, so that a part needs no mesh to become an exact file.
    PartExport {
        /// The parametric part.
        part: ArtefactRef<ParametricRepresentation>,
        /// The provenance of its faces, in the order that [`ParametricRepresentation::face_counts`] gives.
        provenance: ArtefactRef<ProvenanceTags>,
        /// The scale.
        calibration: ArtefactRef<CalibrationResult>,
        /// How to build and judge the solid, where the user has said so.
        settings: Option<ArtefactRef<BuildSettings>>,
        ;
        /// The format to write.
        format: ExportFormat,
    }
}

/// What export takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportInput {
    /// The solid of the fourth stage.
    Solid(SolidExport),
    /// A parametric part, which an exact kernel builds for itself.
    Part(PartExport),
}

impl ExportInput {
    /// The format to write.
    #[must_use]
    pub const fn format(&self) -> ExportFormat {
        match self {
            Self::Solid(input) => input.format,
            Self::Part(input) => input.format,
        }
    }
}

impl From<SolidExport> for ExportInput {
    fn from(input: SolidExport) -> Self {
        Self::Solid(input)
    }
}

impl From<PartExport> for ExportInput {
    fn from(input: PartExport) -> Self {
        Self::Part(input)
    }
}

impl Exchange for ExportInput {
    fn artefacts(&self) -> Vec<Exchanged> {
        match self {
            Self::Solid(input) => input.artefacts(),
            Self::Part(input) => input.artefacts(),
        }
    }
}

exchange! {
    /// What export gives.
    ExportOutput {
        /// The finished export.
        export: ArtefactRef<Export>,
        /// The gate's verdict on the tessellation of an exact solid. Absent for a printable file, whose solid the fourth stage judged.
        verdict: Option<ArtefactRef<GateVerdict>>,
        /// The printability report of an exact solid, measured on the same tessellation (`A-013`).
        report: Option<ArtefactRef<PrintabilityReport>>,
    }
}

/// Declares one stage contract. The five are separate traits, so no stage can stand in for another.
macro_rules! stage {
    ($(#[$meta:meta])* $name:ident($input:ty) -> $output:ty) => {
        $(#[$meta])*
        pub trait $name {
            /// The version of the stage contract that the implementation was built against.
            fn contract(&self) -> ContractVersion;

            /// Estimates what a run on `input` with `configuration` will need.
            fn declare(&self, input: &$input, configuration: &Configuration) -> StageDeclaration;

            /// Runs the stage. Everything that it gives is already published through `context`.
            fn run<'a>(
                &'a self,
                context: &'a dyn StageContext,
                input: &'a $input,
            ) -> LocalFuture<'a, Result<$output, StageError>>;
        }
    };
}

stage! {
    /// Accepts or refuses images and masks the object in them.
    IngestionStage(IngestionInput) -> IngestionOutput
}

stage! {
    /// Recovers camera poses and scale.
    CalibrationStage(CalibrationInput) -> CalibrationOutput
}

stage! {
    /// Turns views into a shape.
    ReconstructionStage(ReconstructionInput) -> ReconstructionOutput
}

stage! {
    /// Turns a shape into a gated, measured solid.
    SolidificationStage(SolidificationInput) -> SolidificationOutput
}

stage! {
    /// Writes a gated solid to a file.
    ExportStage(ExportInput) -> ExportOutput
}

/// Declares the enumerations of what any stage takes and gives.
macro_rules! any_stage {
    ($($kind:ident($input:ident, $output:ident),)+) => {
        /// What one stage takes.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum StageInput {
            $(#[doc = concat!("What the stage `", stringify!($kind), "` takes.")] $kind($input),)+
        }

        /// What one stage gives.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum StageOutput {
            $(#[doc = concat!("What the stage `", stringify!($kind), "` gives.")] $kind($output),)+
        }

        $(impl From<$input> for StageInput {
            fn from(input: $input) -> Self {
                Self::$kind(input)
            }
        })+

        impl StageInput {
            /// The stage that takes this.
            #[must_use]
            pub const fn kind(&self) -> StageKind {
                match self { $(Self::$kind(_) => StageKind::$kind,)+ }
            }
        }

        impl StageOutput {
            /// The stage that gives this.
            #[must_use]
            pub const fn kind(&self) -> StageKind {
                match self { $(Self::$kind(_) => StageKind::$kind,)+ }
            }
        }

        impl Exchange for StageInput {
            fn artefacts(&self) -> Vec<Exchanged> {
                match self { $(Self::$kind(value) => value.artefacts(),)+ }
            }
        }

        impl Exchange for StageOutput {
            fn artefacts(&self) -> Vec<Exchanged> {
                match self { $(Self::$kind(value) => value.artefacts(),)+ }
            }
        }
    };
}

any_stage! {
    Ingestion(IngestionInput, IngestionOutput),
    Calibration(CalibrationInput, CalibrationOutput),
    Reconstruction(ReconstructionInput, ReconstructionOutput),
    Solidification(SolidificationInput, SolidificationOutput),
    Export(ExportInput, ExportOutput),
}

/// The component that a stage runs, and what replaces it when its weight does not fit (`A-167`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentChoice {
    /// The component's identifier.
    pub id: String,
    /// The exact identifier of each weight that it uses.
    #[serde(default)]
    pub weights: Vec<String>,
    /// The slot's weight-free component or, for a custom model, the route that the model replaced with weight-free components only.
    #[serde(default)]
    pub without_weight: Option<String>,
}

/// What a job made before its handoff, and the signals on the object that its second stage had judged by then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    /// What the job made.
    pub mode: JobMode,
    /// The signals on the object.
    pub object_signals: Vec<ArtefactRef<CalibrationSignal>>,
}

/// What the user asked for. It names stored inputs by address only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRequest {
    /// The submitted images.
    pub images: Vec<ArtefactRef<RawInput>>,
    /// The clicks that guide the masks, where the user has made any.
    #[serde(default)]
    pub clicks: Option<ArtefactRef<ClickPrompts>>,
    /// The scale signals.
    pub signals: Vec<ArtefactRef<CalibrationSignal>>,
    /// The depth and pose priors of native sensors.
    pub priors: Vec<ArtefactRef<DepthPrior>>,
    /// Signals whose endpoints were picked on the reconstructed object. In an organic job only the fourth stage judges them, so that they repeat no reconstruction.
    #[serde(default)]
    pub object_signals: Vec<ArtefactRef<CalibrationSignal>>,
    /// The organic route that the user chose, or `None` where the dispatcher chooses one or the job is parametric.
    pub route: Option<Route>,
    /// What to make, or `None` for what [`made`] gives for the route.
    #[serde(default)]
    pub mode: Option<JobMode>,
    /// What the job was before the user took the organic handoff of a part that failed (`A-048`).
    #[serde(default)]
    pub handed_over: Option<Handoff>,
    /// What the user has said about the shape.
    #[serde(default)]
    pub choices: Option<ArtefactRef<UserChoices>>,
    /// The format to export.
    pub format: ExportFormat,
    /// How to build and judge the solid, where the user has said so.
    #[serde(default)]
    pub settings: Option<ArtefactRef<BuildSettings>>,
    /// Whether the user has confirmed a rebuild as a thickened shell (`A-042`).
    #[serde(default)]
    pub thicken: bool,
    /// The tiers and the backend to run with.
    pub configuration: Configuration,
    /// The component of each stage that has a choice.
    #[serde(default)]
    pub components: BTreeMap<StageKind, ComponentChoice>,
}

impl JobRequest {
    /// What the job makes.
    #[must_use]
    pub const fn made(&self) -> JobMode {
        if self.handed_over.is_some() {
            JobMode::Organic
        } else {
            made(self.mode, self.route)
        }
    }

    /// Hands the job over to the organic `route`. The second stage keeps the input that it had, so its result stands.
    pub fn hand_over(&mut self, route: Route) {
        self.handed_over = Some(Handoff {
            mode: self.made(),
            object_signals: self.object_signals.clone(),
        });
        self.route = Some(route);
    }

    /// The signals that the second stage judges, and the mode that it judges them for. Neither changes with a handoff or with a signal that is picked after it, while a signal that the user takes back leaves the second stage too.
    fn calibrated_with(&self) -> (Vec<ArtefactRef<CalibrationSignal>>, JobMode) {
        match &self.handed_over {
            Some(before) if before.mode != JobMode::Organic => {
                let mut signals = self.signals.clone();
                let picked = self.object_signals.iter();
                signals.extend(picked.filter(|own| before.object_signals.contains(own)));
                (signals, before.mode)
            }
            _ => match self.made() {
                JobMode::Organic => (self.signals.clone(), JobMode::Organic),
                // A part's depth is entered in millimetres, so the part itself depends on the scale.
                part => (self.all_signals(), part),
            },
        }
    }

    fn all_signals(&self) -> Vec<ArtefactRef<CalibrationSignal>> {
        [self.signals.as_slice(), &self.object_signals].concat()
    }

    /// The scale that holds for the job's exports: the fourth stage's where it judged the signals on the object, or else the second stage's.
    #[must_use]
    pub fn judged_scale(
        &self,
        given: &BTreeMap<StageKind, StageOutput>,
    ) -> Option<ArtefactRef<CalibrationResult>> {
        let again = match given.get(&StageKind::Solidification) {
            Some(StageOutput::Solidification(output)) => output.calibration,
            _ => None,
        };
        again.or_else(|| match given.get(&StageKind::Calibration) {
            Some(StageOutput::Calibration(output)) => Some(output.calibration),
            _ => None,
        })
    }

    /// What `stage` takes, given what the stages before it gave, or `None` while one of those is missing.
    #[must_use]
    pub fn input_of(
        &self,
        stage: StageKind,
        given: &BTreeMap<StageKind, StageOutput>,
    ) -> Option<StageInput> {
        let ingested = || match given.get(&StageKind::Ingestion) {
            Some(StageOutput::Ingestion(output)) => Some(output.clone()),
            _ => None,
        };
        let calibrated = || match given.get(&StageKind::Calibration) {
            Some(StageOutput::Calibration(output)) => Some(output.clone()),
            _ => None,
        };
        Some(match stage {
            StageKind::Ingestion => StageInput::Ingestion(IngestionInput {
                images: self.images.clone(),
                clicks: self.clicks,
            }),
            StageKind::Calibration => {
                let ingested = ingested()?;
                let (signals, mode) = self.calibrated_with();
                StageInput::Calibration(CalibrationInput {
                    images: ingested.accepted,
                    masks: ingested.masks,
                    signals,
                    priors: self.priors.clone(),
                    choices: self.choices,
                    mode: Some(mode),
                })
            }
            StageKind::Reconstruction => {
                let (ingested, calibrated) = (ingested()?, calibrated()?);
                StageInput::Reconstruction(ReconstructionInput {
                    images: ingested.accepted,
                    masks: ingested.masks,
                    poses: calibrated.poses,
                    calibration: calibrated.calibration,
                    priors: self.priors.clone(),
                    choices: self.choices,
                    route: self.route,
                    mode: if self.handed_over.is_some() {
                        Some(JobMode::Organic)
                    } else {
                        self.mode
                    },
                })
            }
            StageKind::Solidification => {
                let Some(StageOutput::Reconstruction(shape)) =
                    given.get(&StageKind::Reconstruction)
                else {
                    return None;
                };
                let (ingested, calibrated) = (ingested()?, calibrated()?);
                StageInput::Solidification(SolidificationInput {
                    shape: shape.shape,
                    provenance: shape.provenance,
                    placement: shape.placement,
                    part: shape.part,
                    part_provenance: shape.part_provenance,
                    poses: shape.poses.or(calibrated.poses),
                    images: ingested.accepted,
                    masks: ingested.masks,
                    signals: self.all_signals(),
                    choices: self.choices,
                    calibration: calibrated.calibration,
                    settings: self.settings,
                    format: self.format,
                    thicken: self.thicken,
                })
            }
            StageKind::Export => {
                if let Some((part, provenance)) = self.exact_part(given) {
                    return Some(StageInput::Export(ExportInput::Part(PartExport {
                        part,
                        provenance,
                        calibration: self.judged_scale(given)?,
                        settings: self.settings,
                        format: self.format,
                    })));
                }
                let Some(StageOutput::Solidification(solid)) =
                    given.get(&StageKind::Solidification)
                else {
                    return None;
                };
                StageInput::Export(ExportInput::Solid(SolidExport {
                    solid: solid.solid,
                    verdict: solid.verdict,
                    report: solid.report,
                    provenance: solid.provenance,
                    format: self.format,
                }))
            }
        })
    }

    /// The parametric part that the job exports as an exact file, with its tags. Such an export reads no output of the fourth stage, so a part that only the exact kernel can build still gets its file.
    #[must_use]
    pub fn exact_part(
        &self,
        given: &BTreeMap<StageKind, StageOutput>,
    ) -> Option<(
        ArtefactRef<ParametricRepresentation>,
        ArtefactRef<ProvenanceTags>,
    )> {
        match given.get(&StageKind::Reconstruction) {
            Some(StageOutput::Reconstruction(ReconstructionOutput {
                shape: ReconstructedShape::Parametric(part),
                provenance,
                ..
            }))
            // A hybrid's part is exported by itself (`A-001`).
            | Some(StageOutput::Reconstruction(ReconstructionOutput {
                part: Some(part),
                part_provenance: Some(provenance),
                ..
            })) if self.format == ExportFormat::Step => Some((*part, *provenance)),
            _ => None,
        }
    }
}
