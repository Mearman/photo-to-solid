//! Typed access to the thresholds of `configs/limits.json`, whose text the host hands in.

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

/// The number or numbers of one threshold.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum LimitValue {
    /// A single number.
    Scalar(f64),
    /// One number for each axis.
    Vector(Vec<f64>),
}

/// One threshold.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    /// The value in `unit`. A percentage is stored as its fraction.
    pub value: LimitValue,
    /// The unit, or the quantity that the value is a multiple of.
    pub unit: String,
    /// Where the value comes from, as the architecture's table states it.
    pub basis: String,
}

/// Every threshold by its key.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct Limits(BTreeMap<String, Limit>);

/// A threshold that is absent, malformed, or not in the unit that the caller needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitError(String);

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LimitError {}

impl LimitError {
    /// An error with this reason, for a reader that needs more than a scalar.
    #[must_use]
    pub fn of(reason: &str) -> Self {
        Self(reason.to_owned())
    }
}

impl Limits {
    /// Parses the text of `configs/limits.json`.
    ///
    /// # Errors
    /// Returns [`LimitError`] if the text is not a map of thresholds.
    pub fn parse(text: &str) -> Result<Self, LimitError> {
        serde_json::from_str(text).map_err(|error| LimitError(format!("limits: {error}")))
    }

    /// Every key with its threshold, in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Limit)> {
        self.0.iter().map(|(key, limit)| (key.as_str(), limit))
    }

    /// The threshold under `key`.
    ///
    /// # Errors
    /// Returns [`LimitError`] if there is none.
    pub fn get(&self, key: &str) -> Result<&Limit, LimitError> {
        self.0
            .get(key)
            .ok_or_else(|| LimitError(format!("no threshold named {key}")))
    }

    /// The scalar under `key`, which must be stated in `unit`.
    ///
    /// # Errors
    /// Returns [`LimitError`] if the key is absent, holds a vector, or has another unit.
    pub fn scalar(&self, key: &str, unit: &str) -> Result<f64, LimitError> {
        let limit = self.get(key)?;
        match &limit.value {
            LimitValue::Scalar(value) if limit.unit == unit => Ok(*value),
            _ => Err(LimitError(format!("{key} is not one number in {unit}"))),
        }
    }
}
