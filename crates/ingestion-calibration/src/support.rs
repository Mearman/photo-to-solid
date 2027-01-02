//! Which depth sensors are qualified, from the evidence records of `configs/support_matrix.json` (`A-090`, `A-120`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use core_contracts::artefact::ContentAddress;
use serde::{Deserialize, Serialize};

/// The surfaces that an accuracy run must include.
pub const SURFACES: [&str; 3] = ["matt", "glossy", "dark"];
/// The check that a record of a depth sensor must have passed.
pub const ACCURACY_CHECK: &str = "A-089";

/// What a qualification run measured at one interval of ranges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeBound {
    /// The nearest range in millimetres.
    pub from: f64,
    /// The farthest range in millimetres.
    pub to: f64,
    /// The largest error of a known dimension in millimetres, over all surfaces.
    pub bound: f64,
    /// The largest dimension in millimetres that the run measured there. The bound says nothing of a larger object.
    pub dimension_max: f64,
}

/// The accuracy of one depth-sensor model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SensorAccuracy {
    /// The model that the operating system names.
    pub sensor_model: String,
    /// The surfaces that the run included.
    pub surfaces: Vec<String>,
    /// The bound at each interval of ranges.
    pub ranges: Vec<RangeBound>,
}

/// One evidence record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvidenceRecord {
    /// The class that the record is for.
    pub class: String,
    /// The digest of the build that ran.
    pub build_digest: ContentAddress,
    /// The host.
    pub host: String,
    /// The date.
    pub date: String,
    /// The claims whose checks passed.
    pub passing_checks: Vec<String>,
    /// Whether an emulator or simulator took the place of the device.
    pub emulated: bool,
    /// What the record says of a depth sensor.
    #[serde(default)]
    pub sensor: Option<SensorAccuracy>,
    /// Every other field, so that the digest covers it too.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// The file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportMatrix {
    /// Every record.
    pub records: Vec<EvidenceRecord>,
}

/// Text that is no support matrix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidMatrix(String);

impl fmt::Display for InvalidMatrix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the support matrix: {}", self.0)
    }
}

impl std::error::Error for InvalidMatrix {}

/// The records of the committed matrix that count in this build.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QualifiedSensors {
    sensors: Vec<SensorAccuracy>,
}

impl SupportMatrix {
    /// Parses the text of `configs/support_matrix.json`.
    ///
    /// # Errors
    /// Returns [`InvalidMatrix`] if the text has another form.
    pub fn parse(text: &str) -> Result<Self, InvalidMatrix> {
        serde_json::from_str(text).map_err(|error| InvalidMatrix(error.to_string()))
    }

    /// The depth sensors whose record counts: an approved one, for this build, of a real device, whose accuracy run is complete.
    ///
    /// `approved` holds the digest of each record that a maintainer has approved, over the bytes that [`EvidenceRecord::canonical`] gives. The release build makes that list, and without it no record counts. `digest` is SHA-256.
    #[must_use]
    pub fn qualified(
        &self,
        approved: &BTreeSet<ContentAddress>,
        build: ContentAddress,
        digest: impl Fn(&[u8]) -> ContentAddress,
    ) -> QualifiedSensors {
        let counting = self.records.iter().filter(|record| {
            let known = record
                .canonical()
                .is_some_and(|bytes| approved.contains(&digest(&bytes)));
            known
                && record.build_digest == build
                && !record.emulated
                && record
                    .passing_checks
                    .iter()
                    .any(|check| check == ACCURACY_CHECK)
        });
        QualifiedSensors::of(
            counting
                .filter_map(|record| record.sensor.clone())
                .collect(),
        )
    }
}

impl EvidenceRecord {
    /// The bytes whose digest names the record in the list of approved ones, or `None` for a record that cannot be written, such as one with a number that is none.
    #[must_use]
    pub fn canonical(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(self).ok()
    }
}

impl SensorAccuracy {
    fn is_complete(&self) -> bool {
        let surfaces = SURFACES
            .iter()
            .all(|surface| self.surfaces.iter().any(|own| own == surface));
        let sound = |range: &RangeBound| {
            let numbers = [range.from, range.to, range.bound, range.dimension_max];
            numbers
                .iter()
                .all(|number| number.is_finite() && *number >= 0.0)
                && range.from <= range.to
        };
        surfaces && !self.ranges.is_empty() && self.ranges.iter().all(sound)
    }
}

impl QualifiedSensors {
    /// The given accuracies, incomplete ones left out. Only [`SupportMatrix::qualified`] knows whether a record counts, so a caller that has a matrix uses that.
    #[must_use]
    pub fn of(sensors: Vec<SensorAccuracy>) -> Self {
        let complete = sensors.into_iter().filter(SensorAccuracy::is_complete);
        Self {
            sensors: complete.collect(),
        }
    }

    /// The accuracy of a sensor model, if it is qualified.
    #[must_use]
    pub fn accuracy(&self, model: &str) -> Option<&SensorAccuracy> {
        self.sensors
            .iter()
            .find(|sensor| sensor.sensor_model == model)
    }

    /// Whether no sensor is qualified.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.sensors.is_empty()
    }
}
