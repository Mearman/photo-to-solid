//! The suite `occt` of T-007: OCCT through the shared trait on this native host, in the test application of the stage runtime.
//!
//! `scripts/native_occt.sh` builds the library and names its folder in `PHOTO_TO_SOLID_OCCT`, that of a build with a marker in `PHOTO_TO_SOLID_OCCT_MARKED`, and the list of every file that the compiler opened in `PHOTO_TO_SOLID_OCCT_OPENED`. The program is its own application and helper process, as in the suite of the stage runtime, so it runs on a mobile host as well as under Cargo.

#![cfg(not(target_family = "wasm"))]
#![deny(unsafe_code)]
// The application and its rig serve other suites too, which use more of them.
#![allow(dead_code)]

#[path = "../../stage-runtime/tests/runtime/app.rs"]
mod app;
#[path = "occt/direct.rs"]
mod direct;
#[path = "../../stage-runtime/tests/runtime/harness.rs"]
mod harness;
#[path = "occt/host.rs"]
mod host;
#[path = "occt/hosted.rs"]
mod hosted;
#[path = "../../stage-runtime/tests/runtime/rig.rs"]
mod rig;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use cad_testkit::struck::{MEANS, workshop};
use runtime_testkit::scenario::OWN;

#[global_allocator]
static ALLOCATOR: app::Counted = app::Counted;

/// The argument that makes this program run one test in its own process.
const DIRECT: &str = "--direct";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    // Every process of a test needs both. Nothing has set them before.
    let set = MEANS.set(host::MEANS).is_ok() && OWN.set(workshop).is_ok();
    assert!(set, "the program sets its means once");
    let ended = match arguments.as_slice() {
        [app::APP, root, scenario, number] => {
            app::app_main(app::Root(PathBuf::from(root)), Path::new(scenario), number)
        }
        [app::HELPER, root, scenario, lock] => {
            app::helper_main(app::Root(PathBuf::from(root)), Path::new(scenario), lock)
        }
        [DIRECT, name] => direct::run(name),
        arguments => {
            let relinked = arguments.contains(&"occt::relink_kit");
            let relinked = relinked.then_some(&hosted::RELINKED);
            let names = direct::NAMES.iter().chain(hosted::NAMES).chain(relinked);
            return harness::harness(arguments, names.map(|name| format!("occt::{name}")), run);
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

/// Runs a test in the application where it needs one, and in a process of its own where it only calls the kernel, since OCCT keeps state for its whole process.
fn run(name: &str, folder: PathBuf) -> Result<(), String> {
    let name = name.trim_start_matches("occt::");
    if direct::NAMES.contains(&name) || direct::SHARED.contains(&name) {
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        let ended = Command::new(program).args([DIRECT, name]).output();
        let ended = ended.map_err(|error| error.to_string())?;
        if !ended.status.success() {
            let told = String::from_utf8_lossy(&ended.stderr);
            return Err(format!("{}: {told}", ended.status));
        }
    }
    if hosted::NAMES.contains(&name) || name == hosted::RELINKED {
        let rig = rig::NativeRig::new(folder)?;
        return pollster::block_on(hosted::run(name, &rig));
    }
    Ok(())
}
