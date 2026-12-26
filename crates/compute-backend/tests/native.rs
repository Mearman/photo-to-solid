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
        arguments => return harness(arguments),
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the tests one after another, since most of them use the one GPU and some measure its speed.
fn harness(arguments: &[&str]) -> ExitCode {
    let exact = arguments.contains(&"--exact");
    let filters: Vec<_> = arguments
        .iter()
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let chosen = |name: &str| {
        let matches = |filter: &&&str| {
            if exact {
                name == **filter
            } else {
                name.contains(**filter)
            }
        };
        filters.is_empty() || filters.iter().any(&matches)
    };
    let tests: Vec<_> = cases::TESTS
        .iter()
        .map(|(name, test)| (format!("native::{name}"), test))
        .filter(|(name, _)| chosen(name))
        .collect();
    println!("\nrunning {} tests", tests.len());
    let place = std::env::var("PHOTO_TO_SOLID_HOST");
    let place = place.map_or_else(|_| String::new(), |host| format!(" [{host}]"));
    let mut failed = 0;
    for (name, test) in &tests {
        // The panic hook prints the reason.
        let ended = std::panic::catch_unwind(test);
        failed += u32::from(ended.is_err());
        let outcome = if ended.is_ok() { "ok" } else { "FAILED" };
        println!("test {name}{place} ... {outcome}");
    }
    println!(
        "\ntest result: {}. {} passed; {failed} failed",
        if failed == 0 { "ok" } else { "FAILED" },
        tests.len() as u32 - failed
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
