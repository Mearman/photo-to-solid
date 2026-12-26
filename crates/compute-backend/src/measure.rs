//! What the gate of `crates/orchestrator` stores about a backend: its speed over the kernels that it registers, and how far their outputs are from the references (`A-080`, `A-037`, `A-057`).

use std::collections::BTreeMap;

use core_contracts::component::ComputeBackend;
use orchestrator::compute::Clock;
use orchestrator::gate::{Comparison, Measured, Verdict};

use crate::cpu::CpuBackend;
use crate::cpu::steal::StealOrder;
use crate::kernel::{Kernel, WeightPrecision};
use crate::workload::{Case, Workload, deviation};

/// The workers of multi-core scheduling, which its bar is stated for.
pub const WORKERS: u32 = 4;
/// How often a case is timed. The fastest pass counts, since other work on the host only ever slows one.
const PASSES: u32 = 3;

/// The milliseconds over which a throughput is averaged, many times longer than a scheduler lets one thread run at a stretch, so that other work on the host counts.
const WINDOW: f64 = 400.0;

/// What a measurement needs.
pub struct Workbench<'a> {
    /// The cases: small ones to compare outputs, and larger ones to time.
    pub workload: &'a Workload,
    /// The largest deviation for each precision, from the parity tolerance manifest.
    pub tolerance: &'a dyn Fn(WeightPrecision) -> f64,
    /// The time.
    pub clock: &'a dyn Clock,
    /// Called after each dispatch, so that a watchdog sees progress.
    pub unit: &'a dyn Fn(),
}

impl Workbench<'_> {
    async fn run(&self, backend: &dyn ComputeBackend, case: &Case) -> Result<Vec<u8>, String> {
        let layer = case.layer()?;
        let (activations, weights) = (case.activations(), case.weights()?);
        let output = case.dispatch(backend, &layer, &activations, &weights).await;
        (self.unit)();
        output
    }

    /// The seconds of the fastest pass over one case.
    async fn time(&self, backend: &dyn ComputeBackend, case: &Case) -> Result<f64, String> {
        let layer = case.layer()?;
        let (activations, weights) = (case.activations(), case.weights()?);
        let mut fastest = f64::INFINITY;
        // The first pass compiles pipelines and wakes the device, so it does not count.
        for pass in 0..=PASSES {
            let started = self.clock.milliseconds();
            case.dispatch(backend, &layer, &activations, &weights)
                .await?;
            let taken = self.clock.milliseconds() - started;
            if pass > 0 {
                fastest = fastest.min(taken / 1e3);
            }
            (self.unit)();
        }
        Ok(fastest)
    }

    /// The multiply-accumulate operations per second that `backend` reaches on `case`, for the compute budget (`A-003`).
    ///
    /// # Errors
    /// Returns why a dispatch failed.
    pub async fn throughput(
        &self,
        backend: &dyn ComputeBackend,
        case: &Case,
    ) -> Result<u64, String> {
        let layer = case.layer()?;
        let work = layer.row_work as f64 * f64::from(case.rows);
        let (activations, weights) = (case.activations(), case.weights()?);
        // The first pass compiles pipelines and wakes the device, so it does not count.
        let mut started = None;
        let mut passes = 0.0;
        loop {
            case.dispatch(backend, &layer, &activations, &weights)
                .await?;
            (self.unit)();
            let now = self.clock.milliseconds();
            let started = *started.get_or_insert(now);
            if now - started >= WINDOW {
                return Ok((work * passes / (now - started) * 1e3) as u64);
            }
            passes += 1.0;
        }
    }

    /// Measures `backend` against `baseline`, which is the portable backend or, where the host has none, the CPU. Without a baseline only outputs are compared.
    ///
    /// # Errors
    /// Returns why a dispatch failed.
    pub async fn measure(
        &self,
        backend: &dyn ComputeBackend,
        baseline: Option<&dyn ComputeBackend>,
        portable: Option<&dyn ComputeBackend>,
    ) -> Result<Measured, String> {
        let registered = backend.kernels();
        let cpu = CpuBackend::new();
        let mut kernels = BTreeMap::new();
        for case in &self.workload.cases {
            if !registered.contains(&case.kernel) {
                continue;
            }
            let bound = (self.tolerance)(case.kernel()?.precision);
            let output = self.run(backend, case).await?;
            let share = |reference: Vec<u8>| deviation(&output, &reference) / bound;
            let by_cpu = share(self.run(&cpu, case).await?);
            let by_portable = match portable {
                Some(portable) => Some(share(self.run(portable, case).await?)),
                None => None,
            };
            let comparison = Comparison::new(by_cpu, by_portable);
            kernels.insert(case.kernel.clone(), comparison);
        }
        let (mut own, mut other) = (0.0, 0.0);
        let mut times = BTreeMap::new();
        for case in &self.workload.timing {
            if !registered.contains(&case.kernel) {
                continue;
            }
            let taken = self.time(backend, case).await?;
            times.insert(case.kernel()?, taken);
            if let Some(baseline) = baseline {
                own += taken;
                other += self.time(baseline, case).await?;
            }
        }
        let mut quantised = BTreeMap::new();
        for (kernel, taken) in &times {
            let precision = WeightPrecision::Fp16;
            let half = times.get(&Kernel {
                precision,
                ..*kernel
            });
            if let Some(half) = half.filter(|_| kernel.precision != precision) {
                quantised.insert(kernel.name(), half / taken);
            }
        }
        Ok(Measured {
            ratio: (other > 0.0).then_some(own / other),
            kernels,
            quantised,
        })
    }

    /// Measures the throughput of [`WORKERS`] CPU workers as a multiple of one's, and how often they took tasks from each other.
    ///
    /// # Errors
    /// Returns why a dispatch failed.
    pub async fn multicore(&self) -> Result<(Measured, usize), String> {
        let alone = CpuBackend::new();
        let together = CpuBackend::new().with_workers(WORKERS, StealOrder::Even);
        let (mut one, mut four) = (0.0, 0.0);
        let mut kernels = BTreeMap::new();
        for case in &self.workload.timing {
            one += self.time(&alone, case).await?;
            four += self.time(&together, case).await?;
            let same = self.run(&alone, case).await? == self.run(&together, case).await?;
            let comparison = Comparison::new(if same { 0.0 } else { f64::INFINITY }, None);
            kernels.insert(case.kernel.clone(), comparison);
        }
        let measured = Measured {
            ratio: Some(one / four),
            kernels,
            quantised: BTreeMap::new(),
        };
        Ok((measured, together.steals()))
    }
}

/// The number of CPU workers that a verdict on [`orchestrator::gate::Subject::Multicore`] allows.
#[must_use]
pub const fn workers(verdict: &Verdict) -> u32 {
    match verdict {
        Verdict::On(_) => WORKERS,
        Verdict::Off(_) => 1,
    }
}
