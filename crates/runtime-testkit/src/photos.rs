//! The application's own first two stages and image decoder, for tests on every host.
//!
//! An image can carry a command for the harness behind its last byte, where no decoder looks: `#!` and then the acts of [`crate::mocks`]. The decoder carries it out before it decodes the image.

use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, Segmenter, SegmenterImage, contract_version,
};
use core_contracts::ladder::Configuration;
use core_contracts::names::{ComponentKind, ElementType};
use core_contracts::schema::{ArrayRef, Click, Mask};
use core_contracts::stage::{
    IngestionInput, IngestionOutput, IngestionStage, STAGE_CONTRACT, StageContext,
    StageDeclaration, StageError, read_all, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use ingestion_calibration::calibration::Calibration;
use ingestion_calibration::conditions::AcceptedConditions;
use ingestion_calibration::decode::Decoder;
use ingestion_calibration::geometry::{Camera, rotation};
use ingestion_calibration::ingestion::Ingestion;
use ingestion_calibration::settings::Settings;
use ingestion_calibration::solver::DefaultSolver;
use ingestion_calibration::support::QualifiedSensors;
use orchestrator::worker::{ImageDecoder, Workshop};

use crate::mocks::{Edge, Mocks};
use crate::scenario::PhotoBounds;

/// What comes between an image and its command.
const COMMAND: &[u8] = b"#!";

/// An image file with a command for the harness.
#[must_use]
pub fn told(file: &[u8], command: &str) -> Vec<u8> {
    [file, COMMAND, command.as_bytes()].concat()
}

/// The project's thresholds.
///
/// # Panics
/// Panics if `configs/limits.json` lacks one of them, which `T-001` tests.
#[must_use]
pub fn settings() -> Settings {
    let limits =
        core_contracts::limits::Limits::parse(include_str!("../../../configs/limits.json"));
    match limits.and_then(|limits| Settings::read(&limits)) {
        Ok(settings) => settings,
        Err(error) => unreachable!("{error}"),
    }
}

/// The accepted capture conditions.
///
/// # Panics
/// Panics if `configs/calibration_conditions.json` has another form.
#[must_use]
pub fn conditions() -> AcceptedConditions {
    match AcceptedConditions::parse(include_str!("../../../configs/calibration_conditions.json")) {
        Ok(conditions) => conditions,
        Err(error) => unreachable!("{error}"),
    }
}

/// The mocks or, with `bounds`, the application's first two stages, with a segmenter that takes every image for the object, and the mocks after them.
#[must_use]
pub fn workshop(bounds: Option<PhotoBounds>, edge: Rc<dyn Edge>) -> Workshop {
    let Some(bounds) = bounds else {
        return Mocks::workshop(edge);
    };
    let settings = Settings {
        image_bytes_max: bounds.bytes,
        image_pixels_max: bounds.pixels,
        ..settings()
    };
    let mut workshop = Mocks::workshop(Rc::clone(&edge));
    workshop.stages.ingestion = Rc::new(Watched {
        inner: Ingestion {
            settings,
            segmenter: Rc::new(WholeImage),
        },
        edge: Rc::clone(&edge),
    });
    workshop.stages.calibration = Rc::new(Calibration {
        settings,
        conditions: conditions(),
        solver: Rc::new(DefaultSolver {
            settings,
            conditions: conditions(),
            sensors: QualifiedSensors::default(),
        }),
    });
    workshop.decoder = Rc::new(Commanded { edge });
    workshop
}

/// Where a camera sees the corners of a square of `side` millimetres that is turned by `degrees` and whose middle lies 30 mm before it. The camera has the focal length that the metadata of the fixtures gives, 50 mm in 35 mm film, for their 48 by 32 pixels.
#[must_use]
pub fn seen_square(degrees: f64, side: f64, shift: [f64; 2]) -> [[f64; 2]; 4] {
    let turned = rotation([0.0, degrees.to_radians(), 0.0]);
    let camera = Camera {
        rotation: turned,
        translation: [0.0, 0.0, 30.0],
        focal: 50.0 * 48.0_f64.hypot(32.0) / 43.266_615_305_567_87,
        centre: [24.0, 16.0],
    };
    let half = side / 2.0;
    [[-half, -half], [half, -half], [half, half], [-half, half]]
        .map(|[x, y]| camera.project([x + shift[0], y + shift[1], 0.0]))
}

/// Takes the whole image for the object.
pub struct WholeImage;

impl Component for WholeImage {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "whole-image".to_owned(),
            contract: contract_version(ComponentKind::Segmenter),
        }
    }
}

impl Segmenter for WholeImage {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        _: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        Box::pin(async move {
            let raw = read_artefact(context, image.image).await?;
            let shape = image.pixels.shape[..2].to_vec();
            let mut writer = context.create().await?;
            for _ in 0..shape[0] {
                writer.append(&vec![255; shape[1] as usize]).await?;
            }
            let coverage = ArrayRef {
                address: writer.finish().await?,
                element: ElementType::U8,
                shape,
            };
            write_artefact(
                context,
                &Mask {
                    image: raw.image,
                    coverage,
                },
            )
            .await
        })
    }
}

/// Writes what became of each image to the log.
struct Watched {
    inner: Ingestion,
    edge: Rc<dyn Edge>,
}

impl Watched {
    async fn report(
        &self,
        context: &dyn StageContext,
        output: &IngestionOutput,
    ) -> Result<(), StageError> {
        for accepted in &output.accepted {
            let raw = read_artefact(context, *accepted).await?;
            self.edge.log(&format!(
                "accepted {} {}x{} {}",
                raw.display_name,
                raw.width,
                raw.height,
                raw.mark()
            ));
        }
        for rejected in &output.rejected {
            let rejected = read_artefact(context, *rejected).await?;
            self.edge.log(&format!(
                "rejected {}: {}",
                rejected.display_name, rejected.reason
            ));
        }
        Ok(())
    }
}

impl IngestionStage for Watched {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, input: &IngestionInput, configuration: &Configuration) -> StageDeclaration {
        self.inner.declare(input, configuration)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a IngestionInput,
    ) -> LocalFuture<'a, Result<IngestionOutput, StageError>> {
        Box::pin(async move {
            let tier = context.configuration().memory_tier.name();
            self.edge
                .log(&format!("ingest {tier} {} images", input.images.len()));
            let output = self.inner.run(context, input).await?;
            self.report(context, &output).await?;
            Ok(output)
        })
    }
}

struct Commanded {
    edge: Rc<dyn Edge>,
}

impl ImageDecoder for Commanded {
    fn decode<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<ContentAddress, StageError>> {
        Box::pin(async move {
            let bytes = read_all(context, image).await?;
            let command = bytes
                .windows(COMMAND.len())
                .rposition(|window| window == COMMAND);
            let command = command
                .map(|at| String::from_utf8_lossy(&bytes[at + COMMAND.len()..]).into_owned());
            drop(bytes);
            let command = command.unwrap_or_default();
            let tier = context.configuration().memory_tier.name();
            self.edge.log(&format!("decode {tier} [{command}]"));
            Mocks::obey(Rc::clone(&self.edge), context, &command).await?;
            let pixels = Decoder.decode(context, image).await?;
            let digest = Sha256.digest(&read_all(context, pixels).await?).await;
            let digest = digest.map_err(StageError::Artefact)?;
            self.edge
                .log(&format!("pixels {}", ContentAddress::from_digest(digest)));
            Ok(pixels)
        })
    }
}
