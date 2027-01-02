//! The kernels of matching and of depth estimation against stored references, on one backend.

use compute_backend::workload::{Case, Workload};
use core_contracts::component::ComputeBackend;
use orchestrator::stereo::{NEAREST, PLANE_COST};

use crate::{Checked, ensure};

/// The comparison inputs of both kernels, from the text of the named workload.
///
/// # Errors
/// Names a kernel without a case.
pub fn workload(text: &str) -> Checked<Workload> {
    let mut workload: Workload = serde_json::from_str(text).map_err(|error| error.to_string())?;
    workload.networks.clear();
    for cases in [&mut workload.cases, &mut workload.timing] {
        cases.retain(|case| [NEAREST, PLANE_COST].contains(&case.kernel.as_str()));
        ensure(cases.len() == 2, || {
            "a kernel has no comparison input".to_owned()
        })?;
    }
    Ok(workload)
}

/// The tolerance of both kernels, from the text of `configs/parity_tolerances.json`.
///
/// # Errors
/// Returns that the manifest has none.
pub fn tolerance(text: &str) -> Checked<f64> {
    let all: serde_json::Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let value = &all["tensor_outputs"]["values"]["FP32"]["value"];
    value
        .as_f64()
        .ok_or_else(|| "the manifest has no tolerance for FP32".to_owned())
}

/// The output of a backend for one case.
///
/// # Errors
/// Returns why the dispatch failed.
pub async fn output(backend: &dyn ComputeBackend, case: &Case) -> Checked<Vec<u8>> {
    let layer = case.layer()?;
    let (activations, weights) = (case.activations(), case.weights()?);
    case.dispatch(backend, &layer, &activations, &weights).await
}

/// Compares the outputs of a backend for both kernels with the references that `reference` gives by the kernel's name.
///
/// # Errors
/// Names the kernel that is beyond the tolerance.
pub async fn compare(
    backend: &dyn ComputeBackend,
    workload: &Workload,
    tolerance: f64,
    reference: &dyn Fn(&str) -> Checked<Vec<u8>>,
) -> Checked {
    for case in &workload.cases {
        let output = output(backend, case).await?;
        let far = case.deviation(&output, &reference(&case.kernel)?);
        println!("{} {}: {far:.2e}", backend.info().id, case.kernel);
        ensure(far <= tolerance, || {
            format!("{} is {far} off on {}", case.kernel, backend.info().id)
        })?;
    }
    Ok(())
}

/// A case like the given one, but of `rows` rows and for nearest neighbours with few candidates, so that a tile of many bytes takes little work.
#[must_use]
pub fn wide(case: &Case, rows: u32) -> Case {
    let few = case.kernel == NEAREST;
    Case {
        rows,
        positions: if few { 64 } else { case.positions },
        ..case.clone()
    }
}
