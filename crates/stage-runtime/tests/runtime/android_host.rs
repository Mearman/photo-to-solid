//! The application in which Android runs the test that needs one. The system loads this library as a native activity, so the application holds no Java code.
//!
//! scripts/native_stage_runtime.sh packs it with the test program, and puts the variables of the program into `application.env`.

#![cfg(target_os = "android")]
#![allow(unsafe_code, clippy::unwrap_used)]

mod hosted;

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};

/// Where the suite's script puts the files of the repository.
const FILES: &str = "/data/local/tmp/photo-to-solid";

/// The beginning of `ANativeActivityCallbacks`.
#[repr(C)]
struct Callbacks {
    start: Option<unsafe extern "C" fn(*mut Activity)>,
    /// `onResume`, `onSaveInstanceState`, and `onPause`.
    others: [*mut c_void; 3],
    stop: Option<unsafe extern "C" fn(*mut Activity)>,
}

/// The beginning of `ANativeActivity`.
#[repr(C)]
pub struct Activity {
    callbacks: *mut Callbacks,
    machine: *mut c_void,
    environment: *mut c_void,
    object: *mut c_void,
    folder: *const c_char,
}

unsafe extern "C" fn shown(_: *mut Activity) {
    hosted::notice(false);
}

unsafe extern "C" fn hidden(_: *mut Activity) {
    hosted::notice(true);
}

/// The test program, which the system has unpacked beside this library. An application may run only what lies there.
fn program() -> Option<PathBuf> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    let line = maps
        .lines()
        .find(|line| line.ends_with("/libruntime_android.so"))?;
    let library = Path::new(&line[line.find('/')?..]);
    Some(library.with_file_name("libruntime.so"))
}

/// What the system calls when it has started the application.
///
/// # Safety
/// The system gives a pointer to the activity, whose callbacks and texts live as long as it does.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ANativeActivity_onCreate(
    activity: *mut Activity,
    _: *mut c_void,
    _: usize,
) {
    // SAFETY: as the system promises, and it calls none of the callbacks before this function returns.
    let folder = unsafe {
        let activity = &*activity;
        (*activity.callbacks).start = Some(shown);
        (*activity.callbacks).stop = Some(hidden);
        PathBuf::from(CStr::from_ptr(activity.folder).to_str().unwrap())
    };
    let variables = std::fs::read_to_string(format!("{FILES}/application.env")).unwrap();
    for (name, value) in variables.lines().filter_map(|line| line.split_once('=')) {
        // SAFETY: no other thread of the application has started, and the system's own threads read no variable.
        unsafe { std::env::set_var(name, value) };
    }
    hosted::run(program().unwrap(), folder);
}
