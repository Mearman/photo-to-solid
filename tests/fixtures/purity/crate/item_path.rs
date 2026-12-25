//! clippy: disallowed type `std::path::Path`

/// Reaches the host.
pub fn reaches() -> bool {
    std::path::Path::new("file").is_absolute()
}
