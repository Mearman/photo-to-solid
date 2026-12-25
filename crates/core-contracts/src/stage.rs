//! The five stage contracts and what the runner offers a stage while it runs.

use std::fmt;

use crate::LocalFuture;
use crate::artefact::{ArtefactRef, ContentAddress, Schema, decode, encode};
use crate::ladder::Configuration;
use crate::model_slot::{ModelLease, SlotOccupied};
use crate::names::{ExportFormat, Route, StageKind};
use crate::schema::{
    CalibrationResult, CalibrationSignal, CameraPoses, CompileReport, DepthPrior, Diagnostic,
    Export, GateVerdict, Mask, Mesh, NormalMap, OccupancyField, ParametricRepresentation,
    PrintabilityReport, ProvenanceTags, RawInput, RejectedInput, SignedDistanceField,
};
use crate::version::ContractVersion;

/// The version of the stage contracts in this module.
pub const STAGE_CONTRACT: ContractVersion = ContractVersion::new(1, 0);

/// How much memory a stage plans to hold at once.
#[derive(Clone, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StageError {
    /// The stage found a fault that it can explain.
    Diagnosed(Diagnostic),
    /// The stage saw that it was cancelled.
    Cancelled,
    /// The host refused an allocation.
    AllocationFailed {
        /// The size of the refused request in bytes.
        requested: u64,
    },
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
            Self::Diagnosed(diagnostic) => f.write_str(&diagnostic.reason),
            Self::Cancelled => f.write_str("cancelled"),
            Self::AllocationFailed { requested } => {
                write!(f, "the host refused an allocation of {requested} bytes")
            }
            Self::Store(reason) | Self::Artefact(reason) => f.write_str(reason),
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

/// What the runner offers a running stage. A stage has no other way to reach data, models, or the user.
pub trait StageContext {
    /// The tiers and the backend of this attempt.
    fn configuration(&self) -> &Configuration;

    /// The size of a stored payload in bytes.
    fn size<'a>(&'a self, address: ContentAddress) -> LocalFuture<'a, Result<u64, StageError>>;

    /// The verified chunk of a stored payload that begins at `index` times the store's chunk size, or `None` past its end.
    fn read_chunk<'a>(
        &'a self,
        address: ContentAddress,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Vec<u8>>, StageError>>;

    /// Starts a new payload that is written piece by piece.
    fn create<'a>(&'a self) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>>;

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
    let mut bytes = Vec::new();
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
        #[derive(Clone, Debug, PartialEq, Eq)]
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
        ;
        /// The organic route, or `None` for a parametric job.
        route: Option<Route>,
    }
}

exchange! {
    /// What reconstruction gives.
    ReconstructionOutput {
        /// The shape.
        shape: ReconstructedShape,
        /// The provenance of its regions.
        provenance: ArtefactRef<ProvenanceTags>,
    }
}

exchange! {
    /// What the fourth stage takes.
    SolidificationInput {
        /// The shape.
        shape: ReconstructedShape,
        /// The provenance of its regions.
        provenance: ArtefactRef<ProvenanceTags>,
        /// The scale.
        calibration: ArtefactRef<CalibrationResult>,
        ;
        /// The format whose stored coordinates the gate judges.
        format: ExportFormat,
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
    }
}

exchange! {
    /// What export takes.
    ExportInput {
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
    /// What export gives.
    ExportOutput {
        /// The finished export.
        export: ArtefactRef<Export>,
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
