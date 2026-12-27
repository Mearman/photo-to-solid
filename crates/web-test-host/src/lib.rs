//! One module with three roles: the application in its worker, a stage in a worker of its own, and the harness, which runs in Node and drives pages through functions that the test runner gives it.
#![cfg(target_family = "wasm")]

mod app;
mod cases;
mod compute;
mod compute_cases;
pub mod rig;
