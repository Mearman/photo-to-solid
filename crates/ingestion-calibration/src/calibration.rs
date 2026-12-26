//! The second stage: finds what camera poses a printed target gives, and has the solver judge the scale signals.

use std::collections::BTreeMap;
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::component::{CalibrationEvidence, CalibrationSolver};
use core_contracts::ladder::Configuration;
use core_contracts::schema::{CalibrationSignal, CameraPose, CameraPoses, RawInput, SignalReading};
use core_contracts::stage::{
    CalibrationInput, CalibrationOutput, CalibrationStage, PeakEstimate, Progress, STAGE_CONTRACT,
    StageContext, StageDeclaration, StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;

use crate::conditions::AcceptedConditions;
use crate::focal::focal_length;
use crate::settings::Settings;
use crate::signals::{Rules, target_frame};
use crate::solver::targets;
use crate::support::QualifiedSensors;

/// What the stage plans for each image and signal: their records, and one row of a mask at a time.
const PER_ITEM: u64 = 16 << 20;

/// The second stage.
pub struct Calibration {
    /// The thresholds.
    pub settings: Settings,
    /// The accepted capture conditions.
    pub conditions: AcceptedConditions,
    /// What judges the signals.
    pub solver: Rc<dyn CalibrationSolver>,
}

/// The focal length of each image, from its metadata or else from a target that it shows (`A-176`).
#[must_use]
pub fn focal_lengths(
    settings: &Settings,
    images: &[RawInput],
    signals: &[CalibrationSignal],
) -> BTreeMap<ContentAddress, f64> {
    let mut found = BTreeMap::new();
    for raw in images {
        let stated = raw
            .focal_length_px
            .filter(|focal| focal.is_finite() && *focal > 0.0);
        let centre = [f64::from(raw.width) / 2.0, f64::from(raw.height) / 2.0];
        let mut shown = signals.iter().filter_map(|signal| match &signal.reading {
            SignalReading::Target {
                corners, bow_px, ..
            } if corners.iter().all(|corner| corner.image == raw.image) => {
                let corners = corners.each_ref().map(|corner| corner.position);
                focal_length(
                    &corners,
                    *bow_px,
                    centre,
                    settings.corner_error_max,
                    settings.focal_error_max,
                )
                .ok()
            }
            _ => None,
        });
        if let Some(focal) = stated.or_else(|| shown.next()) {
            found.insert(raw.image, focal);
        }
    }
    found
}

impl Calibration {
    /// The poses that the first usable target gives, or `None` where no target gives any.
    fn poses(&self, images: &[RawInput], signals: &[CalibrationSignal]) -> Option<CameraPoses> {
        let focal = focal_lengths(&self.settings, images, signals);
        let sizes = images
            .iter()
            .map(|raw| (raw.image, [f64::from(raw.width), f64::from(raw.height)]))
            .collect();
        let sensors = QualifiedSensors::default();
        let rules = Rules {
            settings: &self.settings,
            conditions: &self.conditions,
            sensors: &sensors,
        };
        let targets = targets(signals);
        let mut frames = targets.iter().filter_map(|((family, _, side), views)| {
            target_frame(rules, &sizes, &focal, family, f64::from_bits(*side), views).ok()
        });
        let cameras = frames.next()?;
        let views = cameras.iter().map(|(image, camera)| CameraPose {
            image: *image,
            rotation: camera.rotation,
            translation: camera.translation,
            focal_length_px: camera.focal,
            principal_point: camera.centre,
            reprojection_error_px: None,
        });
        let unregistered = images
            .iter()
            .map(|raw| raw.image)
            .filter(|image| !cameras.contains_key(image));
        Some(CameraPoses {
            views: views.collect(),
            unregistered: unregistered.collect(),
        })
    }

    async fn calibrate(
        &self,
        context: &dyn StageContext,
        input: &CalibrationInput,
    ) -> Result<CalibrationOutput, StageError> {
        let mut images = Vec::with_capacity(input.images.len());
        for image in &input.images {
            images.push(read_artefact(context, *image).await?);
        }
        let mut signals = Vec::with_capacity(input.signals.len());
        for signal in &input.signals {
            signals.push(read_artefact(context, *signal).await?);
        }
        let poses = match self.poses(&images, &signals) {
            Some(poses) => Some(write_artefact(context, &poses).await?),
            None => None,
        };
        let evidence = CalibrationEvidence {
            images: input.images.clone(),
            masks: input.masks.clone(),
            poses,
            object: None,
        };
        let calibration = self
            .solver
            .solve(context, &input.signals, &evidence)
            .await?;
        Ok(CalibrationOutput { poses, calibration })
    }
}

impl CalibrationStage for Calibration {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, input: &CalibrationInput, _: &Configuration) -> StageDeclaration {
        let items = (input.images.len() + input.signals.len()).max(1) as u64;
        StageDeclaration {
            peak: PeakEstimate {
                bytes: PER_ITEM * items,
                derivation: format!(
                    "{PER_ITEM} bytes for the records and rows of each of {items} images and signals"
                ),
            },
            work: 1_000_000 * items,
            progress: Progress::WorkUnits {
                expected: input.signals.len().max(1) as u64,
            },
        }
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a CalibrationInput,
    ) -> LocalFuture<'a, Result<CalibrationOutput, StageError>> {
        Box::pin(self.calibrate(context, input))
    }
}
