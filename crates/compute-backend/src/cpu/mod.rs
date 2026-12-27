//! The CPU backend, which is the reference for every other one.

pub mod numbers;
pub mod steal;
pub mod stereo;
pub mod vector;
#[cfg(target_family = "wasm")]
pub mod web;

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use core_contracts::LocalFuture;
use core_contracts::component::{
    BackendError, BackendRank, Completion, Component, ComponentInfo, ComputeBackend, DeviceReport,
    KernelCall, KernelOutput, contract_version,
};
use core_contracts::names::ComponentKind;
use orchestrator::recovery::CPU;

use crate::kernel::{Checked, Kernel, bytes};
use steal::StealOrder;
use vector::{Inputs, VectorPath};

/// Runs every kernel on the processor.
#[derive(Debug)]
pub struct CpuBackend {
    path: VectorPath,
    workers: AtomicU32,
    order: StealOrder,
    steals: AtomicUsize,
}

impl CpuBackend {
    /// A backend with the widest vectors of the processor and one worker, which is what a host has until multi-core scheduling is measured there (`A-080`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            path: VectorPath::best(),
            workers: AtomicU32::new(1),
            order: StealOrder::Even,
            steals: AtomicUsize::new(0),
        }
    }

    /// The same backend on another vector path, or `None` if the processor or the build lacks it.
    #[must_use]
    pub fn on(self, path: VectorPath) -> Option<Self> {
        path.is_available().then_some(Self { path, ..self })
    }

    /// The same backend with another number of workers and order of stealing.
    #[must_use]
    pub fn with_workers(self, workers: u32, order: StealOrder) -> Self {
        Self {
            workers: AtomicU32::new(workers),
            order,
            ..self
        }
    }

    /// The number of workers.
    #[must_use]
    pub fn workers(&self) -> u32 {
        self.workers.load(Ordering::Relaxed)
    }

    /// Changes the number of workers for later dispatches.
    pub fn set_workers(&self, workers: u32) {
        self.workers.store(workers, Ordering::Relaxed);
    }

    /// The vector path.
    #[must_use]
    pub const fn path(&self) -> VectorPath {
        self.path
    }

    /// How often one worker has taken tasks from another.
    #[must_use]
    pub fn steals(&self) -> usize {
        self.steals.load(Ordering::Relaxed)
    }

    /// Runs a call on this many threads of this process.
    pub(crate) fn run_on(
        &self,
        call: &KernelCall<'_>,
        workers: u32,
    ) -> Result<KernelOutput, BackendError> {
        let checked = Checked::new(call)?;
        let refused = || BackendError::AllocationFailed(call.output_bytes);
        let inputs = Inputs::new(checked);
        let length = usize::try_from(call.output_bytes / 4).map_err(|_| refused())?;
        let mut output: Vec<f32> = Vec::new();
        output.try_reserve_exact(length).map_err(|_| refused())?;
        output.resize(length, 0.0);
        let together = inputs.rows_together();
        let size = together as usize * checked.outputs() as usize;
        // Each task writes rows of its own, so no lock is ever contended.
        let parts: Vec<_> = output.chunks_exact_mut(size).map(Mutex::new).collect();
        let work = |task: u32| {
            if let Ok(mut part) = parts[task as usize].lock() {
                vector::task(self.path, &inputs, task, &mut part);
            }
        };
        let stolen = steal::run(checked.rows / together, workers, self.order, &work);
        self.steals.fetch_add(stolen, Ordering::Relaxed);
        drop(parts);
        Ok(KernelOutput {
            bytes: bytes(&output),
            completion: Completion::Number(call.submission),
        })
    }
}

impl Default for CpuBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for CpuBackend {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: CPU.to_owned(),
            contract: contract_version(ComponentKind::ComputeBackend),
        }
    }
}

impl ComputeBackend for CpuBackend {
    fn kernels(&self) -> Vec<String> {
        Kernel::every().map(Kernel::name).collect()
    }

    fn device(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::Cpu,
            device: format!("{} with {:?}", std::env::consts::ARCH, self.path),
            version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            software: false,
        }
    }

    fn largest_buffer(&self) -> Option<u64> {
        None
    }

    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        let Ok(checked) = Checked::new(call) else {
            return 0;
        };
        let activations = u64::from(checked.columns) * (u64::from(checked.positions) + 1) * 4;
        let workers = u64::from(self.workers.load(Ordering::Relaxed));
        // The output exists once as numbers and once as bytes, and the activations of a sparse convolution are copied once more while they are padded.
        2 * activations
            + checked.neighbours.len() as u64
            + 2 * call.output_bytes
            + workers * Inputs::scratch(&checked) * 4
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        Box::pin(std::future::ready(self.run_on(&call, self.workers())))
    }
}
