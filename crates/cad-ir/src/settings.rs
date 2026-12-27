//! The thresholds that the compiler reads from `configs/limits.json`.

use core_contracts::limits::{LimitError, Limits};

/// Every threshold of parametric compilation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadLimits {
    /// The most features of one part, where each sketch curve counts as one.
    pub features_max: usize,
    /// The most repair retries of one compilation.
    pub repair_retries_max: usize,
    /// The distance within which two points are the same, in units of the diagonal.
    pub edge_min: f64,
    /// The smallest geometric effect of a feature, in units of the cubed diagonal.
    pub volume_min: f64,
    /// The largest distance of a chord from its curve, in units of the diagonal.
    pub tess_chord_max: f64,
    /// The largest turn between neighbouring chords in degrees.
    pub tess_angle_max: f64,
}

impl CadLimits {
    /// Reads the thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one is missing or in another unit.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        Ok(Self {
            features_max: limits.scalar("features_max", "features")? as usize,
            repair_retries_max: limits.scalar("repair_retries_max", "number")? as usize,
            edge_min: limits.scalar("edge_min", "D")?,
            volume_min: limits.scalar("volume_min", "D^3")?,
            tess_chord_max: limits.scalar("tess_chord_max", "D")?,
            tess_angle_max: limits.scalar("tess_angle_max", "degrees")?,
        })
    }
}
