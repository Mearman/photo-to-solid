//! Hosts that run each stage in a boundary of its own (`A-006`): a helper process on desktops and Android, a thread where the host permits no process, and a worker in browsers.

#[cfg(not(target_family = "wasm"))]
pub mod native;
#[cfg(target_family = "wasm")]
pub mod web;
