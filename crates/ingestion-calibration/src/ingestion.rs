//! The first stage: accepts or refuses each image, and masks the object in it.

use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::ArtefactRef;
use core_contracts::component::Segmenter;
use core_contracts::ladder::Configuration;
use core_contracts::names::StageKind;
use core_contracts::schema::{ClickPrompts, Diagnostic, RawInput, RejectedInput};
use core_contracts::stage::{
    IngestionInput, IngestionOutput, IngestionStage, PeakEstimate, Progress, STAGE_CONTRACT,
    StageContext, StageDeclaration, StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;

use crate::decode::CHANNELS;
use crate::header::{Encoding, Header, Probe, probe};
use crate::masking::{WORKING_SIDE, mask};
use crate::metadata;
use crate::settings::Settings;

/// The size in bytes of the most that the stage itself reads at once, a chunk of the store and what is left of the one before it.
const READING: u64 = 16 << 20;

/// The first stage.
pub struct Ingestion {
    /// The thresholds.
    pub settings: Settings,
    /// What masks the object.
    pub segmenter: Rc<dyn Segmenter>,
}

/// What came of one submitted image before it was decoded.
enum Screened {
    Sound(Header, metadata::LensMetadata),
    Refused(String),
}

impl Ingestion {
    /// Reads as much of a file as its header takes, and refuses it without allocating anything for its pixels.
    async fn screen(
        &self,
        context: &dyn StageContext,
        raw: &RawInput,
    ) -> Result<Screened, StageError> {
        let size = context.size(raw.image).await?;
        if size > self.settings.image_bytes_max {
            return Ok(Screened::Refused(format!(
                "the file has {size} bytes, and at most {} are accepted",
                self.settings.image_bytes_max
            )));
        }
        let mut bytes = Vec::new();
        let mut index = 0;
        while let Some(chunk) = context.read_chunk(raw.image, index).await? {
            bytes.extend_from_slice(&chunk);
            index += 1;
            match probe(&bytes, bytes.len() as u64 == size) {
                Ok(Probe::Incomplete) => {}
                Err(refusal) => return Ok(Screened::Refused(refusal.to_string())),
                Ok(Probe::Header(header)) if header.pixels() > self.settings.image_pixels_max => {
                    return Ok(Screened::Refused(format!(
                        "the image has {} pixels, and at most {} are accepted",
                        header.pixels(),
                        self.settings.image_pixels_max
                    )));
                }
                Ok(Probe::Header(header)) => {
                    if header.encoding != Encoding::Jpeg {
                        // Only JPEG keeps its metadata ahead of the pixels.
                        while let Some(chunk) = context.read_chunk(raw.image, index).await? {
                            bytes.extend_from_slice(&chunk);
                            index += 1;
                        }
                    }
                    return Ok(Screened::Sound(header, metadata::read(&bytes, &header)));
                }
            }
        }
        Ok(Screened::Refused("the image is empty".to_owned()))
    }

    async fn ingest(
        &self,
        context: &dyn StageContext,
        input: &IngestionInput,
    ) -> Result<IngestionOutput, StageError> {
        let clicks = match input.clicks {
            Some(clicks) => read_artefact(context, clicks).await?,
            None => ClickPrompts { clicks: Vec::new() },
        };
        let mut output = IngestionOutput {
            accepted: Vec::new(),
            rejected: Vec::new(),
            masks: Vec::new(),
        };
        let mut reasons = Vec::new();
        for image in &input.images {
            if context.is_cancelled() {
                return Err(StageError::Cancelled);
            }
            let raw = read_artefact(context, *image).await?;
            let encoded = context.size(raw.image).await?;
            context.admit(planned(encoded, 0))?;
            let decoded = match self.screen(context, &raw).await? {
                Screened::Refused(reason) => Err(reason),
                Screened::Sound(header, lens) => {
                    let decoded = context.decode(raw.image).await?;
                    // An image that its decoder refuses is left out, and only one that it took needs the copies for the segmenter.
                    if decoded.is_ok() {
                        context.admit(planned(encoded, header.pixels()))?;
                    }
                    decoded.map(|pixels| (header, lens, pixels))
                }
            };
            context.work_unit_done();
            let (header, lens, pixels) = match decoded {
                Ok(decoded) => decoded,
                Err(reason) => {
                    reasons.push(format!("{}: {reason}", raw.display_name));
                    let rejected = RejectedInput {
                        image: raw.image,
                        display_name: raw.display_name,
                        reason,
                    };
                    output
                        .rejected
                        .push(write_artefact(context, &rejected).await?);
                    continue;
                }
            };
            if context.size(pixels).await? != CHANNELS as u64 * header.pixels() {
                return Err(StageError::Artefact(
                    "the decoder gave an image of another size".to_owned(),
                ));
            }
            // What the caller stated about the file is replaced by what the file states.
            let accepted = RawInput {
                width: header.width,
                height: header.height,
                focal_length_px: lens.focal_length_px,
                subject_distance_m: lens.subject_distance_m,
                ..raw
            };
            let reference: ArtefactRef<RawInput> = write_artefact(context, &accepted).await?;
            output.masks.push(
                mask(
                    context,
                    self.segmenter.as_ref(),
                    reference,
                    &accepted,
                    pixels,
                    &clicks.clicks,
                )
                .await?,
            );
            output.accepted.push(reference);
            context.work_unit_done();
        }
        if output.accepted.is_empty() {
            let reason = if reasons.is_empty() {
                "no image was submitted".to_owned()
            } else {
                reasons.join("\n")
            };
            return Err(StageError::Diagnosed(Diagnostic {
                stage: StageKind::Ingestion,
                reason,
                subject: None,
            }));
        }
        Ok(output)
    }
}

/// The bytes of an image as the segmenter sees it.
const COPY: u64 = (WORKING_SIDE as u64).pow(2) * CHANNELS as u64;

/// What the stage holds at most for an encoded file of this size with so many pixels: the file, what the store reads of it at once, and four images for the segmenter, which sees no more than its working size.
fn planned(encoded: u64, pixels: u64) -> u64 {
    let copy = pixels.saturating_mul(CHANNELS as u64).min(COPY);
    encoded + READING.min(encoded) + 4 * copy
}

impl IngestionStage for Ingestion {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, input: &IngestionInput, _: &Configuration) -> StageDeclaration {
        // The input names its images by address, so their number is all that is known before they are read. Each image is decoded in a boundary with an estimate of its own.
        let images = (input.images.len() as u64).max(1);
        StageDeclaration {
            peak: PeakEstimate {
                bytes: planned(self.settings.image_bytes_max, u64::MAX),
                derivation: format!(
                    "an encoded file of {} bytes, whose metadata may stand at its end, {READING} bytes of the store, and four images of {COPY} bytes for the segmenter",
                    self.settings.image_bytes_max
                ),
            },
            work: images * COPY,
            progress: Progress::WorkUnits {
                expected: 2 * images,
            },
        }
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a IngestionInput,
    ) -> LocalFuture<'a, Result<IngestionOutput, StageError>> {
        Box::pin(self.ingest(context, input))
    }
}
