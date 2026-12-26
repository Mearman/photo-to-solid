//! Compute kernels behind the `ComputeBackend` contract: on the CPU, on any GPU through `wgpu`, and on native accelerators.

pub mod cpu;
pub mod gpu;
pub mod half;
pub mod kernel;
pub mod measure;
pub mod meter;
#[cfg(feature = "fault-injection")]
pub mod testing;
pub mod weights;
pub mod workload;
