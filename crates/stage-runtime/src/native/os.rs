//! The one operating-system call that the standard library does not offer: ending a process that is not a child.

/// Ends the process with this identifier at once. A process that is gone already is no error.
#[cfg(unix)]
#[allow(unsafe_code)]
pub(crate) fn kill(process: u32) {
    if let Ok(process) = libc::pid_t::try_from(process) {
        // SAFETY: the call takes plain numbers. The caller has seen the process hold a lock that only a live process holds.
        unsafe { libc::kill(process, libc::SIGKILL) };
    }
}

/// Ends the process with this identifier at once. A process that is gone already is no error.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn kill(process: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: the call takes plain numbers and returns a handle that belongs to this function, or null.
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, process) };
    if !handle.is_null() {
        // SAFETY: the handle is open, has the right to terminate, and is closed once.
        unsafe {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
}
