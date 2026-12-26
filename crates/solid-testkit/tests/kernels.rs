//! The suite `kernels`: the native kernels and the writers on this host.
//!
//! It runs on a mobile host as well as under Cargo. `PHOTO_TO_SOLID_FILES` names the folder that holds `configs/` and `tests/fixtures/`, by default the workspace, and `PHOTO_TO_SOLID_HOST` a mobile host in each line. An argument runs only the tests whose name contains it, or with `--exact` the one that has it as its name.

#![cfg(not(target_family = "wasm"))]

use std::path::PathBuf;
use std::process::ExitCode;

use clipper_adapter::Clipper;
use manifold_adapter::Manifold;
use serde::de::DeserializeOwned;
use solid_testkit::checks::{Digests, serialise};
use solid_testkit::kernels::{Results, booleans, offsets, port_statement};
use solid_testkit::{Checked, ensure, limits};

fn text(path: &str) -> Checked<String> {
    let workspace = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let folder = std::env::var_os("PHOTO_TO_SOLID_FILES").unwrap_or_else(|| workspace.into());
    let path = PathBuf::from(folder).join(path);
    std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
}

fn stored<T: DeserializeOwned>(path: &str) -> Checked<T> {
    serde_json::from_str(&text(path)?).map_err(|error| format!("{path}: {error}"))
}

fn booleans_pass() -> Checked {
    let version = Manifold.version();
    ensure(version == "4.0.0", || {
        format!("release {version} is linked")
    })?;
    let tolerances: serde_json::Value = stored("configs/parity_tolerances.json")?;
    let tolerance =
        &tolerances["fields_and_meshes"]["values"]["surface_deviation_p95_max"]["value"];
    let tolerance = tolerance
        .as_f64()
        .ok_or("no tolerance for meshes is stored")?;
    let known: Results = stored("tests/fixtures/solid/booleans.json")?;
    let limits = limits(&text("configs/limits.json")?)?;
    booleans(
        &limits,
        tolerance,
        Some(&known),
        |operation, left, right| Manifold.combine(operation, left, right),
    )
    .map(drop)
}

fn offsets_pass() -> Checked {
    let version = Clipper.version();
    ensure(version == "2.0.1", || {
        format!("release {version} is linked")
    })?;
    offsets(&Clipper)?;
    let statement = port_statement();
    println!(
        "report: {statement}, on {}",
        std::env::consts::ARCH.to_owned() + "-" + std::env::consts::OS
    );
    ensure(statement.passes == statement.reason.is_none(), || {
        "the statement contradicts itself".to_owned()
    })?;
    ensure(
        statement.to_string().starts_with("clipper2-rust 2.0.4 "),
        || "the statement names no package".to_owned(),
    )
}

fn serialise_identical() -> Checked {
    let known: Digests = stored("tests/fixtures/solid/serialised.json")?;
    let found = serialise()?;
    ensure(found == known, || {
        format!("{found:?} where {known:?} is stored")
    })
}

/// A test by its name.
type Test = (&'static str, fn() -> Checked);

fn main() -> ExitCode {
    let tests: [Test; 3] = [
        ("kernels::booleans", booleans_pass),
        ("kernels::offsets", offsets_pass),
        ("kernels::serialise_identical", serialise_identical),
    ];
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
    let mut failed = 0;
    for (name, run) in tests.into_iter().filter(|(name, _)| chosen(name)) {
        let ended =
            std::panic::catch_unwind(run).unwrap_or_else(|_| Err("the test panicked".to_owned()));
        println!(
            "test {name}{place} ... {}",
            if ended.is_ok() { "ok" } else { "FAILED" }
        );
        if let Err(error) = ended {
            println!("{error}");
            failed += 1;
        }
    }
    println!(
        "\ntest result: {}. {failed} failed",
        if failed == 0 { "ok" } else { "FAILED" }
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
