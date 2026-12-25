//! clippy: disallowed type `std::path::PathBuf`

/// Reaches the host.
pub fn reaches() -> bool {
    std::path::PathBuf::from("file").is_absolute()
}
