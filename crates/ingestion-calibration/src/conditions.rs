//! The capture conditions in which each type of signal keeps its accuracy, as measured on the fixtures (`A-089`).

use std::fmt;

use serde::{Deserialize, Serialize};

/// The share of a limit that the arithmetic of a measured condition may lose.
const ROUNDING: f64 = 1e-6;

/// The type of signal that a condition belongs to. Endpoints marked on photographs and those picked on the object are judged apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JudgedType {
    /// Endpoints marked on two posed views.
    MarkedMeasurement,
    /// Endpoints picked on the reconstructed object.
    PickedMeasurement,
    /// A printed target.
    PrintedTarget,
    /// A depth prior, whose conditions are the ranges of its sensor's record.
    DepthPrior,
}

/// A measurable condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Condition {
    /// The length in pixels of a target's shortest side, or of the line between two endpoints, in the view that shows it shortest.
    SpanPx,
    /// The tilt in degrees of a target, or of the line between picked endpoints against the image plane, in the view that shows it steepest.
    TiltDegrees,
    /// The contrast of a target in the photograph that shows it faintest.
    Contrast,
    /// The angle in degrees between the views that hold the signal, for the two that lie farthest apart.
    ViewAngleDegrees,
}

impl Condition {
    const fn describe(self) -> &'static str {
        match self {
            Self::SpanPx => "length in the photo in pixels",
            Self::TiltDegrees => "slant in degrees",
            Self::Contrast => "contrast",
            Self::ViewAngleDegrees => "angle between the photos in degrees",
        }
    }
}

/// A condition as the application measures it. Its ends are marked or detected, so it is known only to within an error, and a signal whose true condition may lie in the range is not refused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    /// The condition.
    pub condition: Condition,
    /// The measured value.
    pub value: f64,
    /// The most by which it may be off.
    pub error: f64,
}

impl Seen {
    /// A value without an error.
    #[must_use]
    pub const fn exact(condition: Condition, value: f64) -> Self {
        Self {
            condition,
            value,
            error: 0.0,
        }
    }

    /// The length in pixels between two points that are each off by up to `off` pixels.
    #[must_use]
    pub const fn span(value: f64, off: f64) -> Self {
        Self {
            condition: Condition::SpanPx,
            value,
            error: 2.0 * off,
        }
    }

    /// The slant in degrees of a line or square that is `span` pixels long between points that are each off by up to `off` pixels. Its foreshortening is the cosine of the slant, so the slant is the less certain the smaller it is.
    #[must_use]
    pub fn tilt(value: f64, span: f64, off: f64) -> Self {
        let foreshortened = value.to_radians().sin();
        let error = (2.0 * off / span / foreshortened).to_degrees();
        Self {
            condition: Condition::TiltDegrees,
            value,
            error: if error.is_finite() {
                error.min(90.0)
            } else {
                0.0
            },
        }
    }

    /// The angle in degrees between two views of something `span` pixels long whose middle is off by up to `off` pixels.
    #[must_use]
    pub fn between(value: f64, span: f64, off: f64) -> Self {
        Self {
            condition: Condition::ViewAngleDegrees,
            value,
            error: (off / span).to_degrees(),
        }
    }

    /// A contrast, whose brightnesses are each known to a step.
    #[must_use]
    pub fn contrast(value: f64) -> Self {
        Self {
            condition: Condition::Contrast,
            value,
            error: 1.0 / f64::from(u8::MAX),
        }
    }
}

/// A fixture at a limit, with the error that was measured there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measured {
    /// The fixture's name in the manifest.
    pub fixture: String,
    /// The relative error of its known dimension.
    pub error: f64,
}

/// One end of an accepted range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bound {
    /// The last accepted value.
    pub value: f64,
    /// The fixtures at that value.
    pub measured: Vec<Measured>,
}

/// The accepted range of one condition. An end that is missing is not limited.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptedRange {
    /// The type of signal.
    pub signal: JudgedType,
    /// The condition.
    pub condition: Condition,
    /// The least accepted value.
    #[serde(default)]
    pub least: Option<Bound>,
    /// The greatest accepted value.
    #[serde(default)]
    pub greatest: Option<Bound>,
}

/// The file `configs/calibration_conditions.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptedConditions {
    /// Every range.
    pub ranges: Vec<AcceptedRange>,
}

/// Text that holds no accepted ranges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidConditions(String);

impl fmt::Display for InvalidConditions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the accepted conditions: {}", self.0)
    }
}

impl std::error::Error for InvalidConditions {}

impl AcceptedConditions {
    /// Parses the text of the file.
    ///
    /// # Errors
    /// Returns [`InvalidConditions`] if it has another form.
    pub fn parse(text: &str) -> Result<Self, InvalidConditions> {
        serde_json::from_str(text).map_err(|error| InvalidConditions(error.to_string()))
    }

    /// Checks the conditions of a signal, and returns the guidance for the first one that lies outside its range.
    ///
    /// # Errors
    /// Returns what the user can do instead.
    pub fn check(&self, signal: JudgedType, conditions: &[Seen]) -> Result<(), String> {
        for Seen {
            condition,
            value,
            error,
        } in conditions
        {
            let own = self
                .ranges
                .iter()
                .filter(|range| range.signal == signal && range.condition == *condition);
            for range in own {
                let short = range
                    .least
                    .as_ref()
                    .filter(|bound| *value + *error < bound.value * (1.0 - ROUNDING));
                let long = range
                    .greatest
                    .as_ref()
                    .filter(|bound| *value - *error > bound.value * (1.0 + ROUNDING));
                let (bound, word) = match (short, long) {
                    (Some(bound), _) => (bound, "at least"),
                    (None, Some(bound)) => (bound, "at most"),
                    (None, None) => continue,
                };
                return Err(format!(
                    "its {} is {value:.4}, and {word} {} is accurate enough: take the photo again, or measure the object by hand",
                    condition.describe(),
                    bound.value
                ));
            }
        }
        Ok(())
    }
}
