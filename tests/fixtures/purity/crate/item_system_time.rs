//! clippy: disallowed type `std::time::SystemTime`

/// Reaches the host.
pub fn reaches() -> bool {
    std::time::SystemTime::now().elapsed().is_ok()
}
