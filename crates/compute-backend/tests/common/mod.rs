//! What the suites share.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use compute_backend::cpu::steal::{self, StealOrder};
use compute_backend::kernel::WeightPrecision;
use compute_backend::workload::{Case, Workload};
use core_contracts::component::ComputeBackend;
use serde_json::Value;

/// The threshold `tile_min`, which `limits_match` compares with the project's list.
pub const TILE_MIN: u64 = 16 << 20;

/// Lets one test at a time use the GPU. A worker of the application has one device and one thread, and a driver that many threads open devices of can block for good.
#[allow(dead_code)]
pub fn gpu() -> MutexGuard<'static, ()> {
    static GPU: Mutex<()> = Mutex::new(());
    // A test that failed leaves nothing behind that the next one could trip over.
    GPU.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The repository, or on a mobile host the folder that holds the files of it that the suite reads.
pub fn root() -> PathBuf {
    let files = std::env::var_os("PHOTO_TO_SOLID_FILES").map(PathBuf::from);
    files.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

pub fn text(path: &str) -> String {
    let path = root().join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

pub fn workload() -> Workload {
    let named = std::env::var("PHOTO_TO_SOLID_WORKLOAD");
    let path = named
        .as_deref()
        .unwrap_or("tests/fixtures/compute/dispatch_workload.json");
    serde_json::from_str(&text(path)).unwrap()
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

/// Runs tasks of which the first to start ends only after every other one. Its worker is then busy, so the rest of its share is done only by workers that rob it. Returns the number of robberies, or nothing if the others did not finish.
pub fn steals_from_a_busy_worker(workers: u32) -> Option<usize> {
    const PATIENCE: Duration = Duration::from_secs(60);
    let tasks = 8 * workers;
    let begun = AtomicBool::new(false);
    let done = AtomicU32::new(0);
    let finished = AtomicBool::new(false);
    let steals = steal::run(tasks, workers, StealOrder::Even, &|_| {
        if begun.swap(true, Ordering::SeqCst) {
            done.fetch_add(1, Ordering::SeqCst);
            return;
        }
        let started = Instant::now();
        while done.load(Ordering::SeqCst) < tasks - 1 && started.elapsed() < PATIENCE {
            std::thread::yield_now();
        }
        finished.store(done.load(Ordering::SeqCst) == tasks - 1, Ordering::SeqCst);
    });
    finished.into_inner().then_some(steals)
}
