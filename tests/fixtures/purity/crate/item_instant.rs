//! clippy: disallowed type `std::time::Instant`

/// Reaches the host.
pub fn reaches() -> bool {
    std::time::Instant::now().elapsed().is_zero()
}
