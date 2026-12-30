//! One job as a user runs it, on whatever host a shell has opened. Every shell calls this and only shows what it gives (`A-025`).

use core_contracts::LocalFuture;
use core_contracts::artefact::{ContentAddress, decode};
use core_contracts::limits::Limits;
use core_contracts::names::{JobState, StageKind};
use core_contracts::schema::{CalibrationResult, Export, SignalDecision};
use core_contracts::stage::StageOutput;
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};

use crate::LIMITS;
use crate::request::{Options, Photo, Store, request};

/// How a job stands.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Status {
    /// The state.
    pub state: &'static str,
    /// The stages that have ended.
    pub ended: Vec<&'static str>,
    /// Why the job went no further, where it says.
    pub diagnostic: Option<String>,
}

/// An application that owns one job.
pub struct Session {
    /// The orchestrator, which a shell's host drives.
    pub orchestrator: Orchestrator,
    /// The job.
    pub job: Box<OwnedJob>,
}

impl Store for Session {
    fn put<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<ContentAddress, String>> {
        Box::pin(async move {
            let added = self.orchestrator.add_input(&self.job, bytes).await;
            added.map_err(|error| error.to_string())
        })
    }
}

impl Session {
    /// Opens the job of this name, and creates it where the store does not know it.
    ///
    /// # Errors
    /// Returns why the job could not be opened, or that another instance owns it.
    pub async fn open(orchestrator: Orchestrator, name: &str) -> Result<Self, String> {
        let id = name.parse().map_err(|_| format!("{name} names no job"))?;
        let opened = orchestrator.open_job(id, false).await;
        let Opened::Owned(job) = opened.map_err(|error| error.to_string())? else {
            return Err("another instance owns the job".to_owned());
        };
        Ok(Self { orchestrator, job })
    }

    /// Stores the photographs, starts the job, and runs it as far as it goes.
    ///
    /// # Errors
    /// Returns why an input could not be stored or the job not be started or run.
    pub async fn submit(&self, photos: &[Photo], options: &Options) -> Result<Status, String> {
        let limits = Limits::parse(LIMITS).map_err(|error| error.to_string())?;
        let pixels_max = limits.scalar("image_pixels_max", "pixels");
        let pixels_max = pixels_max.map_err(|error| error.to_string())?;
        let request = request(self, photos, options, pixels_max as u64).await?;
        let started = self.orchestrator.start(&self.job, request).await;
        started.map_err(|error| error.to_string())?;
        let ran = self.orchestrator.run(&self.job).await;
        ran.map_err(|error| error.to_string())?;
        let mut status = self.status();
        if !self.completed() {
            let why = [status.diagnostic.take()]
                .into_iter()
                .flatten()
                .chain(self.refusals().await)
                .collect::<Vec<_>>();
            status.diagnostic = (!why.is_empty()).then(|| why.join("; "));
        }
        Ok(status)
    }

    /// Why calibration took no scale from the signals that it was given, where it says.
    async fn refusals(&self) -> Vec<String> {
        let manifest = self.job.manifest();
        let record = manifest.stages.get(&StageKind::Calibration);
        let Some(StageOutput::Calibration(output)) = record.map(|record| &record.output) else {
            return Vec::new();
        };
        let Ok(bytes) = self.read(output.calibration.address()).await else {
            return Vec::new();
        };
        let Ok(
            CalibrationResult::Unsettled { verdicts }
            | CalibrationResult::Conflicting { verdicts, .. },
        ) = decode::<CalibrationResult>(&bytes)
        else {
            return Vec::new();
        };
        verdicts
            .into_iter()
            .filter_map(|verdict| match verdict.decision {
                SignalDecision::Refused { reason } => Some(reason),
                SignalDecision::Provisional { .. } => {
                    Some("the scale is provisional until the object is built".to_owned())
                }
                SignalDecision::Accepted { .. } => None,
            })
            .collect()
    }

    /// How the job stands.
    #[must_use]
    pub fn status(&self) -> Status {
        let manifest = self.job.manifest();
        Status {
            state: manifest.state.name(),
            ended: manifest.stages.keys().map(|stage| stage.name()).collect(),
            diagnostic: manifest
                .diagnostic
                .or_else(|| self.job.last_failure())
                .map(|diagnostic| diagnostic.reason),
        }
    }

    /// Whether the job has finished and holds its export.
    #[must_use]
    pub fn completed(&self) -> bool {
        self.job.manifest().state == JobState::Completed
    }

    /// The record of the finished export.
    ///
    /// # Errors
    /// Returns that there is none or why it cannot be read.
    pub async fn export_record(&self) -> Result<Export, String> {
        let manifest = self.job.manifest();
        let record = manifest.stages.get(&StageKind::Export);
        let Some(StageOutput::Export(output)) = record.map(|record| &record.output) else {
            return Err("the job has no finished export".to_owned());
        };
        let bytes = self.read(output.export.address()).await?;
        decode(&bytes).map_err(|error| error.to_string())
    }

    /// The bytes of a file that the job holds.
    ///
    /// # Errors
    /// Returns why they cannot be read.
    pub async fn read(&self, address: ContentAddress) -> Result<Vec<u8>, String> {
        let manifest = self.job.manifest();
        let listed = manifest.artefacts.get(&address);
        let listed = listed.ok_or("the job does not hold that file")?;
        let bytes = self.orchestrator.store().read(listed).await;
        bytes.map_err(|error| error.to_string())
    }
}
