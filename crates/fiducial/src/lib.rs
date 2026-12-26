//! A clean-room detector of printed scale targets (`A-158`).
//!
//! `clean-room.json` beside this crate's manifest records what it was written from.

mod candidates;
mod family;
mod image;
mod marker;
mod plane;

pub use family::{CELLS, Family};
pub use image::{GreyImage, WrongSize};
pub use marker::{Detection, detect};
pub use plane::{Homography, Point, distance, solve};
