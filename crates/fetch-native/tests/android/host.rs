//! The application that Android starts for the suite `fetch`, whose client needs a Java machine. The system loads this library as a native activity, so the application holds no Java code.
//!
//! It reads the variables of its environment from `application.env` in the folder of the suite's files, runs the tests, and leaves what they print in `application.out` of its own folder. The file `application.done` follows once they have ended.

#![cfg(target_os = "android")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "../fetch.rs"]
mod fetch;

use std::ffi::{CStr, c_char, c_void};
use std::fs::File;
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};

/// Where the suite's script puts the environment.
const ENVIRONMENT: &str = "/data/local/tmp/photo-to-solid-fetch/application.env";

unsafe extern "C" {
    fn dup2(old: i32, new: i32) -> i32;
}

/// The beginning of `ANativeActivity`.
#[repr(C)]
pub struct Activity {
    callbacks: *mut c_void,
    machine: *mut c_void,
    environment: *mut c_void,
    object: *mut c_void,
    folder: *const c_char,
}

fn tests(folder: &Path) {
    let output = File::create(folder.join("application.out")).unwrap();
    for stream in [1, 2] {
        // SAFETY: both numbers are open files, and the copy stays open after the file is closed.
        assert!(unsafe { dup2(output.as_raw_fd(), stream) } >= 0);
    }
    let only = std::env::var("PHOTO_TO_SOLID_ONLY").ok();
    let exact = only.map(|name| ["--exact".to_owned(), name]);
    fetch::passes(exact.as_ref().map_or(&[], |arguments| &arguments[..]));
    File::create(folder.join("application.done")).unwrap();
}

/// What the system calls when it has started the application.
///
/// # Safety
/// The system gives a pointer to the activity, whose texts live as long as it does.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ANativeActivity_onCreate(
    activity: *mut Activity,
    _state: *mut c_void,
    _size: usize,
) {
    // SAFETY: as the system promises.
    let folder = unsafe { PathBuf::from(CStr::from_ptr((*activity).folder).to_str().unwrap()) };
    let variables = std::fs::read_to_string(ENVIRONMENT).unwrap();
    // SAFETY: no other thread of the application has started, and the system's own threads read no variable.
    unsafe {
        for (name, value) in variables.lines().filter_map(|line| line.split_once('=')) {
            std::env::set_var(name, value);
        }
    }
    // The system ends an application whose first thread does not return to it.
    std::thread::spawn(move || tests(&folder));
}
