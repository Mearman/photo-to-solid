//! Tests of the plan that cannot run yet. Each fails with what it lacks, so that none counts as passed.

/// `A-030`.
pub fn role_selection() {
    panic!(
        "it needs the synthetic weights of tests/fixtures/weights/signatures, which are not there"
    );
}

/// `A-030`.
pub fn adapter_graphs() {
    panic!(
        "it needs the synthetic weights of tests/fixtures/weights/signatures, which are not there, and TRELLIS v1, MDT-dist, and LINO-UniPS are published without an operator graph"
    );
}

/// `A-057`.
pub fn tiled_operators() {
    panic!(
        "it needs the synthetic weights of tests/fixtures/weights/signatures, which are not there; no GPU backend computes the added kernels either"
    );
}

/// `A-173`.
pub fn operators_within_limits() {
    panic!(
        "it needs the synthetic weights of tests/fixtures/weights/signatures, which are not there; no GPU backend computes the added kernels either"
    );
}

/// `A-071`.
pub fn cpu_operators_deterministic() {
    panic!(
        "it needs the synthetic weights of tests/fixtures/weights/signatures, which are not there"
    );
}

/// `A-072`.
pub fn cpu_operators_cross_isa() {
    panic!(
        "it needs the synthetic weights of tests/fixtures/weights/signatures, which are not there"
    );
}

/// `A-081`.
pub fn release_between_models() {
    panic!(
        "it needs the synthetic weights of tests/fixtures/weights/signatures, which are not there"
    );
}

/// `A-079`.
pub fn measured_peak() {
    panic!(
        "no build states the peak of the reconstruction stage: `Reconstruction::peak` is filled in by each caller, and this bench gives a constant"
    );
}

/// `A-121`.
pub fn inflight_cap() {
    panic!("no build states the peak of the reconstruction stage, which this test makes too low");
}
