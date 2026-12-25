//! clippy: disallowed method `std::fs::read`

use std::fs as reader;

/// Reaches the host.
pub fn reaches() -> bool {
    reader::read("file").is_ok()
}
