//! The suite `runtime`: the `host::` tests on this native host, and the `runtime::` tests.
//!
//! The program is its own application, helper process, and measuring process, so it runs on a mobile host as well as under Cargo. It prints a line for each test in the form of `cargo test`. An argument runs only the tests whose name contains it, or with `--exact` the one that has it as its name. `PHOTO_TO_SOLID_HOST` names a mobile host in each line.

#![cfg(not(target_family = "wasm"))]
// The allocator that measures peaks and the debugger calls that freeze a Windows process are unsafe interfaces.
#![deny(unsafe_code)]

#[path = "runtime/app.rs"]
mod app;
#[path = "runtime/cases.rs"]
mod cases;
#[path = "runtime/harness.rs"]
mod harness;
#[path = "runtime/rig.rs"]
mod rig;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use runtime_testkit::host_cases;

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
        [app::MEASURE, folder, how] => cases::measure_main(Path::new(folder), how),
        arguments => {
            let host = host_cases::NAMES.iter().map(|name| format!("host::{name}"));
            let own = cases::NAMES.iter().map(|name| format!("runtime::{name}"));
            let names = host.chain(own).filter(|name| runs_here(name));
            return harness::harness(arguments, names, run);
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
    pollster::block_on(async {
        match name.split_once("::") {
            Some(("host", case)) => host_cases::run(case, &rig).await,
            Some((_, case)) => cases::run(case, &rig).await,
            None => Err("a test has a prefix".to_owned()),
        }
    })
}

/// Whether this process can run a test. On a mobile host `host::suspended_time` needs an application, which runs nothing else.
fn runs_here(name: &str) -> bool {
    let mobile = cfg!(any(target_os = "ios", target_os = "android"));
    !mobile || (name == "host::suspended_time") == app::notices().is_some()
}
