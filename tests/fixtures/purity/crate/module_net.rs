//! source: banned module std::net

/// Reaches the host.
pub fn reaches() -> bool {
    std::net::TcpStream::connect("localhost:1").is_ok()
}
