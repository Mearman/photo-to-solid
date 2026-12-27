//! Exact solids by OCCT (`A-063`): the shared library in `shim/` with the libraries of OCCT that it links, loaded only when a part is exported.
//!
//! The host names the folder that holds them, so a user can put a changed library in its place (`A-016`), and a build without them has no trace of OCCT but this crate.

#[cfg(not(target_family = "wasm"))]
mod native;

#[cfg(not(target_family = "wasm"))]
pub use native::Occt;
