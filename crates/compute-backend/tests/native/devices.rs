//! The native backends that this environment dispatches, by name, in every process of the suite.

use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::gpu::portable::{PortableBackend, Settings};
use compute_backend::kernel::WeightPrecision;
use compute_backend::meter::Meter;
use compute_backend::testing::{Devices, Rehearsal};
use core_contracts::LocalFuture;
use core_contracts::component::{BackendError, ComputeBackend};
use core_contracts::names::StageKind;
use core_contracts::stage::{StageContext, StageError};
use probe_native::MonotonicClock;
use runtime_testkit::mocks::Compute;

use crate::common::{TILE_MIN, tolerance, workload};

/// A backend, and a way to take what ran on it: each kernel with its pipelines or its device.
pub struct Native {
    pub backend: Rc<dyn ComputeBackend>,
    pub ran: Box<dyn Fn() -> Vec<(String, Vec<String>)>>,
}

/// What one of the backends returns when it opens.
pub type Opened = Result<Native, BackendError>;

/// Whether the suite runs in this environment of the plan.
pub fn environment(name: &str) -> bool {
    std::env::var("PHOTO_TO_SOLID_ENVIRONMENT").as_deref() == Ok(name)
}

/// Whether the suite runs outside the plan's environments, on whatever computer a developer has. Only the backends that open there are then dispatched.
fn is_free() -> bool {
    std::env::var_os("PHOTO_TO_SOLID_ENVIRONMENT").is_none()
}

fn opening(names: &[&'static str]) -> Vec<&'static str> {
    let opens = |name: &&&str| open(name, &Meter::new()).is_ok();
    names.iter().filter(opens).copied().collect()
}

/// The GPU backends that must be dispatched here.
pub fn gpus() -> Vec<&'static str> {
    if cfg!(target_vendor = "apple") {
        vec!["metal"]
    } else if cfg!(target_os = "android") {
        vec!["vulkan"]
    } else if cfg!(windows) || environment("slurm-gpu") {
        vec!["cuda", "vulkan"]
    } else if is_free() {
        opening(&["cuda", "vulkan", "vulkan-software"])
    } else {
        vec!["vulkan-software"]
    }
}

/// The neural path that must be dispatched here.
pub fn neural() -> Vec<&'static str> {
    if cfg!(target_vendor = "apple") {
        vec!["core-ml"]
    } else if cfg!(target_os = "android") {
        vec!["litert"]
    } else if cfg!(windows) {
        vec!["windows-ml"]
    } else if environment("slurm-gpu") {
        Vec::new()
    } else if is_free() {
        opening(&["openvino"])
    } else {
        vec!["openvino"]
    }
}

/// Whether a missing device is allowed to report itself unavailable, because the environment assures none.
pub fn may_lack_gpu() -> bool {
    cfg!(any(windows, target_os = "ios"))
}

/// Every backend that this environment dispatches.
pub fn all() -> Vec<&'static str> {
    neural().into_iter().chain(gpus()).collect()
}

macro_rules! gpu {
    ($opened:expr) => {{
        let backend = Rc::new($opened?);
        let log = Rc::clone(&backend);
        let ran = move || {
            let ran = log.take_dispatched().into_iter();
            ran.map(|one| (one.kernel, one.pipelines)).collect()
        };
        Ok(Native {
            backend,
            ran: Box::new(ran),
        })
    }};
}

macro_rules! accelerator {
    ($opened:expr) => {{
        let backend = Rc::new($opened?);
        let log = Rc::clone(&backend);
        let ran = move || {
            let ran = log.take_ran().into_iter();
            ran.map(|(kernel, device)| (kernel, vec![device])).collect()
        };
        Ok(Native {
            backend,
            ran: Box::new(ran),
        })
    }};
}

/// The OpenVINO library that the setup script installs, or the one beside the application.
#[cfg(target_os = "linux")]
pub fn openvino_library() -> String {
    let named = std::env::var("PHOTO_TO_SOLID_OPENVINO");
    named.unwrap_or_else(|_| compute_backend::neural::openvino::LIBRARY.to_owned())
}

/// The device under which the harness lists its plug-in, which computes on the processor.
#[cfg(target_os = "android")]
pub const PLUG_IN: &str = "CPU through the test plug-in";

/// LiteRT's library, which the suite's script builds and puts beside the program.
#[cfg(target_os = "android")]
pub fn litert_library() -> String {
    let path = crate::common::root().join(compute_backend::neural::litert::LIBRARY);
    path.to_str().unwrap().to_owned()
}

/// The harness's plug-in under a name. With `declines` it takes no operator.
#[cfg(target_os = "android")]
pub fn plug_in(name: &str, declines: bool) -> compute_backend::neural::litert::PlugIn {
    let library = crate::common::root().join("liblitert_plug_in.so");
    let option = |name: &str, value: String| (name.to_owned(), value);
    compute_backend::neural::litert::PlugIn {
        name: name.to_owned(),
        library: library.to_str().unwrap().to_owned(),
        options: vec![
            option("runtime", litert_library()),
            option("declines", declines.to_string()),
        ],
    }
}

/// Opens the backend with this name.
pub fn open(name: &str, meter: &Meter) -> Opened {
    let meter = meter.clone();
    match name {
        #[cfg(target_vendor = "apple")]
        "metal" => gpu!(compute_backend::gpu::metal::backend(None, TILE_MIN, meter)),
        #[cfg(target_vendor = "apple")]
        "core-ml" => accelerator!(compute_backend::neural::core_ml::backend(meter)),
        #[cfg(any(target_os = "linux", windows))]
        "cuda" => {
            use compute_backend::gpu::cuda::{backend, driver_library};
            gpu!(backend(driver_library(), TILE_MIN, meter))
        }
        #[cfg(any(target_os = "linux", target_os = "android", windows))]
        "vulkan" | "vulkan-software" => {
            use compute_backend::gpu::vulkan::{DeviceChoice, backend, driver_library};
            let choice = match name {
                "vulkan-software" => DeviceChoice::Software,
                _ if cfg!(target_os = "android") => DeviceChoice::Any,
                _ => DeviceChoice::Gpu,
            };
            gpu!(backend(driver_library(), choice, TILE_MIN, meter))
        }
        #[cfg(target_os = "linux")]
        "openvino" => {
            let library = openvino_library();
            accelerator!(compute_backend::neural::openvino::backend(
                &library, None, meter
            ))
        }
        #[cfg(target_os = "android")]
        "litert" => accelerator!(compute_backend::neural::litert::backend(
            &litert_library(),
            vec![plug_in(PLUG_IN, false)],
            meter
        )),
        #[cfg(windows)]
        "windows-ml" => {
            use compute_backend::neural::windows_ml::{PACKAGE, backend};
            accelerator!(backend(PACKAGE, None, meter))
        }
        "wgpu" => {
            let backend = PortableBackend::new(Settings::new(TILE_MIN), meter);
            let backend = Rc::new(pollster::block_on(backend)?);
            let log = Rc::clone(&backend);
            let ran = move || {
                let ran = log.take_dispatched().into_iter();
                ran.map(|kernel| (kernel, Vec::new())).collect()
            };
            Ok(Native {
                backend,
                ran: Box::new(ran),
            })
        }
        "cpu" => Ok(Native {
            backend: Rc::new(CpuBackend::new()),
            ran: Box::new(Vec::new),
        }),
        _ => Err(BackendError::Unavailable(format!(
            "this build has no backend {name}"
        ))),
    }
}

/// Opens a backend that must be there.
pub fn required(name: &str, meter: &Meter) -> Native {
    open(name, meter).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// The portable backend, or `None` where the environment has no adapter.
pub fn portable(meter: &Meter) -> Option<Native> {
    open("wgpu", meter).ok()
}

/// What Android gives only to an application.
#[cfg(target_os = "android")]
pub mod application {
    use std::sync::OnceLock;

    use jni::objects::GlobalRef;
    use jni::{JNIEnv, JavaVM};
    use probe_native::ActivityManager;

    /// The virtual machine with its `ActivityManager`, once the system has started the application.
    pub static GIVEN: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

    fn given() -> &'static (JavaVM, GlobalRef) {
        GIVEN.get().expect("this program is no application")
    }

    /// The manager as the shell of the product hands it over.
    pub fn manager() -> ActivityManager {
        let (machine, manager) = given();
        #[allow(unsafe_code)]
        // SAFETY: the pointer is that of the only virtual machine, which lives as long as the process.
        let machine = unsafe { JavaVM::from_raw(machine.get_java_vm_pointer()) };
        ActivityManager::new(machine.unwrap(), manager.clone())
    }

    /// The field `availMem` that the harness reads with a call of its own.
    pub fn available() -> u64 {
        let (machine, manager) = given();
        let mut java = machine.attach_current_thread().unwrap();
        let read = |java: &mut JNIEnv<'_>| {
            let class = java.find_class("android/app/ActivityManager$MemoryInfo")?;
            let information = java.new_object(&class, "()V", &[])?;
            let signature = "(Landroid/app/ActivityManager$MemoryInfo;)V";
            let argument = [(&information).into()];
            java.call_method(manager, "getMemoryInfo", signature, &argument)?;
            java.get_field(&information, "availMem", "J")?.j()
        };
        read(&mut java).unwrap().try_into().unwrap()
    }
}

struct Here;

impl Devices for Here {
    fn start<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Rc<dyn ComputeBackend>, BackendError>> {
        let opened = open(name, &Meter::new()).map(|native| native.backend);
        Box::pin(std::future::ready(opened))
    }
}

struct Scripted;

impl Compute for Scripted {
    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        stage: StageKind,
        script: &'a str,
        log: Rc<dyn Fn(&str)>,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            let rehearsal = Rehearsal {
                workload: &workload(),
                tolerance: tolerance(WeightPrecision::Int8),
                clock: &MonotonicClock::new(),
                devices: &Here,
                log,
            };
            rehearsal.run(context, stage, script).await
        })
    }
}

/// What carries out the act `compute` in the processes of this suite.
pub fn scripted() -> Rc<dyn Compute> {
    Rc::new(Scripted)
}
