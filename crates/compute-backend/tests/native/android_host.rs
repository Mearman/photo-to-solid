//! The application that Android starts for the tests which need one. The system loads this library as a native activity, so the application holds no Java code.
//!
//! It reads the variables of its environment from `application.env` in the folder of the suite's files, runs the tests that belong to it, and leaves what they print in `application.out` of its own folder. The file `application.done` follows once they have ended.

#![cfg(target_os = "android")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "../../../stage-runtime/tests/runtime/app.rs"]
mod app;
#[allow(dead_code)]
#[path = "cases.rs"]
mod cases;
#[allow(dead_code)]
#[path = "../common/mod.rs"]
mod common;
#[allow(dead_code)]
#[path = "devices.rs"]
mod devices;
#[path = "harness.rs"]
mod harness;
#[allow(dead_code)]
#[path = "../../../stage-runtime/tests/runtime/rig.rs"]
mod rig;

use std::ffi::{CStr, c_char, c_void};
use std::fs::File;
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};

use jni::JavaVM;
use jni::objects::JObject;

#[global_allocator]
static ALLOCATOR: app::Counted = app::Counted;

/// Where the suite's script puts the files of the repository.
const FILES: &str = "/data/local/tmp/photo-to-solid";

/// The beginning of `ANativeActivity`.
#[repr(C)]
pub struct Activity {
    callbacks: *mut c_void,
    machine: *mut jni::sys::JavaVM,
    environment: *mut jni::sys::JNIEnv,
    object: jni::sys::jobject,
    folder: *const c_char,
}

/// Keeps the application's `ActivityManager` for the tests.
fn keep_manager(machine: JavaVM, activity: jni::sys::jobject) {
    let manager = {
        let mut java = machine.attach_current_thread_permanently().unwrap();
        // SAFETY: the system gives the activity as a reference that lives as long as the activity does.
        let activity = unsafe { JObject::from_raw(activity) };
        let name = java.new_string("activity").unwrap();
        let signature = "(Ljava/lang/String;)Ljava/lang/Object;";
        let found = java.call_method(&activity, "getSystemService", signature, &[(&name).into()]);
        let found = found.unwrap().l().unwrap();
        java.new_global_ref(found).unwrap()
    };
    assert!(devices::application::GIVEN.set((machine, manager)).is_ok());
}

fn tests(folder: &Path) {
    let output = File::create(folder.join("application.out")).unwrap();
    for stream in [1, 2] {
        // SAFETY: both numbers are open files, and the copy stays open after the file is closed.
        assert!(unsafe { libc::dup2(output.as_raw_fd(), stream) } >= 0);
    }
    app::COMPUTE.get_or_init(|| devices::scripted);
    let only = std::env::var("PHOTO_TO_SOLID_ONLY");
    let arguments: Vec<&str> = match &only {
        Ok(name) => vec!["--exact", name],
        Err(_) => Vec::new(),
    };
    harness::run(&arguments, true);
    File::create(folder.join("application.done")).unwrap();
}

/// What the system calls when it has started the application.
///
/// # Safety
/// The system gives a pointer to the activity, whose texts and references live as long as it does.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ANativeActivity_onCreate(
    activity: *mut Activity,
    _state: *mut c_void,
    _size: usize,
) {
    // SAFETY: as the system promises.
    let (folder, machine, object) = unsafe {
        let activity = &*activity;
        let folder = CStr::from_ptr(activity.folder).to_str().unwrap();
        let machine = JavaVM::from_raw(activity.machine).unwrap();
        (PathBuf::from(folder), machine, activity.object)
    };
    let variables = std::fs::read_to_string(format!("{FILES}/application.env")).unwrap();
    // SAFETY: no other thread of the application has started, and the system's own threads read no variable.
    unsafe {
        std::env::set_var("PHOTO_TO_SOLID_FILES", FILES);
        std::env::set_var("TMPDIR", &folder);
        for (name, value) in variables.lines().filter_map(|line| line.split_once('=')) {
            std::env::set_var(name, value);
        }
    }
    keep_manager(machine, object);
    // The system ends an application whose first thread does not return to it.
    std::thread::spawn(move || tests(&folder));
}
