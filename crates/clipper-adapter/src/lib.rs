//! Offsets and Booleans of plane polygons by `Clipper2` 2.0.1 (`A-135`): the vendored C++ library on native hosts, and the module of the package `clipper2-wasm` in browsers.
//!
//! Coordinates are whole numbers, as the library computes with them, so native and browser results are equal to the last digit wherever the library rounds alike.

#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(target_family = "wasm")]
mod web;

#[cfg(not(target_family = "wasm"))]
pub use native::Clipper;
#[cfg(target_family = "wasm")]
pub use web::Clipper;

/// Closed polygons. Outer ones run anticlockwise and holes clockwise.
pub type Paths = Vec<Vec<[i64; 2]>>;

/// How two sets of polygons are combined. Where polygons overlap, a point is inside if they wind round it at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// What both cover.
    Intersection,
    /// What either covers.
    Union,
    /// What only the first covers.
    Difference,
}

/// How an offset turns round a corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Join {
    /// By an arc whose chords lie no farther than this from it.
    Round(f64),
    /// By a point, as long as it lies no farther than this many offsets away, and squarely otherwise.
    Miter(f64),
}

/// Why the library gave no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the offset kernel refused the polygons: {}", self.0)
    }
}

impl std::error::Error for Refusal {}

/// The largest coordinate that the library computes with exactly.
const COORDINATE_MAX: i64 = i64::MAX / 4;

/// Checks that every coordinate is one that the library computes with.
fn check(paths: &Paths) -> Result<(), Refusal> {
    let fits = |part: &i64| part.unsigned_abs() <= COORDINATE_MAX as u64;
    if paths.iter().flatten().flatten().all(fits) {
        return Ok(());
    }
    Err(Refusal("a coordinate is too large".to_owned()))
}
