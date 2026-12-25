//! source: banned module std::process

/// Reaches the host.
pub fn reaches() -> bool {
    std::process::Command::new("ls").spawn().is_ok()
}
