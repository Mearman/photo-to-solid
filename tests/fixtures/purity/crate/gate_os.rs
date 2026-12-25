//! source: platform gate target_os

/// Only on one system.
#[cfg(target_os = "macos")]
pub fn only_here() {}
