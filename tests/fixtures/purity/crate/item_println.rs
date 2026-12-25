//! clippy: disallowed macro `std::println`

/// Reaches the host.
pub fn reaches() -> bool {
    {
        println!("text");
        true
    }
}
