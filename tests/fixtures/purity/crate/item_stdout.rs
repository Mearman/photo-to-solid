//! clippy: disallowed method `std::io::stdout`

/// Reaches the host.
pub fn reaches() -> bool {
    std::io::Write::flush(&mut std::io::stdout()).is_ok()
}
