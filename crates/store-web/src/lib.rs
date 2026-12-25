//! The browser adapters of the store's traits (`A-027`, `A-059`, `A-113`).
//!
//! Everything runs in dedicated workers, the only place where a browser offers synchronous file handles. On any other target the crate is empty.
#![cfg(target_family = "wasm")]

mod database;
pub mod delivery;
pub mod digest;
mod files;
mod js;
pub mod locks;
pub mod storage;

pub use js::{reason, take_held_peak};
