//! What this native host brings for exact exports: OCCT from the folder that the script names, and what the system says of the process that has loaded it.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Instant;

use cad_ir::exact::{ExactKernel, ExactSolid, Identity, KernelFuture};
use cad_testkit::struck::{Means, Supply};
use core_contracts::component::SolidKernel;
use manifold_adapter::Manifold;
use occt_adapter::Occt;
use runtime_testkit::mocks::Edge;

/// The release that `scripts/native_occt.sh` builds.
pub const RELEASE: &str = "8.0.2";
const SHIPPED: &str = "PHOTO_TO_SOLID_OCCT";

pub const MEANS: Means = Means {
    kernel: |supply, edge| {
        Rc::new(Watched {
            kernel: occt(supply),
            edge,
        })
    },
    booleans: || Rc::new(Manifold) as Rc<dyn SolidKernel>,
    now: || {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        START.elapsed().as_secs_f64() * 1000.0
    },
    peak,
};

/// A folder that the script names in a variable. A missing variable must not look like a missing kernel.
pub fn folder(variable: &str) -> PathBuf {
    let folder = std::env::var_os(variable);
    assert!(folder.is_some(), "{variable} names no folder");
    folder.map(PathBuf::from).unwrap_or_default()
}

/// Where this process stands, as an export records it.
fn boundary() -> &'static str {
    match std::env::args().nth(1).as_deref() {
        Some(crate::app::HELPER) => "helper-process",
        _ => "thread",
    }
}

pub fn occt(supply: &Supply) -> Occt {
    let folder = match supply {
        Supply::Folder(folder) => PathBuf::from(folder),
        _ => folder(SHIPPED),
    };
    Occt::new(folder, boundary())
}

/// The kernel with a line for each library that the process has mapped, before the first wish for the kernel and after it.
struct Watched {
    kernel: Occt,
    edge: Rc<dyn Edge>,
}

impl ExactKernel for Watched {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        Box::pin(async move {
            let process = std::process::id();
            for path in mapped() {
                self.edge.log(&format!("mapped before {path}"));
            }
            self.edge
                .log(&format!("the exact kernel is opened in process {process}"));
            let opened = self.kernel.open().await;
            for path in mapped() {
                self.edge.log(&format!("mapped after {path}"));
            }
            opened
        })
    }
}

/// The files of dynamic libraries and frameworks that this process has mapped.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn mapped() -> Vec<String> {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let paths = maps
        .lines()
        .filter_map(|line| line.find('/').map(|at| line[at..].to_owned()));
    let mut paths: Vec<_> = paths.filter(|path| path.contains(".so")).collect();
    paths.sort();
    paths.dedup();
    paths
}

#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
fn mapped() -> Vec<String> {
    use std::ffi::{CStr, c_char};
    unsafe extern "C" {
        fn _dyld_image_count() -> u32;
        fn _dyld_get_image_name(index: u32) -> *const c_char;
    }
    // SAFETY: the function takes nothing and gives a number.
    let count = unsafe { _dyld_image_count() };
    let names = (0..count).filter_map(|index| {
        // SAFETY: an index past the end gives null, and a name lives as long as its image, which nothing unloads meanwhile.
        let name = unsafe { _dyld_get_image_name(index) };
        // SAFETY: a name that is not null is a text that ends in zero.
        (!name.is_null()).then(|| unsafe { CStr::from_ptr(name) })
    });
    names
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn mapped() -> Vec<String> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32EnumProcessModules, K32GetModuleFileNameExW,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut modules = [std::ptr::null_mut(); 1024];
    let mut needed = 0;
    let size = u32::try_from(size_of_val(&modules)).unwrap_or(u32::MAX);
    // SAFETY: the array has the size that is stated, and the handle stands for this process.
    let listed = unsafe {
        K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), size, &mut needed)
    };
    assert!(
        listed != 0 && needed <= size,
        "the modules cannot be listed"
    );
    let count = needed as usize / size_of_val(&modules[0]);
    let names = modules[..count].iter().map(|module| {
        let mut name = [0_u16; 1024];
        // SAFETY: the array has the length that is stated.
        let length = unsafe {
            K32GetModuleFileNameExW(
                GetCurrentProcess(),
                *module,
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        String::from_utf16_lossy(&name[..length as usize])
    });
    names.collect()
}

/// The most memory that this process has had in use, as the system counts it. The allocator of the test program does not see what C++ allocates.
#[cfg(unix)]
#[allow(unsafe_code)]
fn peak() -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: the place has the type that the call fills, and every field of it is a number, for which zero is sound.
    let usage = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
        usage.assume_init()
    };
    // Apple's systems give bytes and the others kibibytes.
    let unit = if cfg!(target_vendor = "apple") {
        1
    } else {
        1024
    };
    u64::try_from(usage.ru_maxrss).unwrap_or_default() * unit
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn peak() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the place has the type and the size that are stated, and the handle stands for this process.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    counters.PeakWorkingSetSize as u64
}
