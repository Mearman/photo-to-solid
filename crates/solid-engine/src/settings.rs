//! The thresholds that the engine reads from `configs/limits.json`.

use core_contracts::limits::{LimitError, LimitValue, Limits};
use core_contracts::schema::PrinterThresholds;

/// The tolerances of the topological gate, in units of the diagonal of the bounds (`A-012`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateLimits {
    /// The shortest edge, and the distance within which two vertices are the same.
    pub edge_min: f64,
    /// The smallest face, in units of the squared diagonal.
    pub area_min: f64,
    /// The smallest volume, in units of the cubed diagonal.
    pub volume_min: f64,
    /// The largest turn between neighbouring faces in degrees.
    pub fold_angle_max: f64,
}

/// Every threshold of the fourth stage and of printable export.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidLimits {
    /// The tolerances of the gate.
    pub gate: GateLimits,
    /// How far repair may move a surface or a tag, in units of the diagonal.
    pub repair_deviation_max: f64,
    /// The widest spacing of the points at which a tag is tested, in units of the diagonal.
    pub support_depth_max: f64,
    /// The height above the plate within which a face is in contact, in units of the diagonal.
    pub contact_epsilon: f64,
    /// The widest spacing of thickness samples, in units of the smallest wall.
    pub wall_spacing_max: f64,
    /// The largest error of a thickness sample, in units of the smallest wall.
    pub wall_error_max: f64,
    /// The largest error of a height of relief integration, in units of the diagonal.
    pub relief_error_max: f64,
    /// The largest buffer of a printable export in bytes.
    pub export_buffer_max: u64,
    /// The printer thresholds of a user who has set none.
    pub printer: PrinterThresholds,
}

impl SolidLimits {
    /// Reads the thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one is missing or in another unit.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        let build_volume = match &limits.get("build_volume")?.value {
            LimitValue::Vector(sides) => <[f64; 3]>::try_from(sides.as_slice()).ok(),
            LimitValue::Scalar(_) => None,
        };
        Ok(Self {
            gate: GateLimits {
                edge_min: limits.scalar("edge_min", "D")?,
                area_min: limits.scalar("area_min", "D^2")?,
                volume_min: limits.scalar("volume_min", "D^3")?,
                fold_angle_max: limits.scalar("fold_angle_max", "degrees")?,
            },
            repair_deviation_max: limits.scalar("repair_deviation_max", "D")?,
            support_depth_max: limits.scalar("support_depth_max", "D")?,
            contact_epsilon: limits.scalar("contact_epsilon", "D")?,
            wall_spacing_max: limits.scalar("wall_spacing_max", "wall_min")?,
            wall_error_max: limits.scalar("wall_error_max", "wall_min")?,
            relief_error_max: limits.scalar("relief_error_max", "D")?,
            export_buffer_max: limits.scalar("export_buffer_max", "bytes")? as u64,
            printer: PrinterThresholds {
                wall_min: limits.scalar("wall_min", "mm")?,
                overhang_max: limits.scalar("overhang_max", "degrees from vertical")?,
                components_max: limits.scalar("components_max", "body")? as u32,
                topple_min: limits.scalar("topple_min", "degrees")?,
                build_volume: build_volume
                    .ok_or_else(|| LimitError::of("build_volume is not three numbers"))?,
            },
        })
    }
}
