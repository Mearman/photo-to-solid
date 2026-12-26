//! The memory that the operating system reports as available.

/// The memory in bytes that this process may still take before the system ends it. The system gives 0 where it has no figure.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
#[must_use]
pub fn free_memory() -> Option<u64> {
    unsafe extern "C" {
        fn os_proc_available_memory() -> usize;
    }
    // SAFETY: the call takes nothing and returns a number. It exists from iOS 13 on, before any version that this project supports.
    Some(unsafe { os_proc_available_memory() } as u64)
}

/// The memory in bytes that is free or can be had back at once: pages without content, unused ones, and those that a program lets the system discard.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, deprecated)]
#[must_use]
pub fn free_memory() -> Option<u64> {
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: the structure holds only numbers, for which 0 is a value.
    let mut pages: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    // SAFETY: the structure has the size that the count gives, and the port of the host always exists.
    let (result, size) = unsafe {
        let result = libc::host_statistics64(
            libc::mach_host_self(),
            libc::HOST_VM_INFO64,
            (&raw mut pages).cast(),
            &raw mut count,
        );
        (result, libc::sysconf(libc::_SC_PAGESIZE))
    };
    let free = u64::from(pages.free_count)
        + u64::from(pages.inactive_count)
        + u64::from(pages.purgeable_count);
    (result == libc::KERN_SUCCESS && size > 0).then(|| free * size as u64)
}

/// The memory in bytes that the kernel estimates a new program could take without swapping.
#[cfg(target_os = "linux")]
#[must_use]
pub fn free_memory() -> Option<u64> {
    let figures = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut lines = figures.lines();
    let kibibytes = lines.find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kibibytes: u64 = kibibytes.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kibibytes.checked_mul(1024)
}

/// The physical memory in bytes that is available.
#[cfg(windows)]
#[allow(unsafe_code)]
#[must_use]
pub fn free_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure states its own size.
    let read = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    (read != 0).then_some(status.ullAvailPhys)
}

/// The figure that Android gives only through the application's `ActivityManager`, so a program without one has no telemetry.
#[cfg(target_os = "android")]
#[must_use]
pub const fn free_memory() -> Option<u64> {
    None
}

/// The application's `ActivityManager`, which the shell hands over when it starts.
#[cfg(target_os = "android")]
pub struct ActivityManager {
    machine: jni::JavaVM,
    manager: jni::objects::GlobalRef,
}

#[cfg(target_os = "android")]
impl ActivityManager {
    /// Keeps the Java object `manager` of the virtual machine `machine`.
    #[must_use]
    pub const fn new(machine: jni::JavaVM, manager: jni::objects::GlobalRef) -> Self {
        Self { machine, manager }
    }

    /// The field `availMem` that `ActivityManager.getMemoryInfo` fills, or `None` if the call fails.
    #[must_use]
    pub fn free_memory(&self) -> Option<u64> {
        let mut java = self.machine.attach_current_thread().ok()?;
        let read = |java: &mut jni::JNIEnv<'_>| {
            let class = "android/app/ActivityManager$MemoryInfo";
            let information = java.new_object(class, "()V", &[])?;
            let signature = "(Landroid/app/ActivityManager$MemoryInfo;)V";
            let argument = [(&information).into()];
            java.call_method(&self.manager, "getMemoryInfo", signature, &argument)?;
            java.get_field(&information, "availMem", "J")?.j()
        };
        match read(&mut java) {
            Ok(bytes) => u64::try_from(bytes).ok(),
            Err(_) => {
                // A Java exception that stays pending would end the next call.
                drop(java.exception_clear());
                None
            }
        }
    }
}
