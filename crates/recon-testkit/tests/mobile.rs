//! The suite `mobile`: the checks of measured reconstruction that a mobile host runs.
//!
//! `PHOTO_TO_SOLID_FILES` names the folder that holds `configs/` and `tests/fixtures/`, by default the workspace, and `PHOTO_TO_SOLID_HOST` a mobile host in each line. An argument runs only the tests whose name contains it, or with `--exact` the one that has it as its name.

#![cfg(not(target_family = "wasm"))]

use std::process::ExitCode;

use recon_testkit::Checked;
use recon_testkit::native::{self, Repository};

/// A test by its name.
type Test = (&'static str, fn(&Repository) -> Checked);

const TESTS: [Test; 2] = [
    ("mobile::matching_on_native", native::matching_on_native),
    ("mobile::small_scene", |repository| {
        native::small_scene(repository).map(drop)
    }),
];

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let exact = arguments.iter().any(|argument| argument == "--exact");
    let filters: Vec<&String> = arguments
        .iter()
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let chosen = |name: &str| {
        let matches = |filter: &&String| {
            if exact {
                name == filter.as_str()
            } else {
                name.contains(filter.as_str())
            }
        };
        filters.is_empty() || filters.iter().any(matches)
    };
    let place = std::env::var("PHOTO_TO_SOLID_HOST");
    let place = place.map_or_else(|_| String::new(), |host| format!(" [{host}]"));
    let repository = Repository::found();
    let mut failed = 0;
    for (name, run) in TESTS.into_iter().filter(|(name, _)| chosen(name)) {
        let ended = std::panic::catch_unwind(|| run(&repository))
            .unwrap_or_else(|_| Err("the test panicked".to_owned()));
        let outcome = if ended.is_ok() { "ok" } else { "FAILED" };
        println!("test {name}{place} ... {outcome}");
        if let Err(error) = ended {
            println!("{error}");
            failed += 1;
        }
    }
    let outcome = if failed == 0 { "ok" } else { "FAILED" };
    println!("\ntest result: {outcome}. {failed} failed");
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
