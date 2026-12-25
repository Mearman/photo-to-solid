//! clippy: disallowed type `std::fs::File`

/// Reaches the host.
pub fn reaches() -> bool {
    std::fs::File::open("file").is_ok()
}
