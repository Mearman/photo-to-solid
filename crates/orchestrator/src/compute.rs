//! Runs the layers of a network tile by tile on the enabled backends, and brings them through a lost device (`A-020`, `A-110`).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::component::{BackendError, BackendRank, Completion, KernelCall, KernelOutput};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{MemoryKind, StageKind};
use core_contracts::schema::Diagnostic;
use core_contracts::stage::{Allocation, StageContext, StageError, read_all};

use crate::dispatch::Dispatcher;
use crate::governor::is_unusable;
use crate::recovery;

/// One layer: a kernel whose output rows are independent of each other, so that any range of them can be computed alone.
///
/// Activations are FP32 in `[channels, positions]` order. The kernel's parameters are the number of output rows of the tile, `columns`, `positions`, and the three of `shape`, and its inputs are the activations, the weight rows of the tile, and `extra`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    /// The kernel.
    pub kernel: String,
    /// The number of output rows, which are the output's channels.
    pub rows: u32,
    /// The number of output rows that must stay in one tile.
    pub rows_together: u32,
    /// The number of weight rows that each output row needs.
    pub weight_rows: u32,
    /// The number of weights in one weight row.
    pub weight_columns: u32,
    /// The size of one weight row in bytes, as it is stored.
    pub row_bytes: u64,
    /// The number of input channels.
    pub columns: u32,
    /// The number of positions.
    pub positions: u32,
    /// The numbers of one output row: the positions, unless the kernel says otherwise.
    pub outputs: u32,
    /// The kernel's own parameters.
    pub shape: [u32; 3],
    /// The multiply-accumulate operations of one output row.
    pub row_work: u64,
    /// A further input, empty if the kernel has none.
    pub extra: Vec<u8>,
}

/// What one tile may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileBounds {
    /// The size that the governor chose for a tile, in bytes.
    pub tile_bytes: u64,
    /// The largest buffer that the backend may bind, if anything but memory limits it.
    pub largest_buffer: Option<u64>,
    /// `mobile_chunk_max` in a mobile browser, which a buffer that a kernel writes never reaches (`A-126`).
    pub chunk_max: Option<u64>,
}

/// The bytes that a backend adds to the output buffer for the submission number and its alignment.
pub const OUTPUT_TAIL: u64 = 16;

impl Layer {
    /// The size of `rows` output rows in bytes.
    #[must_use]
    pub const fn output_bytes(&self, rows: u32) -> u64 {
        rows as u64 * self.outputs as u64 * 4
    }

    const fn weight_bytes(&self, rows: u32) -> u64 {
        rows as u64 * self.weight_rows as u64 * self.row_bytes
    }

    /// Divides the output rows into tiles whose weights and output each stay within `bounds`.
    ///
    /// # Errors
    /// Returns [`BackendError::LimitTooLow`] if the activations, or the smallest possible tile, do not fit a buffer of the backend.
    pub fn tiles(&self, bounds: TileBounds) -> Result<Vec<Range<u32>>, BackendError> {
        let buffer = bounds.largest_buffer.unwrap_or(u64::MAX);
        let inputs = u64::from(self.columns) * u64::from(self.positions) * 4;
        let needed = inputs.max(self.extra.len() as u64);
        if needed > buffer {
            return Err(BackendError::LimitTooLow {
                needed,
                granted: buffer,
            });
        }
        let written = bounds
            .chunk_max
            .map_or(buffer, |chunk| buffer.min(chunk - 1));
        let fits = |rows: u32, output: u64, weight: u64| {
            self.weight_bytes(rows) <= weight && self.output_bytes(rows) + OUTPUT_TAIL <= output
        };
        let least = self.rows_together;
        // A backend unpacks weights into a buffer that it writes, so they count against the chunk bound at the width of FP32.
        let unpacked = |rows: u32| {
            u64::from(rows) * u64::from(self.weight_rows) * u64::from(self.weight_columns) * 4
        };
        if !fits(least, written, buffer) || unpacked(least) > written {
            let needed = self
                .weight_bytes(least)
                .max(self.output_bytes(least) + OUTPUT_TAIL)
                .max(unpacked(least));
            return Err(BackendError::LimitTooLow {
                needed,
                granted: written,
            });
        }
        let tile = bounds.tile_bytes;
        let mut rows = least;
        while rows < self.rows
            && fits(rows + least, written.min(tile), buffer.min(tile))
            && unpacked(rows + least) <= written.min(tile)
        {
            rows += least;
        }
        let starts = (0..self.rows).step_by(rows as usize);
        Ok(starts
            .map(|start| start..(start + rows).min(self.rows))
            .collect())
    }

    const fn parameters(&self, rows: u32) -> [u32; 6] {
        let [a, b, c] = self.shape;
        [rows, self.columns, self.positions, a, b, c]
    }
}

/// The layers of a network with their weights and first input.
pub trait Network {
    /// The layers in order. The output of each is the activations of the next.
    fn layers(&self) -> &[Layer];

    /// The activations of the first layer.
    fn input(&self) -> &[u8];

    /// Reads the weight rows of `layer` in `rows` into `target`, which is exactly as large. Only these are read, never a whole model.
    fn weights<'a>(
        &'a self,
        context: &'a dyn StageContext,
        layer: usize,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>>;
}

/// The host's monotonic time.
pub trait Clock {
    /// Milliseconds since a fixed moment.
    fn milliseconds(&self) -> f64;
}

/// What a stage tells the user while it runs on the CPU (`A-074`, `A-171`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Report {
    /// The completed share of the work.
    pub fraction: f64,
    /// The estimated remaining time in seconds.
    pub remaining: f64,
}

/// What happened to a run, for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// A tile was computed: its layer, first row, and backend.
    Computed(usize, u32, String),
    /// The output of a tile was stored under this address.
    Stored(ContentAddress),
    /// A committed tile was used again.
    Reused(usize, u32),
    /// The output of a submission was discarded.
    Discarded(u32),
    /// The device was lost.
    Lost,
    /// The single attempt to get the device back succeeded.
    Reacquired,
    /// The run went on from its start on the CPU, for the reason given.
    OnCpu(String),
}

/// Names a committed tile by all that must be equal for it to be used again.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct TileKey {
    /// The network, counted by the calls of [`Run::compute`]. Networks of one run can have layers alike.
    network: u32,
    layer: usize,
    rows: (u32, u32),
    /// The kernel names the precision.
    kernel: String,
    memory: MemoryTier,
    quality: QualityTier,
    /// Whether the tile came from the CPU. Tiles of one tier pair are not mixed across a fall to the CPU.
    cpu: bool,
}

/// The numbers of the submissions of one attempt. A number is current from its issue until its output is judged or the device is lost, and is never issued twice.
#[derive(Debug, Default)]
pub struct Submissions {
    last: Cell<u32>,
    current: RefCell<BTreeSet<u32>>,
}

impl Submissions {
    /// Issues the next number. It is never 0, which a fresh buffer holds.
    pub fn issue(&self) -> u32 {
        let number = self.last.get() + 1;
        self.last.set(number);
        self.current.borrow_mut().insert(number);
        number
    }

    /// Makes every issued number stale. It happens when a loss is reported, whether or not a new device follows.
    pub fn retire(&self) {
        self.current.borrow_mut().clear();
    }

    /// Whether `output` is that of the submission `number`, and the number is still current. Each number is accepted once.
    pub fn accept(&self, number: u32, output: &KernelOutput) -> bool {
        let current = self.current.borrow_mut().remove(&number);
        let own = match output.completion {
            Completion::Number(written) => written == number,
            Completion::Status => true,
        };
        current && own
    }
}

/// How a run reaches the rest of its host.
pub struct Surroundings<'a> {
    /// The stage, for its diagnostics.
    pub stage: StageKind,
    /// The enabled backends.
    pub dispatcher: &'a Dispatcher,
    /// The time.
    pub clock: &'a dyn Clock,
    /// Takes the reports of a CPU run.
    pub report: &'a dyn Fn(Report),
    /// Takes notes for the log.
    pub note: &'a dyn Fn(Note),
    /// The work per second assumed until the first tile is finished.
    pub throughput: f64,
    /// The tile size for a memory tier.
    pub tile_bytes: &'a dyn Fn(MemoryTier) -> u64,
    /// `mobile_chunk_max` where the host counts as a mobile browser.
    pub chunk_max: Option<u64>,
}

/// Why a pass over the layers stopped before its end.
enum Stop {
    /// The whole run starts again on the CPU.
    Cpu(String),
    /// The stage ends.
    Stage(StageError),
}

impl From<StageError> for Stop {
    fn from(error: StageError) -> Self {
        Self::Stage(error)
    }
}

/// What a stage computes on the enabled backends.
pub struct Run<'a> {
    context: &'a dyn StageContext,
    around: Surroundings<'a>,
    configuration: RefCell<Configuration>,
    committed: RefCell<BTreeMap<TileKey, ContentAddress>>,
    submissions: Submissions,
    networks: Cell<u32>,
    /// Whether the output of each tile goes to the store, from which a run goes on after a loss.
    stores: bool,
}

pub(crate) fn buffer(held: &mut dyn Allocation) -> Result<&mut [u8], StageError> {
    held.bytes()
        .ok_or(StageError::AllocationFailed { requested: 0 })
}

impl<'a> Run<'a> {
    /// Prepares a run with the tiers and the backend of the attempt.
    #[must_use]
    pub fn new(context: &'a dyn StageContext, around: Surroundings<'a>) -> Self {
        Self {
            configuration: RefCell::new(context.configuration().clone()),
            context,
            around,
            committed: RefCell::default(),
            submissions: Submissions::default(),
            networks: Cell::new(0),
            stores: true,
        }
    }

    /// The same run without a stored copy of each tile's output, for a caller that keeps every output in its own memory. A lost device then costs it only the tile that was running.
    #[must_use]
    pub fn in_memory(self) -> Self {
        Self {
            stores: false,
            ..self
        }
    }

    /// The largest buffer in bytes that a tile of `kernel` should fill: the governor's tile, or less where the backend that runs the kernel grants less.
    #[must_use]
    pub fn buffer_bytes(&self, kernel: &str) -> u64 {
        let tile = (self.around.tile_bytes)(self.configuration.borrow().memory_tier);
        let backend = self.around.dispatcher.route(kernel);
        let granted = backend.and_then(|backend| backend.largest_buffer());
        granted.map_or(tile, |granted| granted.min(tile))
    }

    /// The tiers and the backend with which the run went on last.
    #[must_use]
    pub fn configuration(&self) -> Configuration {
        self.configuration.borrow().clone()
    }

    /// Computes the output of the last layer. A run can compute several networks, one after another.
    ///
    /// # Errors
    /// Returns [`StageError::AllocationFailed`] if a budget, the host, or the device refuses memory (row 9), [`StageError::Device`] if the device fails in a way that is no context loss, and the store's refusals.
    pub async fn compute(&self, network: &dyn Network) -> Result<Vec<u8>, StageError> {
        self.networks.set(self.networks.get() + 1);
        if self.configuration.borrow().backend == recovery::CPU {
            self.around.dispatcher.keep_cpu();
        } else if !self.around.dispatcher.has_device() {
            let failures = self.around.dispatcher.failures();
            let reasons = failures.iter().map(|(id, error)| format!("{id}: {error}"));
            let reasons = reasons.collect::<Vec<_>>().join("; ");
            self.go_on_cpu(format!("no device is enabled: {reasons}"))
                .await?;
        }
        loop {
            match self.pass(network).await {
                Ok(output) => return Ok(output),
                Err(Stop::Stage(error)) => return Err(error),
                Err(Stop::Cpu(reason)) => self.go_on_cpu(reason).await?,
            }
        }
    }

    /// Takes the run to the CPU where an enabled device is among `barred`, the backends whose output of the model that it is about to compute leaves the parity tolerance (`A-066`).
    ///
    /// # Errors
    /// Returns the refusal of the attempt marker.
    pub async fn bar(&self, barred: &BTreeSet<String>) -> Result<(), StageError> {
        if self.configuration.borrow().backend == recovery::CPU {
            return Ok(());
        }
        match self.around.dispatcher.device_among(barred) {
            Some(id) => {
                self.go_on_cpu(format!("{id} is barred from this model"))
                    .await
            }
            None => Ok(()),
        }
    }

    async fn go_on_cpu(&self, reason: String) -> Result<(), StageError> {
        let cpu = recovery::cpu();
        // The marker names what runs before it does, so that a death there is resolved from it.
        self.context.continue_with(&cpu).await?;
        self.around.dispatcher.keep_cpu();
        self.configuration.replace(cpu);
        (self.around.note)(Note::OnCpu(reason));
        Ok(())
    }

    async fn pass(&self, network: &dyn Network) -> Result<Vec<u8>, Stop> {
        let mut activations = network.input().to_vec();
        let layers = network.layers();
        let total: f64 = layers
            .iter()
            .map(|layer| layer.row_work as f64 * f64::from(layer.rows))
            .sum();
        let started = self.around.clock.milliseconds();
        let on_cpu = self.configuration.borrow().backend == recovery::CPU;
        let mut done = 0.0;
        let report = |done: f64| {
            let elapsed = (self.around.clock.milliseconds() - started) / 1e3;
            let remaining = if done > 0.0 && elapsed > 0.0 {
                elapsed / done * (total - done)
            } else {
                (total - done) / self.around.throughput
            };
            (self.around.report)(Report {
                fraction: done / total,
                remaining,
            });
        };
        if on_cpu {
            report(done);
        }
        for (index, layer) in layers.iter().enumerate() {
            let size = layer.output_bytes(layer.rows);
            let mut output = Vec::new();
            let refused = StageError::AllocationFailed { requested: size };
            let length = usize::try_from(size).map_err(|_| refused.clone())?;
            output.try_reserve_exact(length).map_err(|_| refused)?;
            for tile in self.tiles(layer)? {
                if self.context.is_cancelled() {
                    return Err(StageError::Cancelled.into());
                }
                let rows = tile.end - tile.start;
                let bytes = self.tile(network, index, tile, &activations).await?;
                output.extend_from_slice(&bytes);
                done += layer.row_work as f64 * f64::from(rows);
                if on_cpu {
                    report(done);
                }
            }
            activations = output;
        }
        Ok(activations)
    }

    fn tiles(&self, layer: &Layer) -> Result<Vec<Range<u32>>, Stop> {
        let kernel = &layer.kernel;
        let unknown = || self.unusable(&BackendError::UnknownKernel(kernel.clone()));
        let backend = self.around.dispatcher.route(kernel).ok_or_else(unknown)?;
        // A kernel that no device registers takes the whole run to the CPU, since the CPU never runs at the tiers of a device (`A-073`).
        let left = backend.device().rank == BackendRank::Cpu;
        if left && self.configuration.borrow().backend != recovery::CPU {
            return Err(unknown());
        }
        let bounds = TileBounds {
            tile_bytes: (self.around.tile_bytes)(self.configuration.borrow().memory_tier),
            largest_buffer: backend.largest_buffer(),
            chunk_max: self.around.chunk_max,
        };
        layer.tiles(bounds).map_err(|error| self.unusable(&error))
    }

    /// What follows from an error that makes a device unusable. On the CPU, nothing is left to fall back to.
    fn unusable(&self, error: &BackendError) -> Stop {
        if self.configuration.borrow().backend == recovery::CPU {
            return Stop::Stage(self.diagnosed(error));
        }
        Stop::Cpu(error.to_string())
    }

    fn diagnosed(&self, error: &BackendError) -> StageError {
        StageError::Diagnosed(Diagnostic {
            stage: self.around.stage,
            reason: error.to_string(),
            subject: None,
        })
    }

    async fn tile(
        &self,
        network: &dyn Network,
        index: usize,
        tile: Range<u32>,
        activations: &[u8],
    ) -> Result<Vec<u8>, Stop> {
        let layer = &network.layers()[index];
        let configuration = self.configuration.borrow().clone();
        let key = TileKey {
            network: self.networks.get(),
            layer: index,
            rows: (tile.start, tile.end),
            kernel: layer.kernel.clone(),
            memory: configuration.memory_tier,
            quality: configuration.quality_tier,
            cpu: configuration.backend == recovery::CPU,
        };
        let known = self.committed.borrow().get(&key).copied();
        if let Some(address) = known {
            (self.around.note)(Note::Reused(index, tile.start));
            return Ok(read_all(self.context, address).await?);
        }
        let rows = tile.end - tile.start;
        let size = layer.weight_bytes(rows);
        let mut held = self.context.allocate(MemoryKind::Heap, size)?;
        let weights = buffer(held.as_mut())?;
        network
            .weights(self.context, index, tile.clone(), weights)
            .await?;
        let parameters = layer.parameters(rows);
        let inputs: [&[u8]; 3] = [activations, weights, &layer.extra];
        loop {
            let Some(backend) = self.around.dispatcher.route(&layer.kernel) else {
                return Err(self.unusable(&BackendError::UnknownKernel(layer.kernel.clone())));
            };
            let number = self.submissions.issue();
            let call = KernelCall {
                kernel: &layer.kernel,
                inputs: &inputs,
                parameters: &parameters,
                output_bytes: layer.output_bytes(rows),
                submission: number,
            };
            let on_device = backend.device().rank != BackendRank::Cpu;
            let kind = if on_device {
                MemoryKind::Accelerator
            } else {
                MemoryKind::Heap
            };
            let reserved = self.context.allocate(kind, backend.footprint(&call))?;
            if on_device {
                self.context.submitting(true);
            }
            let ended = backend.dispatch(call).await;
            if on_device {
                self.context.submitting(false);
            }
            drop(reserved);
            match ended {
                Ok(output) if self.submissions.accept(number, &output) => {
                    if self.stores {
                        let mut writer = self.context.create_transient().await?;
                        writer.append(&output.bytes).await?;
                        let address = writer.finish().await?;
                        self.committed.borrow_mut().insert(key, address);
                        (self.around.note)(Note::Stored(address));
                    }
                    self.context.work_unit_done();
                    (self.around.note)(Note::Computed(index, tile.start, backend.info().id));
                    return Ok(output.bytes);
                }
                // An output without its own number comes from a submission that was lost before the loss was reported.
                Ok(_) => {
                    (self.around.note)(Note::Discarded(number));
                    self.lose(backend.as_ref()).await?;
                }
                Err(BackendError::ContextLost) => self.lose(backend.as_ref()).await?,
                Err(BackendError::AllocationFailed(requested)) => {
                    return Err(StageError::AllocationFailed { requested }.into());
                }
                Err(error) if is_unusable(&error) => return Err(self.unusable(&error)),
                Err(error) if on_device => {
                    return Err(StageError::Device(error.to_string()).into());
                }
                Err(error) => return Err(self.diagnosed(&error).into()),
            }
        }
    }

    /// Makes the stage's single attempt to get the device back, or sends the run to the CPU.
    async fn lose(
        &self,
        backend: &dyn core_contracts::component::ComputeBackend,
    ) -> Result<(), Stop> {
        self.submissions.retire();
        (self.around.note)(Note::Lost);
        if !self.context.may_reacquire().await? {
            return Err(Stop::Cpu("the device was lost again".to_owned()));
        }
        // An attempt that never settles is a hung submission to the watchdog, which then ends the worker.
        self.context.submitting(true);
        let back = backend.reacquire().await;
        self.context.submitting(false);
        match back {
            Ok(()) => {
                (self.around.note)(Note::Reacquired);
                Ok(())
            }
            Err(error) => Err(Stop::Cpu(format!("the device did not come back: {error}"))),
        }
    }
}
