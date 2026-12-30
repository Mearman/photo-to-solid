//! The checks that open the devices of a native host, for the suite of `cargo test` and for the program on mobile hosts.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use compute_backend::cpu::CpuBackend;
use compute_backend::gpu::Program;
use compute_backend::gpu::native::{Machine, NativeBackend};
use compute_backend::gpu::portable::{PortableBackend, Settings, WGPU};
use compute_backend::kernel::Operator;
use compute_backend::measure::Workbench;
use compute_backend::meter::Meter;
use core_contracts::LocalFuture;
use core_contracts::component::{BackendError, BackendRank, ComputeBackend, DeviceReport};
use core_contracts::limits::Limits;
use orchestrator::compute::{Clock, OUTPUT_TAIL, TileBounds};
use orchestrator::dispatch::{Dispatcher, Permission};
use orchestrator::gate::{Gate, HostKey, Journal, Measured, Measurer, Subject, Verdict};
use orchestrator::stereo::{NEAREST, PLANE_COST};
use pollster::block_on;
use serde::Deserialize;

use crate::reference::{Files, Reference, Tolerances, compare};
use crate::registering::{TILE_BYTES, on_cpu};
use crate::small_scene::{Built, Sample, alike, build, decode, ran_on, sample};
use crate::{Checked, Counter, ensure, kernels};

/// The files of the repository, or on a mobile host of the folder that holds those that the checks read.
pub struct Repository(pub PathBuf);

impl Repository {
    /// The folder that `WILLEME_FILES` names, or the workspace.
    #[must_use]
    pub fn found() -> Self {
        let workspace = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let named = std::env::var_os("WILLEME_FILES");
        Self(PathBuf::from(named.unwrap_or_else(|| workspace.into())))
    }

    /// The bytes of a file.
    ///
    /// # Errors
    /// Names the file that cannot be read.
    pub fn bytes(&self, path: impl AsRef<Path>) -> Checked<Vec<u8>> {
        let path = self.0.join(path);
        std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The text of a file.
    ///
    /// # Errors
    /// Names the file that cannot be read.
    pub fn text(&self, path: impl AsRef<Path>) -> Checked<String> {
        String::from_utf8(self.bytes(path)?).map_err(|error| error.to_string())
    }

    /// The project's thresholds.
    ///
    /// # Errors
    /// Returns why they cannot be read.
    pub fn limits(&self) -> Checked<Limits> {
        Limits::parse(&self.text("configs/limits.json")?).map_err(|error| error.to_string())
    }

    /// The tolerances of the parity manifest.
    ///
    /// # Errors
    /// Returns why they cannot be read.
    pub fn tolerances(&self) -> Checked<Tolerances> {
        Tolerances::read(&self.text("configs/parity_tolerances.json")?)
    }

    /// The photos of the small scene.
    ///
    /// # Errors
    /// Returns why they cannot be read.
    pub fn photos(&self) -> Checked<Vec<Vec<u8>>> {
        let file = |view| format!("tests/fixtures/measured/small-scene/photos/view-{view}.png");
        let files = (0..crate::small_scene::cameras().len()).map(|view| self.bytes(file(view)));
        decode(&files.collect::<Checked<Vec<_>>>()?)
    }

    /// What upstream gave for the small scene.
    ///
    /// # Errors
    /// Returns why it cannot be read.
    pub fn reference(&self) -> Checked<Reference> {
        let file = |name: &str| self.bytes(format!("tests/fixtures/measured/small-scene/{name}"));
        let files = Files {
            reference: file("reference.json")?,
            cloud: file("cloud.ply")?,
            mesh: file("mesh.ply")?,
        };
        files.parse()
    }

    /// The stored outputs of the scalar CPU kernels, by the kernel's name.
    ///
    /// # Errors
    /// Names the file that cannot be read.
    pub fn output(&self, folder: &str, kernel: &str) -> Checked<Vec<u8>> {
        self.bytes(format!("tests/fixtures/compute/{folder}/{kernel}.f32"))
    }

    fn tile_min(&self) -> Checked<u64> {
        let bytes = self.limits()?.scalar("tile_min", "bytes");
        bytes
            .map(|bytes| bytes as u64)
            .map_err(|error| error.to_string())
    }
}

/// Lets one test at a time use the GPU, since a driver that many threads open devices of can block for good.
pub fn gpu() -> MutexGuard<'static, ()> {
    static GPU: Mutex<()> = Mutex::new(());
    // A test that failed leaves nothing behind that the next one could trip over.
    GPU.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The environment of the plan in which the checks run, if any.
fn environment() -> Option<String> {
    std::env::var("WILLEME_ENVIRONMENT").ok()
}

/// Whether the plan names this environment for the checks on a GPU. Outside the plan's environments a device is used where there is one.
fn assures_gpu() -> bool {
    let named = ["linux-ci", "mac-local", "slurm-gpu"];
    environment().is_some_and(|name| named.contains(&name.as_str()))
}

/// Opens a backend by its name.
///
/// # Errors
/// Returns why it does not start.
pub fn open(
    name: &str,
    tile_min: u64,
    meter: Meter,
) -> Result<Rc<dyn ComputeBackend>, BackendError> {
    match name {
        WGPU => {
            let opened = block_on(PortableBackend::new(Settings::new(tile_min), meter))?;
            Ok(Rc::new(opened))
        }
        #[cfg(target_vendor = "apple")]
        "metal" => Ok(Rc::new(compute_backend::gpu::metal::backend(
            None, tile_min, meter,
        )?)),
        #[cfg(any(target_os = "linux", windows))]
        "cuda" => {
            use compute_backend::gpu::cuda::{backend, driver_library};
            Ok(Rc::new(backend(driver_library(), tile_min, meter)?))
        }
        #[cfg(any(target_os = "linux", target_os = "android", windows))]
        "vulkan" | "vulkan-software" => {
            use compute_backend::gpu::vulkan::{DeviceChoice, backend, driver_library};
            let choice = match name {
                "vulkan-software" => DeviceChoice::Software,
                _ if cfg!(target_os = "android") => DeviceChoice::Any,
                _ => DeviceChoice::Gpu,
            };
            Ok(Rc::new(backend(driver_library(), choice, tile_min, meter)?))
        }
        _ => Err(BackendError::Unavailable(format!(
            "this build has no backend {name}"
        ))),
    }
}

/// The native backends that `A-128` requires on this platform.
fn required() -> &'static [&'static str] {
    if cfg!(target_vendor = "apple") {
        &["metal"]
    } else if cfg!(target_os = "android") {
        &["vulkan"]
    } else {
        &["cuda", "vulkan"]
    }
}

/// Whether a reason for an unavailable backend is the system's own: the library of the driver that did not load, or the call of the driver that gave no device. That a build lacks the backend is no such reason.
fn of_driver(reason: &str) -> bool {
    #[cfg(any(target_os = "linux", windows))]
    let libraries = [
        compute_backend::gpu::cuda::driver_library(),
        compute_backend::gpu::vulkan::driver_library(),
    ];
    #[cfg(not(any(target_os = "linux", windows)))]
    let libraries: [&str; 0] = [];
    libraries.iter().any(|library| reason.contains(library))
        || ["returned", "found no device"]
            .iter()
            .any(|result| reason.contains(result))
}

/// A device that computes nothing. It shows what a native backend registers on a host without a GPU, since every native backend is the same code on another machine.
struct NoMachine;

impl Machine for NoMachine {
    fn report(&self) -> DeviceReport {
        DeviceReport {
            rank: BackendRank::NativeGpu,
            device: "none".to_owned(),
            software: true,
            version: None,
        }
    }

    fn largest_buffer(&self) -> u64 {
        u64::MAX
    }

    fn execute(
        &self,
        _: &Program<'_>,
        _: Operator,
        _: &Meter,
        _: &mut Vec<String>,
    ) -> Result<Vec<u8>, BackendError> {
        Err(BackendError::Unavailable("there is no machine".to_owned()))
    }
}

/// Fails unless a native backend registers both kernels, whether or not this host has a device for one.
fn registered() -> Checked {
    let backend = NativeBackend::new("none", || Ok(NoMachine), 1, Meter::new());
    let backend = backend.map_err(|error| error.to_string())?;
    let kernels = backend.kernels();
    for kernel in [NEAREST, PLANE_COST] {
        ensure(kernels.iter().any(|own| own == kernel), || {
            format!("the native backends do not register {kernel}")
        })?;
    }
    Ok(())
}

/// The native backends that the plan names for this environment. Outside of its environments, those that open.
fn natives(tile_min: u64) -> Vec<&'static str> {
    match environment().as_deref() {
        _ if cfg!(target_os = "android") => vec!["vulkan"],
        _ if cfg!(target_os = "ios") => vec!["metal"],
        Some("mac-local") => vec!["metal"],
        Some("slurm-gpu") => vec!["cuda", "vulkan"],
        Some("linux-ci") => vec!["vulkan-software"],
        Some(_) => Vec::new(),
        None => {
            let known = ["metal", "cuda", "vulkan", "vulkan-software"];
            let opens = |name: &&str| open(name, tile_min, Meter::new()).is_ok();
            known.into_iter().filter(opens).collect()
        }
    }
}

/// The portable backend, or `None` with a line in the log where the plan assures no adapter and there is none.
fn portable(settings: Settings, meter: &Meter) -> Checked<Option<Rc<PortableBackend>>> {
    match block_on(PortableBackend::new(settings, meter.clone())) {
        Ok(backend) => Ok(Some(Rc::new(backend))),
        Err(BackendError::Unavailable(reason)) if !assures_gpu() => {
            println!("no adapter: {reason}");
            Ok(None)
        }
        Err(error) => Err(format!("wgpu: {error}")),
    }
}

/// The GPU backends of a host.
pub struct Devices {
    /// Those that use the interface of the system or the maker.
    pub natives: Vec<Rc<dyn ComputeBackend>>,
    /// The one that every host with an adapter shares.
    pub portable: Option<Rc<PortableBackend>>,
}

/// The GPU backends on which the plan has kernels dispatched in this environment: the native ones, and the portable one unless the host has no adapter and need not have one.
///
/// # Errors
/// Returns why one that the environment must have does not open.
pub fn devices(repository: &Repository) -> Checked<Devices> {
    let least = repository.tile_min()?;
    let mut found = Vec::new();
    for name in natives(least) {
        found.extend(opened(name, least)?);
    }
    Ok(Devices {
        natives: found,
        portable: portable(Settings::new(least), &Meter::new())?,
    })
}

/// Opens a backend that the environment has, or `None` on a simulator without a device, which says so with the system's own result.
fn opened(name: &str, tile_min: u64) -> Checked<Option<Rc<dyn ComputeBackend>>> {
    match open(name, tile_min, Meter::new()) {
        Ok(backend) => Ok(Some(backend)),
        Err(BackendError::Unavailable(reason)) if cfg!(target_os = "ios") && of_driver(&reason) => {
            println!("{name} is unavailable: {reason}");
            Ok(None)
        }
        Err(error) => Err(format!("{name}: {error}")),
    }
}

/// The CPU, and before it a backend that is forced on.
fn forced(backend: Rc<dyn ComputeBackend>) -> Dispatcher {
    let dispatcher = on_cpu();
    dispatcher.add(backend, &Permission::All);
    dispatcher
}

fn on(repository: &Repository, dispatcher: &Dispatcher, tile_bytes: u64) -> Checked<Sample> {
    block_on(sample(&repository.photos()?, dispatcher, tile_bytes))
}

/// Both kernels run through `wgpu` on the adapter, with native backends disabled, and give what the CPU gives.
///
/// # Errors
/// Returns the first thing that is not so.
pub fn matching_on_wgpu(repository: &Repository) -> Checked {
    let _gpu = gpu();
    let settings = Settings::new(repository.tile_min()?);
    let Some(backend) = portable(settings, &Meter::new())? else {
        return Ok(());
    };
    println!("{:?} through {}", backend.device(), backend.interface());
    ensure(backend.device().rank == BackendRank::PortableGpu, || {
        "the adapter counts as another kind of backend".to_owned()
    })?;
    let found = on(repository, &forced(backend.clone()), TILE_BYTES)?;
    ran_on(&found.ran, WGPU)?;
    // The device's own log, which no name of a backend can stand in for.
    let dispatched: BTreeSet<String> = backend.take_dispatched().into_iter().collect();
    ensure(
        dispatched == BTreeSet::from([NEAREST, PLANE_COST].map(str::to_owned)),
        || format!("the device ran {dispatched:?}"),
    )?;
    let by_cpu = on(repository, &on_cpu(), TILE_BYTES)?;
    ran_on(&by_cpu.ran, "cpu")?;
    alike(&by_cpu, &found, repository.tolerances()?.surface)
}

/// Both kernels keep every allocation within limits that are reduced to the defaults of WebGPU and to a single tile.
///
/// # Errors
/// Returns the first thing that is not so.
pub fn matching_within_limits(repository: &Repository) -> Checked {
    let _gpu = gpu();
    let least = repository.tile_min()?;
    let workload =
        kernels::workload(&repository.text("tests/fixtures/compute/dispatch_workload.json")?)?;
    for reduced in [(256 << 20, 128 << 20), (least, least)] {
        let meter = Meter::new();
        let settings = Settings {
            reduced: Some(reduced),
            ..Settings::new(least)
        };
        let Some(backend) = portable(settings, &meter)? else {
            return Ok(());
        };
        let granted = reduced.0.min(reduced.1);
        ensure(backend.largest_buffer() == Some(granted), || {
            format!("{:?} was granted", backend.granted())
        })?;
        // No budget of the host bounds the tiles, so only the limits do.
        let found = on(repository, &forced(backend.clone()), 1 << 40)?;
        ran_on(&found.ran, WGPU)?;
        ensure(meter.largest() > 0 && meter.largest() <= granted, || {
            format!(
                "a buffer has {} bytes of {granted} granted",
                meter.largest()
            )
        })?;
        // Inputs many times larger than the limits, of which each kernel computes the first tile.
        for case in &workload.timing {
            let whole = kernels::wide(case, 1 << 21).layer()?;
            let bounds = TileBounds {
                tile_bytes: 1 << 40,
                largest_buffer: backend.largest_buffer(),
                chunk_max: None,
            };
            let tiles = whole.tiles(bounds).map_err(|error| error.to_string())?;
            ensure(tiles.len() > 1, || format!("{} is whole", case.kernel))?;
            for tile in &tiles {
                let rows = tile.end - tile.start;
                let weights = u64::from(rows * whole.weight_rows) * whole.row_bytes;
                let output = whole.output_bytes(rows) + OUTPUT_TAIL;
                ensure(weights <= granted && output <= granted, || {
                    format!(
                        "a tile of {} takes {weights} and {output} bytes",
                        case.kernel
                    )
                })?;
            }
            let first = kernels::wide(case, tiles[0].end - tiles[0].start);
            meter.reset();
            block_on(kernels::output(backend.as_ref(), &first))?;
            let largest = meter.largest();
            println!(
                "{}: {largest} bytes at most, of {granted} granted",
                case.kernel
            );
            // A tile that left most of the room would not show that the limit held it back.
            ensure(largest <= granted && 2 * largest > granted, || {
                format!(
                    "a buffer of {} has {largest} bytes, of {granted} granted",
                    case.kernel
                )
            })?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Notes(RefCell<BTreeMap<String, String>>);

impl Journal for Notes {
    fn load<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Option<String>> {
        Box::pin(std::future::ready(self.0.borrow().get(name).cloned()))
    }

    fn store<'a>(&'a self, name: &'a str, text: &'a str) -> LocalFuture<'a, Result<(), String>> {
        self.0.borrow_mut().insert(name.to_owned(), text.to_owned());
        Box::pin(std::future::ready(Ok(())))
    }
}

struct Watch(Instant);

impl Clock for Watch {
    fn milliseconds(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1e3
    }
}

struct Bench<'a> {
    bench: Workbench<'a>,
    backend: Rc<dyn ComputeBackend>,
    portable: Option<Rc<dyn ComputeBackend>>,
}

impl Measurer for Bench<'_> {
    fn measure<'a>(&'a self, _: &'a Subject) -> LocalFuture<'a, Result<Measured, String>> {
        let portable = self.portable.as_deref();
        let measured = self
            .bench
            .measure(self.backend.as_ref(), portable, portable);
        Box::pin(measured)
    }
}

/// The form in which the gate stores a finished measurement.
#[derive(Deserialize)]
struct Entry {
    done: (HostKey, Measured),
}

/// What the gate stores about a backend, and its verdict.
fn admitted(
    repository: &Repository,
    name: &str,
    backend: &Rc<dyn ComputeBackend>,
) -> Checked<(Measured, Verdict)> {
    let workload =
        kernels::workload(&repository.text("tests/fixtures/compute/dispatch_workload.json")?)?;
    let tolerance = kernels::tolerance(&repository.text("configs/parity_tolerances.json")?)?;
    let clock = Watch(Instant::now());
    let beside = name != WGPU;
    let measurer = Bench {
        bench: Workbench {
            workload: &workload,
            tolerance: &|_| tolerance,
            clock: &clock,
            unit: &|| {},
        },
        backend: Rc::clone(backend),
        portable: beside
            .then(|| open(WGPU, repository.tile_min().ok()?, Meter::new()).ok())
            .flatten(),
    };
    let subject = if beside {
        Subject::Native(name.to_owned())
    } else {
        Subject::Portable(name.to_owned())
    };
    let device = backend.device();
    let key = HostKey {
        build: env!("CARGO_PKG_VERSION").to_owned(),
        operating_system: std::env::consts::OS.to_owned(),
        device: device.device,
        version: device.version,
    };
    let journal = Notes::default();
    let gate = Gate::new(&journal, &repository.limits()?).map_err(|error| error.to_string())?;
    let verdict = block_on(gate.admit(&subject, &key, &measurer));
    let stored = journal.0.into_inner().into_values().next();
    let stored =
        stored.ok_or_else(|| format!("the gate stored nothing about {name}: {verdict:?}"))?;
    println!("gate {name}: {stored}");
    let Entry {
        done: (own, measured),
    } = serde_json::from_str(&stored).map_err(|error| format!("{error}: {stored}"))?;
    ensure(own == key, || {
        format!("the gate stored {own:?} for {key:?}")
    })?;
    Ok((measured, verdict))
}

/// Both kernels run on each native backend that the environment names, forced on, within tolerance of the CPU. Without forcing, the gate's log shows how each of these backends and `wgpu` compares.
///
/// # Errors
/// Returns the first thing that is not so.
pub fn matching_on_native(repository: &Repository) -> Checked {
    let _gpu = gpu();
    let least = repository.tile_min()?;
    let names = natives(least);
    if environment().is_none() && names.is_empty() {
        println!("no native backend opens here");
    }
    registered()?;
    let by_cpu = on(repository, &on_cpu(), TILE_BYTES)?;
    for name in names {
        let Some(backend) = opened(name, least)? else {
            continue;
        };
        println!("{name}: {:?}", backend.device());
        agrees_with_cpu(repository, backend.as_ref())?;
        let found = on(repository, &forced(Rc::clone(&backend)), TILE_BYTES)?;
        ran_on(&found.ran, &backend.info().id)?;
        alike(&by_cpu, &found, repository.tolerances()?.surface)?;
        gate_compares(repository, name, &backend)?;
    }
    if let Some(backend) = portable(Settings::new(least), &Meter::new())? {
        gate_compares(repository, WGPU, &(backend as Rc<dyn ComputeBackend>))?;
    }
    Ok(())
}

/// Each native backend that the platform requires registers both kernels, and gives what the CPU gives for them, or reports itself unavailable with the driver's own result. The gate's log shows the comparison of each one that opens.
///
/// # Errors
/// Returns the first thing that is not so.
pub fn matching_by_platform(repository: &Repository) -> Checked {
    let _gpu = gpu();
    let least = repository.tile_min()?;
    registered()?;
    for name in required() {
        match open(name, least, Meter::new()) {
            Ok(backend) => {
                println!("{name}: {:?}", backend.device());
                agrees_with_cpu(repository, backend.as_ref())?;
                gate_compares(repository, name, &backend)?;
            }
            Err(BackendError::Unavailable(reason)) if of_driver(&reason) => {
                println!("{name} is unavailable: {reason}");
            }
            Err(error) => return Err(format!("{name}: {error}")),
        }
    }
    Ok(())
}

/// Fails unless a backend gives for both kernels what the CPU gives, within tolerance.
fn agrees_with_cpu(repository: &Repository, backend: &dyn ComputeBackend) -> Checked {
    let workload =
        kernels::workload(&repository.text("tests/fixtures/compute/dispatch_workload.json")?)?;
    let tolerance = kernels::tolerance(&repository.text("configs/parity_tolerances.json")?)?;
    let of_cpu = |kernel: &str| {
        let case = workload.cases.iter().find(|case| case.kernel == kernel);
        block_on(kernels::output(
            &CpuBackend::new(),
            case.ok_or("no such case")?,
        ))
    };
    block_on(kernels::compare(backend, &workload, tolerance, &of_cpu))
}

/// Fails unless the gate's log has a comparison of both kernels that holds.
fn gate_compares(repository: &Repository, name: &str, backend: &Rc<dyn ComputeBackend>) -> Checked {
    let (measured, verdict) = admitted(repository, name, backend)?;
    println!("verdict on {name}: {verdict:?}");
    for kernel in [NEAREST, PLANE_COST] {
        let compared = measured.kernels.get(kernel);
        ensure(
            compared.is_some_and(orchestrator::gate::Comparison::holds),
            || format!("the gate's log of {name} shows {compared:?} for {kernel}"),
        )?;
    }
    Ok(())
}

/// Reconstructs the small scene on the best backend of this host, and compares it with upstream's result. The report names what ran.
///
/// # Errors
/// Returns why a stage failed, or what is beyond its tolerance.
pub fn small_scene(repository: &Repository) -> Checked<Built> {
    let _gpu = gpu();
    let least = repository.tile_min()?;
    let device = natives(least).into_iter().chain([WGPU]);
    let device = device
        .map(|name| open(name, least, Meter::new()))
        .find_map(Result::ok);
    let dispatcher = device.map_or_else(on_cpu, forced);
    let ids: BTreeSet<String> = [NEAREST, PLANE_COST]
        .iter()
        .filter_map(|kernel| Some(dispatcher.route(kernel)?.info().id))
        .collect();
    let photos = repository.photos()?;
    let built = block_on(build(&photos, &dispatcher, &Counter::new()))?;
    println!(
        "report: matching and depth estimation ran on {:?}",
        built.ran
    );
    let [id] = ids.iter().collect::<Vec<_>>()[..] else {
        return Err(format!("the kernels go to {ids:?}"));
    };
    ran_on(&built.ran, id)?;
    compare(
        &built.outcome(),
        &repository.reference()?,
        &repository.tolerances()?,
    )?;
    Ok(built)
}
