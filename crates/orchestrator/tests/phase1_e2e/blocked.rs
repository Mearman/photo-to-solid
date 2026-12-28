//! Tests of the plan that cannot run yet. Each fails with what it lacks, so that none counts as passed.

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
