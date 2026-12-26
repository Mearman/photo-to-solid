//! A wrapper around any backend that injects failures, and a stage step that runs a network under it. Only test builds contain this.
//!
//! A script such as `wgpu;lose=2;reacquire=fail` names the device and the faults, separated by semicolons. Further devices without faults may follow the first after a plus sign. The number of a fault is that of the dispatch on the device at which it happens, from 1.

use std::cell::{Cell, RefCell};
use std::future::pending;
use std::ops::Range;
use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::component::{
    BackendError, BackendRank, Completion, Component, ComponentInfo, ComputeBackend, DeviceReport,
    KernelCall, KernelOutput,
};
use core_contracts::ladder::MemoryTier;
use core_contracts::names::StageKind;
use core_contracts::schema::Diagnostic;
use core_contracts::stage::{StageContext, StageError};
use core_contracts::version::ContractVersion;
use orchestrator::compute::{Clock, Layer, Network, Note, Report, Run, Surroundings};
use orchestrator::dispatch::{Dispatcher, Permission};

use crate::cpu::CpuBackend;
use crate::weights::VERSION;
use crate::workload::{Case, FileNetwork, Workload, deviation, weight_file};

/// A fault with the dispatch at which it happens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The call ends with this error.
    Error(u32, BackendError),
    /// The device finishes the work and then reports the loss. The output is kept for [`Fault::Late`].
    Held(u32),
    /// The kept output is given for this dispatch.
    Late(u32),
    /// The submission seems complete, but its last step has not run, so the output still has the number of an earlier one.
    Unfinished(u32),
    /// The call never returns.
    Hang(u32),
    /// The call ends the process.
    Kill(u32),
    /// Every dispatch takes this many milliseconds longer.
    Slow(u32),
    /// Every output is multiplied by this many thousandths.
    Distort(u32),
    /// The device does not come back.
    ReacquireFails,
    /// The attempt to get the device back never settles.
    ReacquireHangs,
}

/// A device with its faults, as a script names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    /// The device.
    pub device: String,
    /// The faults.
    pub faults: Vec<Fault>,
    /// The error with which the device does not even start.
    pub absent: Option<BackendError>,
    /// The tile, counted over the whole run, before which the stage itself hangs, outside any submission.
    pub stage_hangs: Option<u32>,
    /// A kernel that the device does not register.
    pub without: Option<String>,
    /// The precision of the network.
    pub precision: String,
    /// The format version that the weight file claims.
    pub version: ContractVersion,
}

impl Script {
    /// Reads a script.
    ///
    /// # Errors
    /// Returns the word that means nothing.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut words = text.split(';');
        let mut script = Self {
            device: words.next().unwrap_or_default().to_owned(),
            faults: Vec::new(),
            absent: None,
            stage_hangs: None,
            without: None,
            precision: "int8".to_owned(),
            version: VERSION,
        };
        let injected = || "injected".to_owned();
        for word in words {
            let (name, value) = word.split_once('=').unwrap_or((word, "1"));
            let at = value.parse().unwrap_or(1);
            let fault = match name {
                "lose" => Fault::Error(at, BackendError::ContextLost),
                "opaque" => Fault::Error(at, BackendError::Opaque(injected())),
                "pipeline" => Fault::Error(at, BackendError::Pipeline(injected())),
                "validation" => Fault::Error(at, BackendError::Validation(injected())),
                "oom" => Fault::Error(at, BackendError::AllocationFailed(1)),
                "hold" => Fault::Held(at),
                "late" => Fault::Late(at),
                "unfinished" => Fault::Unfinished(at),
                "hang" => Fault::Hang(at),
                "kill" => Fault::Kill(at),
                "slow" => Fault::Slow(at),
                "distort" => Fault::Distort(at),
                "reacquire" if value == "fail" => Fault::ReacquireFails,
                "reacquire" if value == "hang" => Fault::ReacquireHangs,
                "unavailable" => {
                    script.absent = Some(BackendError::Unavailable(injected()));
                    continue;
                }
                "limits" => {
                    script.absent = Some(BackendError::LimitTooLow {
                        needed: 2,
                        granted: 1,
                    });
                    continue;
                }
                "stage-hang" => {
                    script.stage_hangs = Some(at);
                    continue;
                }
                "without" => {
                    script.without = Some(value.to_owned());
                    continue;
                }
                "version" => {
                    let parts = value.split_once('.').unwrap_or((value, "0"));
                    let number =
                        |text: &str| text.parse().map_err(|_| format!("no version {value}"));
                    script.version = ContractVersion::new(number(parts.0)?, number(parts.1)?);
                    continue;
                }
                "precision" => {
                    value.clone_into(&mut script.precision);
                    continue;
                }
                _ => return Err(format!("no fault is called {word}")),
            };
            script.faults.push(fault);
        }
        Ok(script)
    }
}

/// A backend with injected faults.
pub struct Faulty {
    inner: Rc<dyn ComputeBackend>,
    /// The identity that it shows, if not its own.
    posing: bool,
    without: Option<String>,
    faults: Vec<Fault>,
    count: Cell<u32>,
    last: Cell<u32>,
    kept: RefCell<Option<KernelOutput>>,
    log: Rc<dyn Fn(&str)>,
}

impl Faulty {
    /// Wraps `inner`. A CPU backend poses as a GPU.
    #[must_use]
    pub fn new(inner: Rc<dyn ComputeBackend>, script: &Script, log: Rc<dyn Fn(&str)>) -> Self {
        Self {
            posing: inner.device().rank == BackendRank::Cpu,
            inner,
            without: script.without.clone(),
            faults: script.faults.clone(),
            count: Cell::new(0),
            last: Cell::new(0),
            kept: RefCell::default(),
            log,
        }
    }

    /// Makes an output that no correct run gives, and names its address, under which nothing may be stored.
    fn poison(&self, output: &mut KernelOutput) {
        for byte in &mut output.bytes {
            *byte ^= 0x01;
        }
        let digest = address(&output.bytes);
        (self.log)(&format!("poison {digest}"));
    }

    async fn run(&self, call: KernelCall<'_>) -> Result<KernelOutput, BackendError> {
        let count = self.count.get() + 1;
        self.count.set(count);
        let before = self.last.replace(call.submission);
        let mut output = None;
        for fault in &self.faults {
            match fault {
                Fault::Error(at, error) if *at == count => return Err(error.clone()),
                Fault::Hang(at) if *at == count => {
                    (self.log)("hang device");
                    pending::<()>().await;
                }
                Fault::Kill(at) if *at == count => {
                    (self.log)("kill");
                    std::process::abort();
                }
                Fault::Held(at) if *at == count => {
                    let mut held = self.inner.dispatch(call).await?;
                    self.poison(&mut held);
                    self.kept.replace(Some(held));
                    return Err(BackendError::ContextLost);
                }
                Fault::Late(at) if *at == count => {
                    if let Some(kept) = self.kept.take() {
                        return Ok(kept);
                    }
                }
                Fault::Unfinished(at) if *at == count => {
                    let mut stale = self.inner.dispatch(call).await?;
                    self.poison(&mut stale);
                    stale.completion = Completion::Number(before);
                    return Ok(stale);
                }
                #[cfg(not(target_family = "wasm"))]
                Fault::Slow(milliseconds) => {
                    let pause = std::time::Duration::from_millis(u64::from(*milliseconds));
                    std::thread::sleep(pause);
                }
                Fault::Distort(thousandths) => {
                    let whole = self.inner.dispatch(call).await?;
                    let factor = *thousandths as f32 / 1000.0;
                    let values = crate::kernel::floats(&whole.bytes).into_iter();
                    let values: Vec<_> = values.map(|value| value * factor).collect();
                    output = Some(KernelOutput {
                        bytes: crate::kernel::bytes(&values),
                        ..whole
                    });
                }
                _ => {}
            }
        }
        match output {
            Some(output) => Ok(output),
            None => self.inner.dispatch(call).await,
        }
    }
}

/// The digest of an output as the store names it. The in-memory digest is ready at once.
fn address(bytes: &[u8]) -> String {
    use std::task::{Context, Poll, Waker};
    let digest = Sha256;
    let mut work = digest.digest(bytes);
    match work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(Ok(digest)) => ContentAddress::from_digest(digest).to_string(),
        _ => "unknown".to_owned(),
    }
}

impl Component for Faulty {
    fn info(&self) -> ComponentInfo {
        let mut info = self.inner.info();
        if self.posing {
            info.id = format!("{}-as-gpu", info.id);
        }
        info
    }
}

impl ComputeBackend for Faulty {
    fn kernels(&self) -> Vec<String> {
        let mut kernels = self.inner.kernels();
        kernels.retain(|kernel| Some(kernel) != self.without.as_ref());
        kernels
    }

    fn device(&self) -> DeviceReport {
        let mut device = self.inner.device();
        if self.posing {
            device.rank = BackendRank::PortableGpu;
        }
        device
    }

    fn largest_buffer(&self) -> Option<u64> {
        self.inner.largest_buffer()
    }

    fn footprint(&self, call: &KernelCall<'_>) -> u64 {
        self.inner.footprint(call)
    }

    fn reacquire(&self) -> LocalFuture<'_, Result<(), BackendError>> {
        (self.log)("reacquire");
        Box::pin(async move {
            if self.faults.contains(&Fault::ReacquireHangs) {
                pending::<()>().await;
            }
            if self.faults.contains(&Fault::ReacquireFails) {
                return Err(BackendError::Unavailable("injected".to_owned()));
            }
            self.inner.reacquire().await
        })
    }

    fn dispatch<'a>(
        &'a self,
        call: KernelCall<'a>,
    ) -> LocalFuture<'a, Result<KernelOutput, BackendError>> {
        Box::pin(self.run(call))
    }
}

/// A network whose stage hangs before it reads a tile.
struct Stalling<'a> {
    inner: &'a FileNetwork,
    at: Option<u32>,
    read: Cell<u32>,
    log: &'a dyn Fn(&str),
}

impl Network for Stalling<'_> {
    fn layers(&self) -> &[Layer] {
        self.inner.layers()
    }

    fn input(&self) -> &[u8] {
        self.inner.input()
    }

    fn weights<'a>(
        &'a self,
        context: &'a dyn StageContext,
        layer: usize,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        self.read.set(self.read.get() + 1);
        if Some(self.read.get()) == self.at {
            (self.log)("hang stage");
            return Box::pin(pending());
        }
        self.inner.weights(context, layer, rows, target)
    }
}

/// Makes the devices that scripts name.
pub trait Devices {
    /// Starts the device with this name. `cpu` always exists and then poses as a GPU.
    fn start<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Rc<dyn ComputeBackend>, BackendError>>;
}

/// Only the CPU, which poses as a GPU.
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuOnly;

impl Devices for CpuOnly {
    fn start<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Rc<dyn ComputeBackend>, BackendError>> {
        let made: Result<Rc<dyn ComputeBackend>, _> = match name {
            "cpu" => Ok(Rc::new(CpuBackend::new())),
            _ => Err(BackendError::Unavailable(format!("no device {name}"))),
        };
        Box::pin(std::future::ready(made))
    }
}

/// The output of `cases` on the CPU without tiles, stores, or faults.
///
/// # Errors
/// Returns why a case cannot run.
pub async fn uninterrupted(
    backend: &dyn ComputeBackend,
    cases: &[Case],
) -> Result<Vec<u8>, String> {
    let mut activations = cases.first().map(Case::activations).unwrap_or_default();
    for case in cases {
        let layer = case.layer()?;
        let weights = case.weights()?;
        let [a, b, c] = layer.shape;
        let call = KernelCall {
            kernel: &case.kernel,
            inputs: &[&activations, &weights, &layer.extra],
            parameters: &[case.rows, case.columns, case.positions, a, b, c],
            output_bytes: layer.output_bytes(case.rows),
            submission: 1,
        };
        let output = backend.dispatch(call).await;
        activations = output.map_err(|error| error.to_string())?.bytes;
    }
    Ok(activations)
}

/// What a rehearsal needs of its host.
pub struct Rehearsal<'a> {
    /// The workload.
    pub workload: &'a Workload,
    /// The largest deviation of the output from an uninterrupted CPU run.
    pub tolerance: f64,
    /// The time.
    pub clock: &'a dyn Clock,
    /// The devices.
    pub devices: &'a dyn Devices,
    /// Takes the log.
    pub log: Rc<dyn Fn(&str)>,
}

/// The size of a rehearsal's tiles, small enough that every layer has several.
#[must_use]
pub const fn tile_bytes(tier: MemoryTier) -> u64 {
    match tier {
        MemoryTier::Minimum => 1 << 12,
        MemoryTier::Reduced => 1 << 13,
        MemoryTier::Balanced => 1 << 14,
        MemoryTier::Full => 1 << 15,
    }
}

impl Rehearsal<'_> {
    /// Runs the network of the script's precision as a stage would, on the script's device and the CPU, and judges the output.
    ///
    /// # Errors
    /// Returns what the stage ends with.
    pub async fn run(
        &self,
        context: &dyn StageContext,
        stage: StageKind,
        script: &str,
    ) -> Result<(), StageError> {
        let failed = |reason: String| {
            StageError::Diagnosed(Diagnostic {
                stage,
                reason,
                subject: None,
            })
        };
        let script = Script::parse(script).map_err(failed)?;
        let name = format!("network-{}", script.precision);
        let mut networks = self.workload.networks.iter();
        let named = networks.find(|network| network.name == name);
        let cases = &named.ok_or_else(|| failed(format!("no {name}")))?.layers;
        let file = weight_file(cases, script.version).map_err(failed)?;
        let network = FileNetwork::load(cases, file).map_err(failed)?;
        let network = Stalling {
            inner: &network,
            at: script.stage_hangs,
            read: Cell::new(0),
            log: self.log.as_ref(),
        };
        let dispatcher = Dispatcher::default();
        dispatcher.add(Rc::new(CpuBackend::new()), &Permission::All);
        let mut others = script.device.split('+');
        let faulty = others.next().unwrap_or_default();
        let started = match &script.absent {
            Some(error) => Err(error.clone()),
            None => self.devices.start(faulty).await,
        };
        for plain in others.filter(|_| script.absent.is_none()) {
            match self.devices.start(plain).await {
                Err(error) => dispatcher.unavailable(plain, error),
                Ok(device) => {
                    let own = Script::parse(plain).map_err(failed)?;
                    let device = Faulty::new(device, &own, Rc::clone(&self.log));
                    dispatcher.add(Rc::new(device), &Permission::All);
                }
            }
        }
        match started {
            Err(error) => dispatcher.unavailable(faulty, error),
            Ok(device) => {
                let faulty = Faulty::new(device, &script, Rc::clone(&self.log));
                dispatcher.add(Rc::new(faulty), &Permission::All);
            }
        }
        let around = Surroundings {
            stage,
            dispatcher: &dispatcher,
            clock: self.clock,
            report: &|report: Report| {
                (self.log)(&format!("report {} {}", report.fraction, report.remaining));
            },
            note: &|note: Note| (self.log)(&describe(&note)),
            throughput: 1e10,
            tile_bytes: &tile_bytes,
            chunk_max: None,
        };
        let run = Run::new(context, around);
        let output = run.compute(&network).await?;
        let reference = uninterrupted(&CpuBackend::new(), cases).await;
        let far = deviation(&output, &reference.map_err(failed)?);
        let with = run.configuration();
        (self.log)(&format!(
            "computed {stage} on {} at {} {}",
            with.backend,
            with.memory_tier.name(),
            with.quality_tier.name()
        ));
        if far <= self.tolerance {
            Ok(())
        } else {
            Err(failed(format!("the output is {far} from the reference")))
        }
    }
}

/// The line of the log for a note.
#[must_use]
pub fn describe(note: &Note) -> String {
    match note {
        Note::Computed(layer, row, backend) => format!("tile {layer} {row} {backend}"),
        Note::Stored(address) => format!("stored {address}"),
        Note::Reused(layer, row) => format!("reused {layer} {row}"),
        Note::Discarded(number) => format!("discarded {number}"),
        Note::Lost => "lost".to_owned(),
        Note::Reacquired => "reacquired".to_owned(),
        Note::OnCpu(reason) => format!("on cpu: {reason}"),
    }
}
