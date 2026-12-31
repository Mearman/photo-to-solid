//! Rendered scenes with known answers, and the checks of measured reconstruction that run natively and in WebAssembly.

/// The backends, for tests of crates whose manifests name no default component (`A-007`).
pub use compute_backend;

pub mod carving;
pub mod files;
pub mod kernels;
pub mod models;
#[cfg(not(target_family = "wasm"))]
pub mod native;
pub mod networks;
pub mod posing;
pub mod reference;
pub mod registering;
pub mod scene;
pub mod small_scene;
pub mod support;
pub mod units;
pub mod weight_free;

use std::cell::Cell;

use measured_recon::work::{ReconError, Work};

/// The outcome of a check: the reason if it failed.
pub type Checked<T = ()> = Result<T, String>;

/// Fails with `reason` unless `holds`.
///
/// # Errors
/// Returns the reason.
pub fn ensure(holds: bool, reason: impl FnOnce() -> String) -> Checked {
    if holds { Ok(()) } else { Err(reason()) }
}

/// A result with its error in words.
///
/// # Errors
/// Returns the error's text.
pub fn told<T>(result: Result<T, ReconError>) -> Checked<T> {
    result.map_err(|error| error.to_string())
}

/// Counts work units, and stops the work after some of them.
#[derive(Debug)]
pub struct Counter {
    /// The units so far.
    pub units: Cell<u64>,
    /// The number of units after which the work is told to stop.
    pub stop_after: u64,
}

impl Counter {
    /// A counter that never stops the work.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            units: Cell::new(0),
            stop_after: u64::MAX,
        }
    }

    /// A counter that tells the work to stop after `units`.
    #[must_use]
    pub const fn stopping_after(units: u64) -> Self {
        Self {
            units: Cell::new(0),
            stop_after: units,
        }
    }
}

impl Default for Counter {
    fn default() -> Self {
        Self::new()
    }
}

impl Work for Counter {
    fn unit(&self) {
        self.units.set(self.units.get() + 1);
    }

    fn stopped(&self) -> bool {
        self.units.get() >= self.stop_after
    }
}
