//! source: platform gate target_arch

/// Whether the build is for the browser.
pub const BROWSER: bool = cfg!(target_arch = "wasm32");
