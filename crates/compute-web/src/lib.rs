//! The browser's compute module, whose size `gpu_bundle_max` bounds (`A-026`).
#![cfg(target_family = "wasm")]
#![allow(unsafe_code)]

use compute_backend::cpu::steal::StealOrder;
use compute_backend::cpu::web::{WebCpuBackend, kernel_worker};
use compute_backend::gpu::portable::{PortableBackend, Settings};
use compute_backend::meter::Meter;
use core_contracts::component::{ComputeBackend, KernelCall};
use wasm_bindgen::prelude::*;

/// Makes the calling worker one of a CPU backend's.
///
/// # Errors
/// Returns the browser's error.
#[wasm_bindgen]
pub fn kernel_main() -> Result<(), JsValue> {
    kernel_worker()
}

/// The backends of one worker.
#[wasm_bindgen]
pub struct Compute(Box<dyn ComputeBackend>);

#[wasm_bindgen]
impl Compute {
    /// Opens the GPU, for tiles of at least `tile_min` bytes and with chunks below `chunk_max` bytes on a mobile host.
    ///
    /// # Errors
    /// Returns why the GPU is unusable.
    pub async fn gpu(tile_min: f64, chunk_max: Option<f64>) -> Result<Self, JsValue> {
        let mut settings = Settings::new(tile_min as u64);
        settings.chunk_max = chunk_max.map(|bytes| bytes as u64);
        let backend = PortableBackend::new(settings, Meter::new()).await;
        let backend = backend.map_err(|error| js_sys::Error::new(&error.to_string()))?;
        Ok(Self(Box::new(backend)))
    }

    /// Opens the processor with `workers` workers, whose script is at `address`.
    #[must_use]
    pub fn cpu(address: &str, workers: u32) -> Self {
        let backend = WebCpuBackend::new(address, workers, StealOrder::Even);
        Self(Box::new(backend))
    }

    /// The device.
    #[must_use]
    pub fn device(&self) -> String {
        self.0.device().device
    }

    /// Runs one kernel and returns its output.
    ///
    /// # Errors
    /// Returns the backend's error.
    pub async fn dispatch(
        &self,
        kernel: String,
        parameters: Vec<u32>,
        activations: Vec<u8>,
        weights: Vec<u8>,
        neighbours: Vec<u8>,
        output_bytes: f64,
    ) -> Result<Vec<u8>, JsValue> {
        let call = KernelCall {
            kernel: &kernel,
            inputs: &[&activations, &weights, &neighbours],
            parameters: &parameters,
            output_bytes: output_bytes as u64,
            submission: 1,
        };
        let output = self.0.dispatch(call).await;
        let output = output.map_err(|error| js_sys::Error::new(&error.to_string()))?;
        Ok(output.bytes)
    }
}
