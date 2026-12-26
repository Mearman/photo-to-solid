//! The runner of the native test programs, which mobile hosts can run without Cargo.

use std::collections::VecDeque;
use std::panic::RefUnwindSafe;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Mutex;

/// Most tests wait for processes and sleep, so more of them than cores can run at once. A bound keeps a loaded machine from timing them out.
const AT_ONCE: usize = 12;

/// Runs each named test that the arguments choose, and prints a line for each in the form of `cargo test`.
pub fn harness(
    arguments: &[&str],
    names: impl Iterator<Item = String>,
    run: impl Fn(&str, PathBuf) -> Result<(), String> + Sync + RefUnwindSafe,
) -> ExitCode {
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
    let chosen = names.filter(|name| filters.is_empty() || matches(name));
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
