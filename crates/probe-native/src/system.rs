//! The operating system's name and version, a part of the key under which a measurement is stored (`A-080`).

/// The name and the version of the operating system with its build, or `None` if they cannot be read.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[allow(unsafe_code)]
#[must_use]
pub fn operating_system() -> Option<String> {
    let read = |name: &std::ffi::CStr| {
        let mut text = [0u8; 128];
        let mut length = text.len();
        // SAFETY: the buffer has the length that is given, and the call only reads the setting.
        let result = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                text.as_mut_ptr().cast(),
                &raw mut length,
                std::ptr::null_mut(),
                0,
            )
        };
        let text = std::ffi::CStr::from_bytes_until_nul(&text).ok()?;
        (result == 0).then(|| text.to_string_lossy().into_owned())
    };
    let version = read(c"kern.osproductversion")?;
    Some(format!(
        "{} {version} {}",
        std::env::consts::OS,
        read(c"kern.osversion")?
    ))
}

/// The version text of the running kernel, which names its build.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[must_use]
pub fn operating_system() -> Option<String> {
    let version = std::fs::read_to_string("/proc/version").ok()?;
    Some(version.trim().to_owned())
}

/// The version and the build.
#[cfg(windows)]
#[allow(unsafe_code)]
#[must_use]
pub fn operating_system() -> Option<String> {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure states its own size.
    let result = unsafe { RtlGetVersion(&raw mut version) };
    (result == 0).then(|| {
        format!(
            "windows {}.{}.{}",
            version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
        )
    })
}
