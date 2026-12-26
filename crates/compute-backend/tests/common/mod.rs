//! What the suites share.

use std::path::PathBuf;

use compute_backend::kernel::WeightPrecision;
use compute_backend::workload::{Case, Workload};
use core_contracts::component::ComputeBackend;
use serde_json::Value;

/// The threshold `tile_min`, which `limits_match` compares with the project's list.
pub const TILE_MIN: u64 = 16 << 20;

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn text(path: &str) -> String {
    let path = root().join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

pub fn workload() -> Workload {
    serde_json::from_str(&text("tests/fixtures/compute/dispatch_workload.json")).unwrap()
}

pub fn tolerance(precision: WeightPrecision) -> f64 {
    let all: Value = serde_json::from_str(&text("configs/parity_tolerances.json")).unwrap();
    let key = precision.name().to_uppercase();
    let entry = &all["tensor_outputs"]["values"][key]["value"];
    entry.as_f64().unwrap()
}

pub fn run(backend: &dyn ComputeBackend, case: &Case) -> Vec<u8> {
    let ended = case.with_call(1, |call| pollster::block_on(backend.dispatch(call)));
    let output = ended.unwrap();
    output
        .unwrap_or_else(|error| panic!("{}: {error}", case.kernel))
        .bytes
}

pub fn reference(folder: &str, name: &str) -> Vec<u8> {
    let path = root().join(format!("tests/fixtures/compute/{folder}/{name}.f32"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}
