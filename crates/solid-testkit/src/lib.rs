//! Shapes whose measures are known, and the checks that the native and the WebAssembly suite of the solid engine share.

pub mod checks;
pub mod context;
pub mod counting;
pub mod exact;
pub mod given;
pub mod kernels;
pub mod records;
pub mod shapes;

use std::cell::Cell;

use core_contracts::limits::Limits;
use solid_engine::settings::SolidLimits;
use solid_engine::work::Work;

/// The outcome of a check: the reason if it failed.
pub type Checked<T = ()> = Result<T, String>;

/// Fails with `reason` unless `holds`.
///
/// # Errors
/// Returns the reason.
pub fn ensure(holds: bool, reason: impl FnOnce() -> String) -> Checked {
    if holds { Ok(()) } else { Err(reason()) }
}

/// The thresholds of `configs/limits.json`, whose text the host hands in.
///
/// # Errors
/// Returns what is missing.
pub fn limits(text: &str) -> Checked<SolidLimits> {
    let limits = Limits::parse(text).map_err(|error| error.to_string())?;
    SolidLimits::read(&limits).map_err(|error| error.to_string())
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
        Self::stopping_after(u64::MAX)
    }

    /// A counter that stops the work after `units`.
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
