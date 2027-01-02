//! The thresholds that this crate decides by.

use core_contracts::limits::{LimitError, Limits};

/// The thresholds of `configs/limits.json` that ingestion and calibration apply.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `image_bytes_max`.
    pub image_bytes_max: u64,
    /// `image_pixels_max`.
    pub image_pixels_max: u64,
    /// `scale_error_max`.
    pub scale_error_max: f64,
    /// `scale_conflict_max`.
    pub scale_conflict_max: f64,
    /// `measurement_span_min`.
    pub measurement_span_min: f64,
    /// `corner_error_max` in pixels.
    pub corner_error_max: f64,
    /// `mark_error_max` in pixels.
    pub mark_error_max: f64,
    /// `focal_error_max`.
    pub focal_error_max: f64,
}

impl Settings {
    /// Reads the thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one of them is missing or in another unit.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        Ok(Self {
            // Both are whole numbers far below the point at which a float loses one.
            image_bytes_max: limits.scalar("image_bytes_max", "bytes")? as u64,
            image_pixels_max: limits.scalar("image_pixels_max", "pixels")? as u64,
            scale_error_max: limits.scalar("scale_error_max", "ratio")?,
            scale_conflict_max: limits.scalar("scale_conflict_max", "ratio")?,
            measurement_span_min: limits.scalar("measurement_span_min", "ratio")?,
            corner_error_max: limits.scalar("corner_error_max", "pixels")?,
            mark_error_max: limits.scalar("mark_error_max", "pixels")?,
            focal_error_max: limits.scalar("focal_error_max", "ratio")?,
        })
    }
}
