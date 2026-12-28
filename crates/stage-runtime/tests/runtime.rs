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
#[path = "runtime/rig.rs"]
mod rig;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;

use runtime_testkit::host_cases;

#[global_allocator]
static ALLOCATOR: app::Counted = app::Counted;

/// Most tests wait for processes and sleep, so more of them than cores can run at once. A bound keeps a loaded machine from timing them out.
const AT_ONCE: usize = 12;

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

fn harness(arguments: &[&str]) -> ExitCode {
    let host = host_cases::NAMES.iter().map(|name| format!("host::{name}"));
    let own = cases::NAMES.iter().map(|name| format!("runtime::{name}"));
    let exact = arguments.contains(&"--exact");
    let filters: Vec<_> = arguments
        .iter()
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let matches = |name: &String| {
        let mut filters = filters.iter();
        filters.any(|filter| {
            if exact {
                name == **filter
            } else {
                name.contains(**filter)
            }
        })
    };
    let chosen = host
        .chain(own)
        .filter(|name| filters.is_empty() || matches(name))
        .filter(|name| runs_here(name));
    let chosen: VecDeque<_> = chosen.collect();
    let total = chosen.len();
    println!("\nrunning {total} tests");
    let place = std::env::var("PHOTO_TO_SOLID_HOST");
    let place = place.map_or_else(|_| String::new(), |host| format!(" [{host}]"));
    let base = std::env::temp_dir().join(format!("photo-to-solid-runtime-{}", std::process::id()));
    let (waiting, failures) = (Mutex::new(chosen), Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE {
            scope.spawn(|| {
                while let Some(name) = waiting
                    .lock()
                    .ok()
                    .and_then(|mut waiting| waiting.pop_front())
                {
                    let started = std::time::Instant::now();
                    let folder = base.join(name.replace("::", "-"));
                    let ended = std::panic::catch_unwind(|| run(&name, folder));
                    let ended = ended.unwrap_or_else(|_| Err("the test panicked".to_owned()));
                    let outcome = if ended.is_ok() { "ok" } else { "FAILED" };
                    println!("test {name}{place} ... {outcome}");
                    if std::env::var_os("SHOW_TIMES").is_some() {
                        eprintln!("{:6.1} s {name}", started.elapsed().as_secs_f64());
                    }
                    if let (Err(error), Ok(mut failures)) = (ended, failures.lock()) {
                        failures.push(format!("---- {name} ----\n{error}\n"));
                    }
                }
            });
        }
    });
    // Each test has removed its own folder.
    drop(std::fs::remove_dir(&base));
    let failures = failures.into_inner().unwrap_or_default();
    failures.iter().for_each(|failure| println!("\n{failure}"));
    println!(
        "\ntest result: {}. {} passed; {} failed",
        if failures.is_empty() { "ok" } else { "FAILED" },
        total - failures.len(),
        failures.len()
    );
    if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
