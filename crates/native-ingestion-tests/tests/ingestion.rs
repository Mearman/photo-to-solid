//! The suite `native` of T-005: the tests of ingestion on this native host, in the test application of the stage runtime.

#![cfg(not(target_family = "wasm"))]
#![deny(unsafe_code)]
// The application and its rig serve another suite too, which uses more of them.
#![allow(dead_code)]

#[path = "../../stage-runtime/tests/runtime/app.rs"]
mod app;
#[path = "../../stage-runtime/tests/runtime/harness.rs"]
mod harness;
#[path = "../../stage-runtime/tests/runtime/rig.rs"]
mod rig;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use runtime_testkit::ingestion_cases;

#[global_allocator]
static ALLOCATOR: app::Counted = app::Counted;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let ended = match arguments.as_slice() {
        [app::APP, root, scenario, number] => {
            app::app_main(app::Root(PathBuf::from(root)), Path::new(scenario), number)
        }
        [app::HELPER, root, scenario, lock] => {
            app::helper_main(app::Root(PathBuf::from(root)), Path::new(scenario), lock)
        }
        arguments => {
            let names = ingestion_cases::NAMES.iter().chain(ingestion_cases::NATIVE);
            return harness::harness(arguments, names.map(|name| format!("native::{name}")), run);
        }
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(name: &str, folder: PathBuf) -> Result<(), String> {
    let rig = rig::NativeRig::new(folder)?;
    let case = name.trim_start_matches("native::");
    pollster::block_on(ingestion_cases::run(case, &rig))
}
