//! Parametric parts with known answers, and the checks that hold a build of the compiler against them.

pub mod bench;
pub mod cases;
pub mod checks;
pub mod exact;
pub mod held;
pub mod kernel;
pub mod parts;
pub mod raster;
pub mod struck;

pub use solid_testkit::{Checked, ensure};
