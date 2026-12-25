//! source: platform gate target_family & platform gate unix & platform gate windows

/// First.
#[cfg(not(target_family = "wasm"))]
pub fn native() {}

/// Second.
#[cfg(all(unix, debug_assertions))]
pub fn posix() {}

/// Third.
#[cfg_attr(windows, inline)]
pub fn other() {}
