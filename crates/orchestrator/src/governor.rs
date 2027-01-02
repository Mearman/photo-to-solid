//! Selects the quality parameters of a heavy stage from the measured memory and compute budgets (`A-003`).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;

use core_contracts::LocalFuture;
use core_contracts::component::BackendError;
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::limits::{LimitError, Limits};
use serde::{Deserialize, Serialize};

use crate::recovery;

/// Reads what one host has to give. Each host has an implementation in an adapter crate.
pub trait HostProbe {
    /// The memory in bytes that the operating system reports as available to this process now, or `None` if it reports none.
    fn free_memory(&self) -> Option<u64>;

    /// The multiply-accumulate operations per second that the backend of the next stage reaches now, or `None` if they cannot be measured.
    fn throughput(&self) -> LocalFuture<'_, Option<u64>>;

    /// Whether the host is a phone or tablet, or a browser whose host cannot be determined (`A-126`).
    fn is_mobile(&self) -> bool;
}

/// The memory figures of one process over its life.
#[derive(Debug, Default)]
pub struct MemoryTelemetry {
    had_figure: Cell<bool>,
}

impl MemoryTelemetry {
    /// Turns a raw figure into telemetry. iOS returns 0 both where it has no figure and where nothing is left, so a 0 counts as a figure only after a larger one.
    pub fn read(&self, raw: Option<u64>) -> Option<u64> {
        if raw.is_some_and(|bytes| bytes > 0) {
            self.had_figure.set(true);
        }
        raw.filter(|_| self.had_figure.get())
    }
}

/// What a heavy stage may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budgets {
    /// Memory in bytes.
    pub memory: u64,
    /// Work in multiply-accumulate operations.
    pub work: u64,
}

/// The thresholds that the governor reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    /// `memory_share_max`.
    pub memory_share: f64,
    /// `inflight_cap` in bytes.
    pub inflight_cap: u64,
    /// `desktop_memory_bound` in bytes.
    pub desktop_memory: u64,
    /// `work_budget_default` in multiply-accumulate operations.
    pub default_work: u64,
    /// `stage_time_target` in seconds.
    pub stage_seconds: f64,
    /// `tile_min` in bytes.
    pub tile_min: u64,
    /// `mobile_chunk_max` in bytes, which no chunk reaches.
    pub mobile_chunk: u64,
}

impl Bounds {
    /// Reads the bounds from the project's thresholds.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one of them is missing or has another unit.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        let bytes = |key| limits.scalar(key, "bytes").map(|bytes| bytes as u64);
        Ok(Self {
            memory_share: limits.scalar("memory_share_max", "ratio")?,
            inflight_cap: bytes("inflight_cap")?,
            desktop_memory: bytes("desktop_memory_bound")?,
            default_work: limits.scalar("work_budget_default", "multiply-accumulates")? as u64,
            stage_seconds: limits.scalar("stage_time_target", "seconds")?,
            tile_min: bytes("tile_min")?,
            mobile_chunk: bytes("mobile_chunk_max")?,
        })
    }

    /// The budgets that follow from the figures of a host, each with its bound where the figure is missing.
    #[must_use]
    pub fn budgets(
        &self,
        free_memory: Option<u64>,
        throughput: Option<u64>,
        mobile: bool,
    ) -> Budgets {
        let memory = match free_memory {
            Some(free) => (free as f64 * self.memory_share) as u64,
            None if mobile => self.inflight_cap,
            None => self.desktop_memory,
        };
        let work = throughput.map_or(self.default_work, |rate| {
            (rate as f64 * self.stage_seconds) as u64
        });
        Budgets { memory, work }
    }

    /// Reads both probes of a host.
    pub async fn measure(&self, probe: &dyn HostProbe, telemetry: &MemoryTelemetry) -> Budgets {
        let throughput = probe.throughput().await;
        let free = telemetry.read(probe.free_memory());
        self.budgets(free, throughput, probe.is_mobile())
    }

    /// The most that live compute allocations may reach, or `None` where the host reports its free memory (`A-121`).
    #[must_use]
    pub fn allocation_cap(&self, free_memory: Option<u64>, mobile: bool) -> Option<u64> {
        (mobile && free_memory.is_none()).then_some(self.inflight_cap)
    }
}

/// The precision of weights and arithmetic, from the smallest to the largest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Precision {
    /// Weights in INT4 blocks.
    Int4,
    /// Weights in INT8 blocks.
    Int8,
    /// Weights and, where the device can, arithmetic in FP16.
    Fp16,
    /// Weights in FP16 and arithmetic in FP32.
    Fp32,
}

/// The five parameters that the governor sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parameters {
    /// Cells along each axis of the reconstruction grid.
    pub grid_resolution: u32,
    /// The numerical precision.
    pub precision: Precision,
    /// The number of sampling steps.
    pub sampling_steps: u32,
    /// The size of one tile in bytes.
    pub tile_bytes: u64,
    /// The size class of the model's weights, from 0 for the smallest.
    pub weight_tier: u8,
}

/// The grid resolution and the number of sampling steps at a quality tier.
#[must_use]
pub const fn quality(tier: QualityTier) -> (u32, u32) {
    match tier {
        QualityTier::Minimum => (64, 4),
        QualityTier::Reduced => (128, 8),
        QualityTier::Balanced => (192, 16),
        QualityTier::Full => (256, 32),
    }
}

impl Bounds {
    /// The parameters of one configuration. The memory tier sets the size of tiles and weights, and the quality tier the resolution and the number of steps.
    #[must_use]
    pub fn parameters(&self, memory: MemoryTier, tier: QualityTier) -> Parameters {
        let (precision, scale, weight_tier) = match memory {
            MemoryTier::Minimum => (Precision::Int4, 1, 0),
            MemoryTier::Reduced => (Precision::Int8, 2, 1),
            MemoryTier::Balanced => (Precision::Fp16, 4, 2),
            MemoryTier::Full => (Precision::Fp32, 8, 3),
        };
        let (grid_resolution, sampling_steps) = quality(tier);
        Parameters {
            grid_resolution,
            precision,
            sampling_steps,
            tile_bytes: self.tile_min * scale,
            weight_tier,
        }
    }

    /// What a memory budget leaves for the pinned peak of a weight at these parameters. A pinned peak counts the smallest tiles, and larger ones take more.
    #[must_use]
    pub const fn left_for_weights(&self, parameters: &Parameters, budget: u64) -> u64 {
        let wider = parameters.tile_bytes.saturating_sub(self.tile_min);
        budget.saturating_sub(crate::graph::TILES_IN_PEAK * wider)
    }
}

/// What one configuration of a stage is estimated to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate {
    /// The peak allocation in bytes.
    pub peak: u64,
    /// The work in multiply-accumulate operations.
    pub work: u64,
}

/// A stage whose estimate falls when a tier rises, for which no selection could keep `A-076`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotMonotone {
    /// The memory tier of the configuration with the lower estimate.
    pub memory: MemoryTier,
    /// Its quality tier.
    pub quality: QualityTier,
}

impl fmt::Display for NotMonotone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the estimate at the tiers {} and {} is below that of a lower tier",
            self.memory.name(),
            self.quality.name()
        )
    }
}

impl std::error::Error for NotMonotone {}

/// The estimates of a stage for every pair of tiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Costs(BTreeMap<(MemoryTier, QualityTier), Estimate>);

impl Costs {
    /// Asks `estimate` for every pair of tiers.
    ///
    /// # Errors
    /// Returns [`NotMonotone`] if an estimate falls when one tier rises.
    pub fn new(
        estimate: impl Fn(MemoryTier, QualityTier) -> Estimate,
    ) -> Result<Self, NotMonotone> {
        let mut table = BTreeMap::new();
        for memory in MemoryTier::ALL {
            for quality in QualityTier::ALL {
                table.insert((*memory, *quality), estimate(*memory, *quality));
            }
        }
        let costs = Self(table);
        for ((memory, quality), own) in &costs.0 {
            let below = [
                memory.step_down().map(|memory| (memory, *quality)),
                quality.step_down().map(|quality| (*memory, quality)),
            ];
            for lower in below.into_iter().flatten().map(|tiers| costs.of(tiers)) {
                if lower.peak > own.peak || lower.work > own.work {
                    return Err(NotMonotone {
                        memory: *memory,
                        quality: *quality,
                    });
                }
            }
        }
        Ok(costs)
    }

    /// The estimate for one pair of tiers.
    #[must_use]
    pub fn of(&self, tiers: (MemoryTier, QualityTier)) -> Estimate {
        // The table holds every pair, because `new` is the only way to make one.
        self.0.get(&tiers).copied().unwrap_or(Estimate {
            peak: u64::MAX,
            work: u64::MAX,
        })
    }
}

/// What the governor chose for one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The memory tier.
    pub memory_tier: MemoryTier,
    /// The quality tier.
    pub quality_tier: QualityTier,
    /// What the configuration is estimated to use.
    pub estimate: Estimate,
    /// Whether the estimated work is within the compute budget. If not, the user is told the longer duration (`A-078`).
    pub in_time: bool,
}

/// Selects the tiers of a stage within `budgets` and at or below `ceiling`, or `None` where not even both minimum levels fit the memory budget (row 9).
///
/// Each budget lowers its own ladder, judged with the other one at its ceiling, and lowers the other one only if its own at `minimum` does not meet it (`A-172`). The outcome of one ladder never raises the other, which is why tightening a budget never raises the use of what it limits (`A-076`).
#[must_use]
pub fn select(
    costs: &Costs,
    budgets: Budgets,
    ceiling: (MemoryTier, QualityTier),
) -> Option<Selection> {
    let peak = |tiers| costs.of(tiers).peak <= budgets.memory;
    let work = |tiers| costs.of(tiers).work <= budgets.work;
    let memories = || {
        MemoryTier::ALL
            .iter()
            .rev()
            .filter(|tier| **tier <= ceiling.0)
    };
    let qualities = || {
        QualityTier::ALL
            .iter()
            .rev()
            .filter(|tier| **tier <= ceiling.1)
    };
    let by_memory = memories().find(|tier| peak((**tier, ceiling.1)));
    let by_work = qualities().find(|tier| work((ceiling.0, **tier)));
    let (least_memory, least_quality) = (MemoryTier::Minimum, QualityTier::Minimum);
    let quality = *by_work.unwrap_or(&least_quality);
    let quality = match by_memory {
        Some(_) => quality,
        None => *qualities().find(|tier| **tier <= quality && peak((least_memory, **tier)))?,
    };
    let memory = *by_memory.unwrap_or(&least_memory);
    let memory = match by_work {
        Some(_) => memory,
        None => *memories()
            .find(|tier| **tier <= memory && work((**tier, least_quality)))
            .unwrap_or(&least_memory),
    };
    let estimate = costs.of((memory, quality));
    Some(Selection {
        memory_tier: memory,
        quality_tier: quality,
        estimate,
        in_time: estimate.work <= budgets.work,
    })
}

/// Whether an error makes a GPU unusable for a stage (`A-002`), so that it goes on under [`recovery::cpu`]. A lost context first has its single attempt, a refused allocation follows row 9, and an opaque error ends the worker.
#[must_use]
pub const fn is_unusable(error: &BackendError) -> bool {
    match error {
        BackendError::UnknownKernel(_)
        | BackendError::Unavailable(_)
        | BackendError::LimitTooLow { .. }
        | BackendError::Pipeline(_)
        | BackendError::Validation(_) => true,
        BackendError::AllocationFailed(_) | BackendError::ContextLost | BackendError::Opaque(_) => {
            false
        }
    }
}

/// The configuration of a stage once it is known whether the host has a usable GPU. Without one, both ladders are at `minimum`, whatever levels they held (`A-073`).
#[must_use]
pub fn configuration(selected: Selection, gpu: Option<&str>) -> Configuration {
    match gpu {
        None => recovery::cpu(),
        Some(backend) => Configuration {
            memory_tier: selected.memory_tier,
            quality_tier: selected.quality_tier,
            backend: backend.to_owned(),
        },
    }
}

/// The estimated peaks of the parts of a stage, corrected by what was measured (`A-079`). A part is a kernel or any other step that allocates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EstimateBook(BTreeMap<String, u64>);

impl EstimateBook {
    /// The estimate of `part`: the planned bytes, or what an earlier run measured if that was more.
    #[must_use]
    pub fn estimate(&self, part: &str, planned: u64) -> u64 {
        self.0
            .get(part)
            .map_or(planned, |measured| planned.max(*measured))
    }

    /// Notes the measured peak of `part`, and returns whether it exceeded the estimate, which it then replaces.
    pub fn record(&mut self, part: &str, planned: u64, measured: u64) -> bool {
        let overrun = measured > self.estimate(part, planned);
        if overrun {
            self.0.insert(part.to_owned(), measured);
        }
        overrun
    }
}

/// The form in which a quantised weight runs on a backend (`A-057`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightForm {
    /// As it is stored.
    Quantised,
    /// The FP16 form of the same weights, at a memory tier that holds it.
    Fp16(MemoryTier),
}

/// Chooses the form of a quantised weight from its throughput as a share of that of FP16. `holds_fp16` says whether the memory budget holds the FP16 form at a tier.
#[must_use]
pub fn weight_form(
    ratio: f64,
    dequant_ratio_min: f64,
    ceiling: MemoryTier,
    holds_fp16: impl Fn(MemoryTier) -> bool,
) -> WeightForm {
    if ratio >= dequant_ratio_min {
        return WeightForm::Quantised;
    }
    let mut tiers = MemoryTier::ALL.iter().rev();
    let tier = tiers.find(|tier| **tier <= ceiling && holds_fp16(**tier));
    tier.map_or(WeightForm::Quantised, |tier| WeightForm::Fp16(*tier))
}
