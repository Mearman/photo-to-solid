//! source: another name for std

use std::{self as host};

/// Reaches the host.
#[must_use]
pub fn stored() -> bool {
    host::fs::exists("a")
}
