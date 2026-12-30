//! Parametric parts as data (`A-010`): their checks and canonical form, the contour tracer, the default mesh compiler, and the trait and the export stage that every exact kernel shares (`A-146`).
//!
//! Nothing here depends on the platform. The mesh compiler reaches its Booleans through the solid kernel's contract, and an exact kernel is a value that the host hands in. No result depends on a platform's trigonometry, since every curve is divided with square roots, which all targets round alike.

pub mod blend;
pub mod canonical;
pub mod check;
pub mod compile;
pub mod compose;
pub mod contour;
pub mod decoder;
pub mod edges;
pub mod exact;
pub mod grammar;
pub mod matching;
pub mod outline;
pub mod parts;
pub mod profile;
pub mod settings;
pub mod surface;
pub mod sweep;
pub mod turn;
