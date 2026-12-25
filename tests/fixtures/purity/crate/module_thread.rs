//! source: banned module std::thread

/// Reaches the host.
pub fn reaches() -> bool {
    std::thread::available_parallelism().is_ok()
}
