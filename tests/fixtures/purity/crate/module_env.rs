//! source: banned module std::env

/// Reaches the host.
pub fn reaches() -> bool {
    std::env::var("HOME").is_ok()
}
