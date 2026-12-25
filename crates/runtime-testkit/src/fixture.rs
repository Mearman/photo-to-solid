//! Jobs for the mocks.

use std::collections::BTreeMap;

use artefact_store::store::WeightAnchor;
use core_contracts::artefact::{ArtefactRef, Schema, encode};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{ExportFormat, Route, StageKind};
use core_contracts::schema::{CalibrationSignal, MeasurementEndpoints, RawInput, SignalReading};
use core_contracts::stage::{ComponentChoice, JobRequest};
use orchestrator::job::JobError;
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};

/// The identifier of the mock job.
pub const JOB: &str = "mock-job";

/// What a mock job asks for.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Order {
    /// The bytes of each photograph, which are the decoder's command.
    pub photos: Vec<String>,
    /// Whether the job has a scale signal.
    pub calibrated: bool,
    /// The format.
    pub format: ExportFormat,
    /// The tiers and the backend.
    pub configuration: Configuration,
    /// The component of each stage whose identifier is its command.
    pub components: BTreeMap<StageKind, ComponentChoice>,
}

impl Order {
    /// One photograph, both tiers `balanced`, on the backend `gpu`, and stages that do their work.
    #[must_use]
    pub fn new() -> Self {
        Self {
            photos: vec![String::new()],
            calibrated: false,
            format: ExportFormat::ThreeMf,
            configuration: Configuration {
                memory_tier: MemoryTier::Balanced,
                quality_tier: QualityTier::Balanced,
                backend: "gpu".to_owned(),
            },
            components: BTreeMap::new(),
        }
    }

    /// Gives a stage its command.
    #[must_use]
    pub fn told(mut self, stage: StageKind, command: &str) -> Self {
        let choice = ComponentChoice {
            id: command.to_owned(),
            weights: Vec::new(),
            without_weight: None,
        };
        self.components.insert(stage, choice);
        self
    }

    /// Gives a stage a command under which it uses a weight, and the command of what replaces it.
    #[must_use]
    pub fn weighted(
        mut self,
        stage: StageKind,
        command: &str,
        weight: &str,
        then: Option<&str>,
    ) -> Self {
        let choice = ComponentChoice {
            id: command.to_owned(),
            weights: vec![weight.to_owned()],
            without_weight: then.map(ToOwned::to_owned),
        };
        self.components.insert(stage, choice);
        self
    }

    /// Runs on this memory tier and backend.
    #[must_use]
    pub fn on(mut self, tier: MemoryTier, backend: &str) -> Self {
        self.configuration.memory_tier = tier;
        backend.clone_into(&mut self.configuration.backend);
        self
    }

    /// Stores the inputs and starts the job, without running a stage.
    ///
    /// # Errors
    /// Returns the job's refusal.
    pub async fn submit(
        &self,
        orchestrator: &Orchestrator,
        owned: &OwnedJob,
    ) -> Result<(), JobError> {
        let mut images = Vec::new();
        for (index, photo) in self.photos.iter().enumerate() {
            let raw = RawInput {
                image: orchestrator.add_input(owned, photo.as_bytes()).await?,
                display_name: format!("photo-{index}"),
                width: 1,
                height: 1,
                focal_length_px: None,
                subject_distance_m: None,
            };
            images.push(add(orchestrator, owned, &raw).await?);
        }
        let mut signals = Vec::new();
        if self.calibrated {
            let signal = CalibrationSignal {
                reading: SignalReading::Measurement {
                    millimetres: 10.0,
                    endpoints: MeasurementEndpoints::Object([[0.0; 3], [1.0, 0.0, 0.0]]),
                },
            };
            signals.push(add(orchestrator, owned, &signal).await?);
        }
        let request = JobRequest {
            images,
            signals,
            priors: Vec::new(),
            route: Some(Route::SingleImage),
            format: self.format,
            configuration: self.configuration.clone(),
            components: self.components.clone(),
        };
        orchestrator.start(owned, request).await
    }
}

impl Default for Order {
    fn default() -> Self {
        Self::new()
    }
}

async fn add<T: Schema>(
    orchestrator: &Orchestrator,
    owned: &OwnedJob,
    value: &T,
) -> Result<ArtefactRef<T>, JobError> {
    let bytes = encode(value).map_err(|error| {
        JobError::Store(artefact_store::store::StoreError::Manifest(
            error.to_string(),
        ))
    })?;
    orchestrator
        .add_input(owned, &bytes)
        .await
        .map(ArtefactRef::new)
}

/// Opens the mock job, which no other instance may own.
///
/// # Errors
/// Returns why it could not be opened, or that it is read-only.
pub async fn own(orchestrator: &Orchestrator) -> Result<Box<OwnedJob>, String> {
    own_named(orchestrator, JOB).await
}

/// Opens the job called `name`, which no other instance may own.
///
/// # Errors
/// As for [`own`].
pub async fn own_named(orchestrator: &Orchestrator, name: &str) -> Result<Box<OwnedJob>, String> {
    let id = name
        .parse()
        .map_err(|_| format!("{name} is no job identifier"))?;
    match orchestrator.open_job(id, false).await {
        Ok(Opened::Owned(owned)) => Ok(owned),
        Ok(Opened::ReadOnly(_)) => Err(format!("{name} is read-only")),
        Err(error) => Err(error.to_string()),
    }
}

/// The chunks of the mock weight called `identifier`.
#[must_use]
pub fn weight_chunks(identifier: &str) -> Vec<Vec<u8>> {
    (0..2)
        .map(|index| format!("{identifier} chunk {index}").into_bytes())
        .collect()
}

/// The trust anchor's entry for a mock weight, given the digest of a chunk.
///
/// # Errors
/// Returns the digest's error.
pub async fn anchor(
    digest: &dyn artefact_store::digest::Digest,
    identifier: &str,
) -> Result<WeightAnchor, String> {
    let mut chunks = Vec::new();
    for chunk in weight_chunks(identifier) {
        let digest = digest.digest(&chunk).await?;
        chunks.push(core_contracts::artefact::ContentAddress::from_digest(
            digest,
        ));
    }
    Ok(WeightAnchor {
        identifier: identifier.to_owned(),
        chunks,
    })
}

/// Stores a mock weight for the job.
///
/// # Errors
/// Returns the store's refusal.
pub async fn add_weight(
    orchestrator: &Orchestrator,
    owned: &OwnedJob,
    identifier: &str,
) -> Result<(), JobError> {
    let mut chunks = weight_chunks(identifier).into_iter();
    orchestrator
        .add_weight(owned, identifier, async || chunks.next())
        .await
}
