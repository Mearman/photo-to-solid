//! The suite `native` of `T-003`, which `scripts/native_dispatch.sh` runs on every host.
//!
//! The program is its own application, helper process, and measuring process, as that of the suite `runtime` is, whose application it shares. It prints a line for each test in the form of `cargo test`. `PHOTO_TO_SOLID_HOST` names a mobile host in each line.

#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![deny(unsafe_code)]

#[allow(dead_code)]
#[path = "../../stage-runtime/tests/runtime/app.rs"]
mod app;
#[path = "native/cases.rs"]
mod cases;
mod common;
#[path = "native/devices.rs"]
mod devices;
#[path = "native/harness.rs"]
mod harness;
#[allow(dead_code)]
#[path = "../../stage-runtime/tests/runtime/rig.rs"]
mod rig;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[global_allocator]
static ALLOCATOR: app::Counted = app::Counted;

fn main() -> ExitCode {
    app::COMPUTE.get_or_init(|| devices::scripted);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let ended = match arguments.as_slice() {
        [app::APP, root, scenario, number] => {
            app::app_main(app::Root(PathBuf::from(root)), Path::new(scenario), number)
        }
        [app::HELPER, root, scenario, lock] => {
            app::helper_main(app::Root(PathBuf::from(root)), Path::new(scenario), lock)
        }
        [app::MEASURE, subject, how] => cases::measure_main(subject, how),
        arguments if harness::run(arguments, false) => return ExitCode::SUCCESS,
        _ => return ExitCode::FAILURE,
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
