//! The suite `weights` of T-008. Every component whose own weight is not kept runs on a synthetic one, of which none is there yet, and the native GPU backends do not compute the added kernels. Each test therefore fails with what it lacks, so that none counts as passed.

#![allow(clippy::panic)]

/// What every test of this suite lacks.
fn lacks(claim: &str) {
    panic!(
        "{claim}: it needs the synthetic weights of tests/fixtures/weights/signatures, and the added kernels on Metal, CUDA, and Vulkan"
    );
}

#[test]
fn budgets_drive_stages() {
    lacks("A-003");
}

#[test]
fn component_roles() {
    lacks("A-030");
}

#[test]
fn real_inference() {
    lacks("A-030");
}

#[test]
fn native_dispatch() {
    lacks("A-056");
}

#[test]
fn stage_parity() {
    lacks("A-037");
}

#[test]
fn pinned_seed() {
    lacks("A-066");
}

#[test]
fn measured_peak() {
    lacks("A-079");
}

#[test]
fn inflight_cap() {
    lacks("A-121");
}

#[test]
fn release_between_models() {
    lacks("A-081");
}
