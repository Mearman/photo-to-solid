//! Runs the tests and prints their outcomes, in the program and in the application that Android starts.

use crate::cases;
use crate::devices::environment;

/// The tests that need an application of the system, which a bare program on Android is not.
const IN_APPLICATION: &[&str] = &["live_probes"];
/// The test of the graphs for Windows ML, whose runtime only this environment has beside Windows.
const ON_LINUX: &str = "onnx_graphs";

/// Whether a test runs in this process.
fn belongs(name: &str, in_application: bool) -> bool {
    if cfg!(target_os = "android") && IN_APPLICATION.contains(&name) != in_application {
        return false;
    }
    let named = std::env::var("PHOTO_TO_SOLID_WORKLOAD");
    if named.is_ok_and(|path| path.ends_with(cases::ADDED_WORKLOAD)) != (name == cases::ADDED) {
        return false;
    }
    let has_runtime = std::env::var_os("PHOTO_TO_SOLID_ONNXRUNTIME").is_some();
    name != ON_LINUX || (cfg!(target_os = "linux") && (has_runtime || environment("linux-ci")))
}

/// Runs the tests one after another, since most of them use the one GPU and some measure its speed.
pub fn run(arguments: &[&str], in_application: bool) -> bool {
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
        .filter(|(name, _)| belongs(name, in_application))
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
    failed == 0
}
