//! clippy: disallowed method `std::io::stdin`

/// Reaches the host.
pub fn reaches() -> bool {
    std::io::stdin().lines().next().is_none()
}
