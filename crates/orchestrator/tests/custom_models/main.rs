//! The suite `runtime` of T-009 on native hosts, whose cases browsers share.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

// The Phase 1 suite shares its bench, of which this one uses parts.
#[allow(dead_code)]
#[path = "../phase1_e2e/bench.rs"]
mod bench;
mod cases;

use std::sync::MutexGuard;

use cases::Place;
use orchestrator::slots::Tier;
use pollster::block_on;
use recon_testkit::native::{self, Devices, Repository};
use solid_testkit::counting::Allocator;

#[global_allocator]
static COUNTED: Allocator = Allocator;

/// Takes a line of the report.
fn report(line: &str) {
    println!("report: {line}");
}

/// The devices of this host, which one test at a time uses.
fn place() -> (MutexGuard<'static, ()>, Place) {
    let alone = native::gpu();
    let Devices { natives, portable } = native::devices(&Repository::found()).unwrap();
    let mut devices = natives;
    devices.extend(portable.clone().map(|own| own as _));
    let place = Place {
        devices,
        portable,
        tier: Tier::Larger,
    };
    (alone, place)
}

#[test]
fn slot_swap() {
    cases::slot_swap();
}

#[test]
fn sparse_dispatch() {
    cases::sparse_dispatch();
}

#[test]
fn parametric_dispatch() {
    cases::parametric_dispatch();
}

#[test]
fn kernels_on_gpu() {
    let (_alone, place) = place();
    block_on(cases::kernels_on_gpu(&place));
}

#[test]
fn generated_is_inferred() {
    cases::generated_is_inferred();
}

#[test]
fn tier_selection() {
    let place = Place {
        devices: Vec::new(),
        portable: None,
        tier: Tier::Larger,
    };
    cases::tier_selection(&place);
}

#[test]
fn grammar_masking() {
    let (_alone, place) = place();
    block_on(cases::grammar_masking(&place));
}

#[test]
fn decoder_depth() {
    cases::decoder_depth();
}

#[test]
fn mobile_peak() {
    cases::mobile_peak();
}
