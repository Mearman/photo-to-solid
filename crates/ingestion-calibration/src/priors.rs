//! Checks the depth and pose priors of native sensors, and takes a scale from the depth of a qualified one (`A-038`, `A-090`).

use core_contracts::artefact::ContentAddress;
use core_contracts::names::ElementType;
use core_contracts::schema::{CameraPose, DepthPrior, SignalDecision};

use crate::geometry::{Camera, Shape};
use crate::settings::Settings;
use crate::signals::refused;
use crate::support::{QualifiedSensors, SensorAccuracy};

/// The object's mask at the size of a depth image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    /// The width in readings.
    pub width: usize,
    /// The height in readings.
    pub height: usize,
    /// Whether each reading lies on the object, row by row.
    pub inside: Vec<bool>,
}

impl Coverage {
    fn at(&self, row: usize, column: usize) -> bool {
        self.inside[row * self.width + column]
    }

    /// Whether a reading lies on the object and not directly next to its edge. The border of the image counts as an edge, since nobody knows what lies beyond it.
    fn counts(&self, row: usize, column: usize) -> bool {
        let inner = (1..self.height.saturating_sub(1)).contains(&row)
            && (1..self.width.saturating_sub(1)).contains(&column);
        inner
            && (row - 1..=row + 1)
                .all(|row| (column - 1..=column + 1).all(|column| self.at(row, column)))
    }

    /// The greatest distance between two readings of the mask, by the outermost ones of each row.
    fn diameter(&self) -> f64 {
        let rows = (0..self.height).filter_map(|row| {
            let mut inside = (0..self.width).filter(|column| self.at(row, *column));
            let first = inside.next()?;
            Some((
                row as f64,
                first as f64,
                inside.next_back().unwrap_or(first) as f64,
            ))
        });
        let rows: Vec<_> = rows.collect();
        let mut most = 0.0_f64;
        for (index, a) in rows.iter().enumerate() {
            for b in &rows[index..] {
                // From the outer edge of one reading to that of the other.
                let across = (b.2 - a.1).abs().max((a.2 - b.1).abs()) + 1.0;
                most = most.max(across.hypot(b.0 - a.0 + 1.0));
            }
        }
        most
    }
}

/// A depth prior read into memory. A reading that is not finite and positive is unmeasured.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthView {
    /// The prior.
    pub prior: DepthPrior,
    /// The readings in metres, row by row, as many as the mask has.
    pub readings: Vec<f32>,
    /// The object's mask at the same size.
    pub mask: Coverage,
}

/// A reading that counts, with its place and its range in millimetres.
struct Counted {
    row: usize,
    column: usize,
    range: f64,
}

impl DepthView {
    fn counted(&self) -> Vec<Counted> {
        let mut counted = Vec::new();
        for row in 0..self.mask.height {
            for column in 0..self.mask.width {
                let range = f64::from(self.readings[row * self.mask.width + column]) * 1000.0;
                if self.mask.counts(row, column) && range.is_finite() && range > 0.0 {
                    counted.push(Counted { row, column, range });
                }
            }
        }
        counted
    }
}

/// Checks that a prior can be used at all, for scale or to guide reconstruction.
///
/// # Errors
/// Returns what is missing.
pub fn check_depth(prior: &DepthPrior) -> Result<(), String> {
    if prior.sensor_model.trim().is_empty() {
        return Err("the depth prior names no sensor model".to_owned());
    }
    if !prior.focal_length_px.is_finite() || prior.focal_length_px <= 0.0 {
        return Err("the depth prior gives no focal length for its depth image".to_owned());
    }
    Ok(())
}

/// Checks the pose that a sensor reports.
#[must_use]
pub fn sound_pose(pose: &CameraPose) -> bool {
    Camera::of(pose).is_some()
}

fn qualified(
    settings: &Settings,
    accuracy: &SensorAccuracy,
    view: &DepthView,
    counted: &[Counted],
) -> Result<(), String> {
    let model = &view.prior.sensor_model;
    let nearest = counted
        .iter()
        .map(|reading| reading.range)
        .fold(f64::INFINITY, f64::min);
    let size = view.mask.diameter() / view.prior.focal_length_px * nearest;
    for reading in counted {
        let covering: Vec<_> = accuracy
            .ranges
            .iter()
            .filter(|range| (range.from..=range.to).contains(&reading.range))
            .collect();
        if covering.is_empty() {
            return Err(format!(
                "the accuracy of {model} is not known at {:.0} mm: set the scale by a measurement or a printed target",
                reading.range
            ));
        }
        // Where two intervals meet, both bounds hold.
        for range in covering {
            if size > range.dimension_max {
                return Err(format!(
                    "the object is larger than any on which {model} was tested at {:.0} mm: set the scale by a measurement or a printed target",
                    reading.range
                ));
            }
            if range.bound >= settings.scale_error_max * size {
                return Err(format!(
                    "{model} is not accurate enough for an object of this size: set the scale by a measurement or a printed target"
                ));
            }
        }
    }
    Ok(())
}

/// Judges a depth prior as a scale signal. `camera` is the view's pose in the reconstruction frame, whose unit the readings give in millimetres where they meet the `object`.
#[must_use]
pub fn depth(
    settings: &Settings,
    sensors: &QualifiedSensors,
    view: &DepthView,
    camera: Option<&Camera>,
    object: Option<&Shape>,
) -> SignalDecision {
    let judged = || {
        check_depth(&view.prior)?;
        if view.readings.len() != view.mask.inside.len()
            || view.mask.inside.len() != view.mask.width * view.mask.height
        {
            return Err("the depth prior has no reading for each place of its image".to_owned());
        }
        let counted = view.counted();
        if counted.is_empty() {
            return Err(
                "the depth prior has no reading on the object away from its edge".to_owned(),
            );
        }
        let model = &view.prior.sensor_model;
        let accuracy = sensors.accuracy(model);
        let accuracy = accuracy.ok_or_else(|| format!("{model} is not qualified as a source of scale: set the scale by a measurement or a printed target"))?;
        qualified(settings, accuracy, view, &counted)?;
        let (Some(camera), Some(object)) = (camera, object) else {
            return Ok(SignalDecision::Provisional {
                millimetres_per_unit: None,
            });
        };
        let own = Camera {
            focal: view.prior.focal_length_px,
            centre: [view.mask.width as f64 / 2.0, view.mask.height as f64 / 2.0],
            ..*camera
        };
        let place = own.place();
        let mut factors = Vec::with_capacity(counted.len());
        for reading in &counted {
            let ray = own.ray([reading.column as f64 + 0.5, reading.row as f64 + 0.5]);
            // The ray is one unit deep, so its multiple is the depth in units.
            factors.extend(object.meet(place, ray).map(|units| reading.range / units));
        }
        if 2 * factors.len() < counted.len() {
            return Err(
                "most readings of the depth prior do not meet the reconstructed object".to_owned(),
            );
        }
        // The middle one, so that a few readings off the surface do not move the scale.
        let middle = factors.len() / 2;
        let (_, factor, _) = factors.select_nth_unstable_by(middle, f64::total_cmp);
        Ok(SignalDecision::Accepted {
            millimetres_per_unit: *factor,
        })
    };
    judged().unwrap_or_else(refused)
}

/// What a native shell hands over for one photograph.
#[derive(Clone, Debug, PartialEq)]
pub struct SensorCapture {
    /// The depth prior, whose readings are stored already, with the pose that the sensor reports, if any.
    pub prior: DepthPrior,
    /// The readings in metres, row by row.
    pub readings: Vec<f32>,
}

/// The depth and pose sensors of a device.
pub trait SensorBridge {
    /// What the sensors saw when the photograph was taken, or `None` on a device without them.
    ///
    /// # Errors
    /// Returns the sensor's own error.
    fn capture(&self, image: ContentAddress) -> Result<Option<SensorCapture>, String>;
}

/// The priors that a job gets, and why it gets no others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ingested {
    /// The usable priors.
    pub priors: Vec<DepthPrior>,
    /// What the user is told of each photograph whose sensors failed or gave something unusable.
    pub reports: Vec<(ContentAddress, String)>,
}

/// Collects the priors of `images`. A sensor that is absent or fails, or whose prior is invalid, leaves the job to user calibration and image-derived poses, and never ends it (`A-038`). An unusable pose is left out of a prior whose depth is sound.
pub fn ingest(bridge: &dyn SensorBridge, images: &[ContentAddress]) -> Ingested {
    let mut ingested = Ingested::default();
    for image in images {
        let mut capture = match bridge.capture(*image) {
            Ok(None) => continue,
            Ok(Some(capture)) => capture,
            Err(error) => {
                ingested
                    .reports
                    .push((*image, format!("the depth sensor failed: {error}")));
                continue;
            }
        };
        if let Err(reason) = check_capture(&capture, *image) {
            ingested.reports.push((*image, reason));
            continue;
        }
        if capture
            .prior
            .pose
            .as_ref()
            .is_some_and(|pose| pose.image != *image || !sound_pose(pose))
        {
            capture.prior.pose = None;
            ingested
                .reports
                .push((*image, "the sensor's camera pose is invalid".to_owned()));
        }
        ingested.priors.push(capture.prior);
    }
    ingested
}

fn check_capture(capture: &SensorCapture, image: ContentAddress) -> Result<(), String> {
    check_depth(&capture.prior)?;
    let readings = capture.readings.len() as u64;
    let shaped = matches!(capture.prior.depth.shape[..], [height, width] if height.checked_mul(width) == Some(readings));
    if capture.prior.image != image || capture.prior.depth.element != ElementType::F32 || !shaped {
        return Err("the depth prior has no reading for each place of its image".to_owned());
    }
    if !capture
        .readings
        .iter()
        .any(|reading| reading.is_finite() && *reading > 0.0)
    {
        return Err("the depth prior has no measured reading".to_owned());
    }
    Ok(())
}
