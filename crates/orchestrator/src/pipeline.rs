//! The five stages of a job, in order, each through its own contract (`A-005`).

use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::manifest::{ArtefactRecord, FencingToken};
use artefact_store::storage::AreaId;
use core_contracts::LocalFuture;
use core_contracts::artefact::{ContentAddress, schema_name};
use core_contracts::ladder::Configuration;
use core_contracts::names::{ExportFormat, JobState, MemoryKind, StageKind, StepKind};
pub use core_contracts::stage::JobRequest;
use core_contracts::stage::{
    Allocation, CalibrationInput, CalibrationStage, Exchange, ExportInput, ExportOutput,
    ExportStage, IngestionInput, IngestionStage, ReconstructionInput, ReconstructionStage,
    STAGE_CONTRACT, SolidExport, SolidificationInput, SolidificationStage, StageDeclaration,
    StageError, StageInput,
};
use core_contracts::version::ContractVersion;

use crate::host::{Answer, Assignment, Isolation, Message, Work};
use crate::job::{Job, JobError, Reply};
use crate::worker::{AttemptContext, Link, Memory};

/// One implementation of each stage.
#[derive(Clone)]
pub struct Stages {
    /// Ingestion and masking.
    pub ingestion: Rc<dyn IngestionStage>,
    /// Camera and scale calibration.
    pub calibration: Rc<dyn CalibrationStage>,
    /// Geometry reconstruction.
    pub reconstruction: Rc<dyn ReconstructionStage>,
    /// Solidifying and printability verification.
    pub solidification: Rc<dyn SolidificationStage>,
    /// Export.
    pub export: Rc<dyn ExportStage>,
}

/// The process's own heap, without a bound of its own.
struct Heap;

impl Allocation for HeapBytes {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        Some(&mut self.0)
    }
}

/// Heap bytes that a stage holds.
struct HeapBytes(Vec<u8>);

impl Memory for Heap {
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        heap(kind, bytes)
    }
}

/// Allocates zeroed bytes on the process's own heap, or returns `None` if it refuses them or `kind` is another memory.
#[must_use]
pub fn heap(kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
    if kind != MemoryKind::Heap {
        return None;
    }
    let length = usize::try_from(bytes).ok()?;
    let mut held = Vec::new();
    held.try_reserve_exact(length).ok()?;
    held.resize(length, 0);
    Some(Box::new(HeapBytes(held)))
}

/// A job that runs its stages in the caller's own boundary is its own line to the orchestrator.
impl Link for Job {
    fn send(&self, message: Message) {
        if let Message::Progress(units) = message {
            self.work_units.set(units);
        }
    }

    fn ask(&self, message: Message) -> LocalFuture<'_, Answer> {
        Box::pin(async move {
            let marked = match message {
                Message::Step { kind, name } => self.mark(kind, name.as_deref()).await,
                Message::Continue(configuration) => self.mark_configuration(&configuration).await,
                Message::Reacquire => match self.spend_reacquisition().await {
                    Ok(false) => return Answer::Spent,
                    spent => spent.map(|_| ()),
                },
                Message::Decode(_) => {
                    let reason = "this caller has no decoder boundary".to_owned();
                    return Answer::Decoded(Err(reason));
                }
                _ => Ok(()),
            };
            marked.map_or(Answer::Stop, |()| Answer::Proceed)
        })
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.get()
    }
}

/// Calls one stage through the checks that every stage passes. A macro, because the five contracts share no trait.
macro_rules! run_stage {
    ($job:expr, $kind:expr, $step:expr, $stage:expr, $input:expr, $configuration:expr) => {{
        let (stage, input) = ($stage, $input);
        let declaration = stage.declare(&input, $configuration);
        $job.admit($kind, stage.contract(), &declaration, &input)
            .await?;
        let token = $job.begin($kind, $step, $configuration).await?;
        let assignment = $job.assignment(token, $configuration, input.clone().into());
        let context =
            AttemptContext::new(&assignment, $job.store(), $job, &Heap, $job.model_slot());
        let mut ended = Err(StageError::Cancelled);
        if !$job.cancelled.get() {
            ended = stage.run(&context, &input).await;
        }
        // The user may have cancelled after the last checkpoint of a stage that finished.
        if $job.cancelled.get() {
            ended = Err(StageError::Cancelled);
        }
        match ended {
            Ok(output) => {
                let (payloads, known) = (context.published(), context.known());
                if let Err(error) = $job.resolve(&known, &output).await {
                    let state = $job.state_after($kind, None);
                    $job.retire(token, state).await?;
                    return Err(error);
                }
                let outputs = output.artefacts();
                let reply = Reply {
                    token,
                    stage: $kind,
                    payloads,
                    record: None,
                    outputs: outputs.iter().map(|listed| listed.address).collect(),
                };
                $job.accept(reply).await?;
                output
            }
            Err(error) => {
                $job.retire(token, $job.state_after($kind, Some(&error)))
                    .await?;
                return Err(JobError::Stage(error));
            }
        }
    }};
}

impl Job {
    fn assignment(
        &self,
        token: FencingToken,
        configuration: &Configuration,
        input: StageInput,
    ) -> Assignment {
        let manifest = self.manifest();
        Assignment {
            area: AreaId::attempt(&manifest.job, token),
            job: manifest.job,
            token,
            work: Work::Stage(Box::new(input)),
            isolation: Isolation::Thread,
            configuration: configuration.clone(),
            component: None,
            weights: Vec::new(),
            budget: u64::MAX,
            artefacts: manifest.artefacts,
        }
    }

    /// Runs the five stages in order in the caller's own boundary and returns the finished export. [`crate::supervisor::Orchestrator`] gives each stage a boundary of its own and recovers the job.
    ///
    /// # Errors
    /// Returns the first [`JobError`]. What earlier stages committed stays committed.
    pub async fn run(
        &self,
        stages: &Stages,
        request: &JobRequest,
    ) -> Result<ExportOutput, JobError> {
        self.cancelled.set(false);
        let configuration = &request.configuration;
        let ingested = run_stage!(
            self,
            StageKind::Ingestion,
            StepKind::Stage,
            stages.ingestion.as_ref(),
            IngestionInput {
                images: request.images.clone(),
                clicks: request.clicks,
            },
            configuration
        );
        let calibrated = run_stage!(
            self,
            StageKind::Calibration,
            StepKind::Stage,
            stages.calibration.as_ref(),
            CalibrationInput {
                images: ingested.accepted.clone(),
                masks: ingested.masks.clone(),
                signals: request.signals.clone(),
                priors: request.priors.clone(),
                choices: request.choices,
                mode: Some(request.made()),
            },
            configuration
        );
        let reconstructed = run_stage!(
            self,
            StageKind::Reconstruction,
            StepKind::Stage,
            stages.reconstruction.as_ref(),
            ReconstructionInput {
                images: ingested.accepted.clone(),
                masks: ingested.masks.clone(),
                poses: calibrated.poses,
                calibration: calibrated.calibration,
                priors: request.priors.clone(),
                choices: request.choices,
                route: request.route,
                mode: request.mode,
            },
            configuration
        );
        let solid = run_stage!(
            self,
            StageKind::Solidification,
            StepKind::Stage,
            stages.solidification.as_ref(),
            SolidificationInput {
                shape: reconstructed.shape,
                provenance: reconstructed.provenance,
                placement: reconstructed.placement,
                part: reconstructed.part,
                part_provenance: reconstructed.part_provenance,
                poses: reconstructed.poses.or(calibrated.poses),
                images: ingested.accepted,
                masks: ingested.masks,
                signals: request.signals.clone(),
                choices: request.choices,
                calibration: calibrated.calibration,
                settings: request.settings,
                format: request.format,
                thicken: request.thicken,
            },
            configuration
        );
        let input = ExportInput::Solid(SolidExport {
            solid: solid.solid,
            verdict: solid.verdict,
            report: solid.report,
            provenance: solid.provenance,
            format: request.format,
        });
        self.run_export(stages.export.as_ref(), &input, configuration)
            .await
    }

    /// Exports what the fourth stage committed, if it passed the gate. An attempt that ends without a file leaves the job as it stood, so a job can be exported any number of times.
    ///
    /// # Errors
    /// Returns the first [`JobError`].
    pub async fn export(
        &self,
        stage: &dyn ExportStage,
        input: &ExportInput,
        configuration: &Configuration,
    ) -> Result<ExportOutput, JobError> {
        self.cancelled.set(false);
        self.run_export(stage, input, configuration).await
    }

    async fn run_export(
        &self,
        stage: &dyn ExportStage,
        input: &ExportInput,
        configuration: &Configuration,
    ) -> Result<ExportOutput, JobError> {
        if let ExportInput::Solid(input) = input {
            self.check_exportable(input).await?;
        }
        let step = match input.format() {
            ExportFormat::Step => StepKind::ExactExport,
            ExportFormat::ThreeMf | ExportFormat::Stl => StepKind::Stage,
        };
        Ok(run_stage!(
            self,
            StageKind::Export,
            step,
            stage,
            input.clone(),
            configuration
        ))
    }

    /// Checks all that must hold before a stage starts.
    pub(crate) async fn admit(
        &self,
        kind: StageKind,
        contract: ContractVersion,
        declaration: &StageDeclaration,
        input: &impl Exchange,
    ) -> Result<(), JobError> {
        STAGE_CONTRACT
            .check(kind.name(), contract)
            .map_err(JobError::Version)?;
        declaration.validate(kind).map_err(JobError::Declaration)?;
        self.resolve(&self.manifest().artefacts, input).await
    }

    /// Checks that every artefact named is among `artefacts`, readable, and of the schema that its reference claims.
    pub(crate) async fn resolve(
        &self,
        artefacts: &BTreeMap<ContentAddress, ArtefactRecord>,
        exchange: &impl Exchange,
    ) -> Result<(), JobError> {
        for listed in exchange.artefacts() {
            let wrong = |address: ContentAddress, reason: String| JobError::NotAnArtefact {
                address,
                reason,
            };
            let record = artefacts.get(&listed.address);
            let record = record
                .ok_or_else(|| wrong(listed.address, "not an artefact of the job".to_owned()))?;
            let bytes = self.store().read(record).await?;
            let found =
                schema_name(&bytes).map_err(|error| wrong(listed.address, error.to_string()))?;
            if found != listed.schema {
                let reason = format!("a {found} where a {} belongs", listed.schema);
                return Err(wrong(listed.address, reason));
            }
        }
        Ok(())
    }

    /// The job's state after a stage ended with `error`, or with an unusable output. An export attempt that ends leaves the job as it stood.
    fn state_after(&self, kind: StageKind, error: Option<&StageError>) -> JobState {
        match (kind, error) {
            (StageKind::Export, _) => self.manifest().state,
            (_, Some(StageError::Cancelled)) => JobState::Cancelled,
            _ => JobState::Failed,
        }
    }
}
