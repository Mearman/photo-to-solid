//! The claims of the solid engine.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use solid_engine::settings::SolidLimits;
use solid_testkit::{checks, exact, limits};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap()
}

fn settings() -> SolidLimits {
    limits(&text("configs/limits.json")).unwrap()
}

#[test]
fn exact_predicates() {
    exact::exact_predicates().unwrap();
}

#[test]
fn gate_predicates() {
    println!("{:#?}", checks::gate_predicates(&settings()).unwrap());
}

#[test]
fn self_intersection_exhaustive() {
    println!("{}", checks::self_intersection(&settings()).unwrap());
}

#[test]
fn wall_sampling() {
    checks::wall_sampling(&settings()).unwrap();
}

#[test]
fn repair_methods() {
    checks::repair_methods(&settings(), 0.002, None).unwrap();
}

#[test]
fn serialise() {
    println!("{:?}", checks::serialise().unwrap());
}
