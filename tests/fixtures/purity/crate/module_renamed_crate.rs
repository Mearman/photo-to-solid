//! source: another name for std

extern crate std as host;

/// Reaches the host.
#[must_use]
pub fn stored() -> bool {
    host::fs::exists("a")
}
