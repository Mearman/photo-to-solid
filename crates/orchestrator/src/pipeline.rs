//! The five stages of a job, in order, each through its own contract (`A-005`).

use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::manifest::ArtefactRecord;
use core_contracts::artefact::{ArtefactRef, ContentAddress, schema_name};
use core_contracts::ladder::Configuration;
use core_contracts::names::{ExportFormat, JobState, Route, StageKind, StepKind};
use core_contracts::schema::{CalibrationSignal, DepthPrior, RawInput};
use core_contracts::stage::{
    CalibrationInput, CalibrationStage, Exchange, ExportInput, ExportOutput, ExportStage,
    IngestionInput, IngestionStage, ReconstructionInput, ReconstructionStage, STAGE_CONTRACT,
    SolidificationInput, SolidificationStage, StageDeclaration, StageError,
};
use core_contracts::version::ContractVersion;

use crate::context::AttemptContext;
use crate::job::{Job, JobError, Reply};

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

/// What the user asked for. It names stored inputs by address only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobRequest {
    /// The submitted images.
    pub images: Vec<ArtefactRef<RawInput>>,
    /// The scale signals.
    pub signals: Vec<ArtefactRef<CalibrationSignal>>,
    /// The depth and pose priors of native sensors.
    pub priors: Vec<ArtefactRef<DepthPrior>>,
    /// The organic route, or `None` for a parametric job.
    pub route: Option<Route>,
    /// The format to export.
    pub format: ExportFormat,
    /// The tiers and the backend to run with.
    pub configuration: Configuration,
}

/// Calls one stage through the checks that every stage passes. A macro, because the five contracts share no trait.
macro_rules! run_stage {
    ($job:expr, $kind:expr, $step:expr, $stage:expr, $input:expr, $configuration:expr) => {{
        let (stage, input) = ($stage, $input);
        let declaration = stage.declare(&input, $configuration);
        $job.admit($kind, stage.contract(), &declaration, &input)
            .await?;
        let token = $job.begin($kind, $step, $configuration).await?;
        let context = AttemptContext::new($job, $configuration);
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
                let (payloads, known) = context.finish();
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
    /// Runs the five stages in order and returns the finished export.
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
            },
            configuration
        );
        let reconstructed = run_stage!(
            self,
            StageKind::Reconstruction,
            StepKind::Stage,
            stages.reconstruction.as_ref(),
            ReconstructionInput {
                images: ingested.accepted,
                masks: ingested.masks,
                poses: calibrated.poses,
                calibration: calibrated.calibration,
                priors: request.priors.clone(),
                route: request.route,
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
                calibration: calibrated.calibration,
                format: request.format,
            },
            configuration
        );
        let input = ExportInput {
            solid: solid.solid,
            verdict: solid.verdict,
            report: solid.report,
            provenance: solid.provenance,
            format: request.format,
        };
        self.run_export(stages.export.as_ref(), &input, configuration)
            .await
    }

    /// Exports what the fourth stage committed. An attempt that ends without a file leaves the job as it stood, so a job can be exported any number of times.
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
        let step = match input.format {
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
    async fn admit(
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
    async fn resolve(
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
