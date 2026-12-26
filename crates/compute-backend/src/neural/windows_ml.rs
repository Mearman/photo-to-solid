//! The Windows ML path. It calls the ONNX Runtime of the shared Windows App Runtime package and registers the hardware providers that are installed there. It downloads and installs nothing (`A-129`).

use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::{Mutex, PoisonError};

use core_contracts::component::BackendError;
use windows_sys::Win32::Storage::Packaging::Appx::{
    PackageDependencyProcessorArchitectures_Arm64, PackageDependencyProcessorArchitectures_X64,
};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapFree};

use super::onnx::OnnxRuntime;
use super::providers::{Catalogue, Provider, Readiness};
use super::{NeuralBackend, StandIn, interface};
use crate::meter::Meter;

/// The identifier of this backend.
pub const WINDOWS_ML: &str = "windows-ml";
/// The family of the framework package that holds the runtime.
pub const PACKAGE: &str = "Microsoft.WindowsAppRuntime.2_8wekyb3d8bbwe";
const CATALOGUE: &str = "Microsoft.Windows.AI.MachineLearning.dll";
const RUNTIME: &str = "onnxruntime.dll";

type Handle = *mut c_void;

/// What the catalogue tells of a provider.
#[repr(C)]
struct Information {
    name: *const c_char,
    version: *const c_char,
    family: *const c_char,
    library: *const c_char,
    root: *const c_char,
    readiness: c_int,
    certification: c_int,
}

type Listed = unsafe extern "system" fn(Handle, *const Information, Handle) -> c_int;

interface! { Interface {
    create = b"WinMLEpCatalogCreate\0": unsafe extern "system" fn(*mut Handle) -> c_int,
    release = b"WinMLEpCatalogRelease\0": unsafe extern "system" fn(Handle),
    list = b"WinMLEpCatalogEnumProviders\0": unsafe extern "system" fn(Handle, Listed, Handle) -> c_int,
    find = b"WinMLEpCatalogFindProvider\0": unsafe extern "system" fn(Handle, *const c_char, *const c_char, *mut Handle) -> c_int,
    ready = b"WinMLEpEnsureReady\0": unsafe extern "system" fn(Handle) -> c_int,
    library_size = b"WinMLEpGetLibraryPathSize\0": unsafe extern "system" fn(Handle, *mut usize) -> c_int,
    library = b"WinMLEpGetLibraryPath\0": unsafe extern "system" fn(Handle, usize, *mut c_char, *mut usize) -> c_int,
}}

// Windows 10 lacks these functions, so they are looked up when they are needed and not when the program starts.
interface! { Packages {
    find = b"TryCreatePackageDependency\0": unsafe extern "system" fn(Handle, *const u16, u64, c_int, c_int, *const u16, c_int, *mut *mut u16) -> c_int,
    join = b"AddPackageDependency\0": unsafe extern "system" fn(*const u16, c_int, c_int, *mut Handle, *mut *mut u16) -> c_int,
}}

/// Judges the result of a call to Windows.
fn check(result: c_int, call: &str) -> Result<(), BackendError> {
    if result >= 0 {
        return Ok(());
    }
    Err(BackendError::Unavailable(format!(
        "{call} returned {result:#010x}"
    )))
}

/// Joins the installed framework package to this process, whose libraries can then be loaded by name.
#[allow(unsafe_code)]
fn join(package: &str) -> Result<(), BackendError> {
    /// The packages that this process has joined, each of which it needs only once.
    static JOINED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut known = JOINED.lock().unwrap_or_else(PoisonError::into_inner);
    if known.contains(package) {
        return Ok(());
    }
    let Ok(packages) = Packages::load("kernelbase.dll") else {
        // On Windows 10 only a package manifest joins the framework, and then the process has had it from the start.
        return Ok(());
    };
    let family: Vec<u16> = package.encode_utf16().chain([0]).collect();
    let machine = if cfg!(target_arch = "aarch64") {
        PackageDependencyProcessorArchitectures_Arm64
    } else {
        PackageDependencyProcessorArchitectures_X64
    };
    let (mut dependency, mut context, mut joined) = (null_mut(), null_mut(), null_mut());
    // SAFETY: the texts end with a zero and outlive the calls, and what Windows allocates is given back once. Any version of the family will do, and the dependency ends with the process.
    unsafe {
        let find = packages.find;
        let found = find(
            null_mut(),
            family.as_ptr(),
            0,
            machine,
            0,
            std::ptr::null(),
            0,
            &raw mut dependency,
        );
        check(found, "TryCreatePackageDependency")?;
        let result = (packages.join)(dependency, 0, 0, &raw mut context, &raw mut joined);
        for text in [dependency, joined] {
            if !text.is_null() {
                HeapFree(GetProcessHeap(), 0, text.cast());
            }
        }
        check(result, "AddPackageDependency")?;
    }
    known.insert(package.to_owned());
    Ok(())
}

/// The system's list of hardware providers.
struct Installed {
    interface: Interface,
    handle: Handle,
}

impl Installed {
    #[allow(unsafe_code)]
    fn open(package: &str) -> Result<Self, BackendError> {
        let named = |error: BackendError| BackendError::Unavailable(format!("{package}: {error}"));
        join(package).map_err(named)?;
        let interface = Interface::load(CATALOGUE).map_err(named)?;
        let mut handle = null_mut();
        // SAFETY: the pointer is to a local, and the catalogue is given back when the value is dropped.
        let result = unsafe { (interface.create)(&raw mut handle) };
        check(result, "WinMLEpCatalogCreate")?;
        Ok(Self { interface, handle })
    }
}

impl Drop for Installed {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the catalogue is given back once.
        unsafe { (self.interface.release)(self.handle) };
    }
}

/// Copies one provider into the list that the last argument points to.
#[allow(unsafe_code)]
unsafe extern "system" fn note(_: Handle, provider: *const Information, list: Handle) -> c_int {
    let text = |text: *const c_char| {
        if text.is_null() {
            return None;
        }
        // SAFETY: the catalogue gives texts that end with a zero and live during this call.
        let text = unsafe { CStr::from_ptr(text) };
        Some(text.to_string_lossy().into_owned())
    };
    // SAFETY: the caller gives a structure of this kind and passes the list on as it got it.
    let (provider, list) = unsafe { (&*provider, &mut *list.cast::<Vec<Provider>>()) };
    let readiness = match provider.readiness {
        0 => Readiness::Ready,
        1 => Readiness::NotReady,
        _ => Readiness::NotPresent,
    };
    list.push(Provider {
        name: text(provider.name).unwrap_or_default(),
        version: text(provider.version).filter(|version| !version.is_empty()),
        readiness,
    });
    1
}

impl Catalogue for Installed {
    #[allow(unsafe_code)]
    fn providers(&self) -> Result<Vec<Provider>, BackendError> {
        let mut found: Vec<Provider> = Vec::new();
        // SAFETY: the function is called only during this call, while the list exists.
        let result = unsafe { (self.interface.list)(self.handle, note, (&raw mut found).cast()) };
        check(result, "WinMLEpCatalogEnumProviders")?;
        Ok(found)
    }

    #[allow(unsafe_code)]
    fn library(&self, provider: &Provider) -> Result<String, BackendError> {
        let name = CString::new(provider.name.as_str());
        let name = name.map_err(|error| BackendError::Unavailable(error.to_string()))?;
        let (mut found, mut size) = (null_mut(), 0);
        // SAFETY: the name outlives the calls, the provider belongs to the catalogue, and the text has the size that the catalogue asks for.
        unsafe {
            let find = self.interface.find;
            let result = find(self.handle, name.as_ptr(), std::ptr::null(), &raw mut found);
            check(result, "WinMLEpCatalogFindProvider")?;
            if provider.readiness == Readiness::NotReady {
                check((self.interface.ready)(found), "WinMLEpEnsureReady")?;
            }
            let result = (self.interface.library_size)(found, &raw mut size);
            check(result, "WinMLEpGetLibraryPathSize")?;
            let mut path = vec![0u8; size];
            let target = path.as_mut_ptr().cast();
            let result = (self.interface.library)(found, size, target, null_mut());
            check(result, "WinMLEpGetLibraryPath")?;
            let path = CStr::from_bytes_until_nul(&path);
            let path = path.map_err(|error| BackendError::Unavailable(error.to_string()))?;
            Ok(path.to_string_lossy().into_owned())
        }
    }
}

/// Opens the Windows ML path through the framework package of this family, which is [`PACKAGE`].
///
/// # Errors
/// Returns [`BackendError::Unavailable`], which names the package, if it is not installed or its runtime does not start.
pub fn backend(
    package: &str,
    stand_in: Option<StandIn>,
    meter: Meter,
) -> Result<NeuralBackend<OnnxRuntime>, BackendError> {
    let package = package.to_owned();
    let open = move || {
        let installed = Installed::open(&package)?;
        OnnxRuntime::open(RUNTIME, &installed, stand_in.as_ref())
    };
    NeuralBackend::new(WINDOWS_ML, open, meter)
}
