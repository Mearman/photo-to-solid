//! Jobs for the mocks.

use std::collections::BTreeMap;

use artefact_store::store::WeightAnchor;
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, encode};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{ElementType, ExportFormat, Route, StageKind};
use core_contracts::schema::{
    ArrayRef, CalibrationSignal, CameraPose, DepthPrior, ImagePoint, MeasurementEndpoints,
    PickView, RawInput, SignalReading,
};
use core_contracts::stage::{ComponentChoice, JobRequest};
use ingestion_calibration::priors::{SensorBridge, SensorCapture, ingest};
use orchestrator::job::JobError;
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};

/// The identifier of the mock job.
pub const JOB: &str = "mock-job";

/// What a mock job asks for.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Order {
    /// The bytes of each photograph, which are the decoder's command.
    pub photos: Vec<String>,
    /// Real image files with their names, which follow the photographs above.
    #[serde(default)]
    pub files: Vec<(String, Vec<u8>)>,
    /// What the device's depth and pose sensors give for the first image.
    #[serde(default)]
    pub sensor: Option<SensorMock>,
    /// The side in millimetres and the corners of a printed target in the first image.
    #[serde(default)]
    pub target: Option<(f64, [[f64; 2]; 4])>,
    /// Whether the job has a scale signal.
    pub calibrated: bool,
    /// The organic route, or `None` for a parametric job.
    #[serde(default = "single_image")]
    pub route: Option<Route>,
    /// The format.
    pub format: ExportFormat,
    /// The tiers and the backend.
    pub configuration: Configuration,
    /// The component of each stage whose identifier is its command.
    pub components: BTreeMap<StageKind, ComponentChoice>,
}

const fn single_image() -> Option<Route> {
    Some(Route::SingleImage)
}

impl Order {
    /// One photograph and a scale signal, both tiers `balanced`, on the backend `gpu`, and stages that do their work.
    #[must_use]
    pub fn new() -> Self {
        Self {
            photos: vec![String::new()],
            files: Vec::new(),
            sensor: None,
            target: None,
            calibrated: true,
            route: single_image(),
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
        let mocks = self.photos.iter().enumerate();
        let mocks = mocks.map(|(index, photo)| (format!("photo-{index}"), photo.as_bytes()));
        let files = self.files.iter();
        let files = files.map(|(name, bytes)| (name.clone(), bytes.as_slice()));
        let mut addresses = Vec::new();
        for (display_name, bytes) in mocks.chain(files) {
            let image = orchestrator.add_input(owned, bytes).await?;
            addresses.push(image);
            let raw = RawInput {
                image,
                display_name,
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
                    endpoints: MeasurementEndpoints::Object {
                        points: [[0.0; 3], [1.0, 0.0, 0.0]],
                        view: PickView {
                            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                            translation: [0.0, 0.0, 2.0],
                            focal_length_px: 2000.0,
                        },
                    },
                },
            };
            signals.push(add(orchestrator, owned, &signal).await?);
        }
        if let (Some((side_millimetres, corners)), Some(image)) = (self.target, addresses.first()) {
            let corners = corners.map(|position| ImagePoint {
                image: *image,
                position,
            });
            let signal = CalibrationSignal {
                reading: SignalReading::Target {
                    family: "tag36h11".to_owned(),
                    identifier: 0,
                    side_millimetres,
                    corners,
                    contrast: 0.8,
                    bow_px: 0.0,
                },
            };
            signals.push(add(orchestrator, owned, &signal).await?);
        }
        let mut priors = Vec::new();
        if let Some(sensor) = self.sensor {
            let readings = sensor.readings();
            let bytes: Vec<u8> = readings
                .iter()
                .flat_map(|depth| depth.to_le_bytes())
                .collect();
            let stored = orchestrator.add_input(owned, &bytes).await?;
            let bridge = MockBridge { sensor, stored };
            for prior in ingest(&bridge, &addresses[..1]).priors {
                let prior = add(orchestrator, owned, &prior).await?;
                priors.push(prior);
                let reading = SignalReading::Depth { prior };
                let signal = CalibrationSignal { reading };
                signals.push(add(orchestrator, owned, &signal).await?);
            }
        }
        let request = JobRequest {
            images,
            clicks: None,
            signals,
            priors,
            object_signals: Vec::new(),
            route: self.route,
            mode: None,
            handed_over: false,
            choices: None,
            format: self.format,
            settings: None,
            thicken: false,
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

/// How the mock depth and pose sensor behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SensorMock {
    /// It gives depth and a pose.
    Valid,
    /// The device has none.
    Absent,
    /// It reports an error.
    Failed,
    /// It gives depth without a focal length.
    InvalidDepth,
    /// It gives sound depth, and a pose whose rotation is none.
    InvalidPose,
}

impl SensorMock {
    fn readings(self) -> Vec<f32> {
        vec![0.4; 16 * 16]
    }
}

struct MockBridge {
    sensor: SensorMock,
    stored: ContentAddress,
}

impl SensorBridge for MockBridge {
    fn capture(&self, image: ContentAddress) -> Result<Option<SensorCapture>, String> {
        match self.sensor {
            SensorMock::Absent => return Ok(None),
            SensorMock::Failed => return Err("the sensor is busy".to_owned()),
            _ => {}
        }
        let turned = f64::from(u8::from(self.sensor != SensorMock::InvalidPose));
        let depth = self.sensor != SensorMock::InvalidDepth;
        Ok(Some(SensorCapture {
            prior: DepthPrior {
                image,
                sensor_model: "mock-sensor".to_owned(),
                depth: ArrayRef {
                    address: self.stored,
                    element: ElementType::F32,
                    shape: vec![16, 16],
                },
                focal_length_px: if depth { 20.0 } else { 0.0 },
                pose: Some(CameraPose {
                    image,
                    rotation: [[turned, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation: [0.0, 0.0, 1.0],
                    focal_length_px: 60.0,
                    principal_point: [24.0, 16.0],
                    reprojection_error_px: None,
                }),
            },
            readings: self.sensor.readings(),
        }))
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
