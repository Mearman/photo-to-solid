//! The checks of `cad-testkit` as functions for JavaScript. Each takes the texts of the files that it needs, and throws the reason if it fails.

#![cfg(target_family = "wasm")]

use std::rc::Rc;

use brep_web::Bridge;
use cad_ir::exact::ExactKernel;
use cad_testkit::checks::{self, Outcomes, compile_all, compiler, limits, memory, same_outcomes};
use cad_testkit::exact::{self, Observed, Order};
use cad_testkit::parts::known;
use cad_testkit::{Checked, ensure};
use clipper_adapter::Clipper;
use core_contracts::stage::StageError;
use js_sys::Function;
use manifold_adapter::Manifold;
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

type Outcome<T = ()> = Result<T, JsValue>;

fn thrown<T>(result: Checked<T>) -> Outcome<T> {
    result.map_err(|reason| wasm_bindgen::JsError::new(&reason).into())
}

/// The addresses of the canonical forms of a list of stored parts.
#[wasm_bindgen]
pub fn canonical(parts: &str) -> Outcome<Vec<String>> {
    let run = || {
        let parts: Vec<serde_json::Value> =
            serde_json::from_str(parts).map_err(|error| error.to_string())?;
        let parts: Vec<_> = parts.iter().map(ToString::to_string).collect();
        checks::canonical(&parts)
    };
    thrown(run())
}

/// The digest of the known raster's contours.
#[wasm_bindgen]
pub fn contour_digest() -> Outcome<String> {
    thrown(checks::contour_digest())
}

/// The areas of the offset contours, through the instantiated module of `clipper2-wasm`.
#[wasm_bindgen]
pub fn contour_offset(module: JsValue) -> Outcome {
    thrown(checks::contour_offset(&Clipper::new(module)))
}

/// Every known part through the instantiated module of `manifold-3d`, against the native results.
#[wasm_bindgen]
pub fn cross_target(module: JsValue, limits_text: &str, tolerance: f64, native: &str) -> Outcome {
    let run = || {
        let native: Outcomes = serde_json::from_str(native).map_err(|error| error.to_string())?;
        let compiler = compiler(limits(limits_text)?, Rc::new(Manifold::new(module)));
        same_outcomes(&compile_all(&compiler)?, &native, tolerance)
    };
    thrown(run())
}

fn bridge(load: Function) -> Rc<dyn ExactKernel> {
    Rc::new(Bridge::new(load))
}

/// The one conformance fixture through the browser's kernel.
///
/// # Errors
/// Throws the first case that fails.
#[wasm_bindgen]
pub async fn conformance(load: Function, limits_text: String, fixture: String) -> Outcome {
    let run = async { exact::conformance(bridge(load), limits(&limits_text)?, &fixture).await };
    thrown(run.await)
}

/// Exports the filleted block, checks the tag of each face of its file, and gives what the export records of its kernel.
///
/// # Errors
/// Throws the first face with a wrong tag.
#[wasm_bindgen]
pub async fn step_sidecar(load: Function, limits_text: String) -> Outcome<String> {
    let run = async {
        let made = exact::step_sidecar(bridge(load), limits(&limits_text)?).await?;
        serde_json::to_string(&made.kernel).map_err(|error| error.to_string())
    };
    thrown(run.await)
}

/// Holds the report of an exact export against known answers, as given and turned.
///
/// # Errors
/// Throws the first difference.
#[wasm_bindgen]
pub async fn exact_report(load: Function, limits_text: String) -> Outcome {
    let run = async { exact::exact_report(bridge(load), limits(&limits_text)?).await };
    thrown(run.await)
}

/// Lets the kernel fail each test of the gate in turn, which has to block the file.
///
/// # Errors
/// Throws the first difference.
#[wasm_bindgen]
pub async fn exact_gate(load: Function, limits_text: String) -> Outcome {
    let run = async { exact::exact_gate(bridge(load), limits(&limits_text)?).await };
    thrown(run.await)
}

/// Holds back the write that names a feature, before which the kernel may not hear of it.
///
/// # Errors
/// Throws the first difference.
#[wasm_bindgen]
pub async fn marker_before_feature(load: Function, limits_text: String) -> Outcome {
    let run = async { exact::marker_before_feature(bridge(load), limits(&limits_text)?).await };
    thrown(run.await)
}

/// Cancels an export between two features, after which the kernel may hear of no third.
///
/// # Errors
/// Throws what it heard.
#[wasm_bindgen]
pub async fn cancelled_between_features(load: Function, limits_text: String) -> Outcome {
    let run =
        async { exact::cancelled_between_features(bridge(load), limits(&limits_text)?).await };
    thrown(run.await)
}

/// Compiles every known part twice and compares the solids and their tessellations bit for bit.
///
/// # Errors
/// Throws the first part that differs.
#[wasm_bindgen]
pub async fn repeat_compile(load: Function, limits_text: String) -> Outcome {
    let run = async {
        let limits = limits(&limits_text)?;
        for known in known() {
            let mut first = None;
            for _ in 0..2 {
                let observed = Observed::new(bridge(load.clone()));
                let kernel = Rc::clone(&observed) as _;
                let (memory, order) = (memory(), Order::default());
                let made = exact::export(kernel, limits, &memory, &known.part, &order);
                let made = made.await?.map_err(|error| error.to_string())?;
                let now = (observed.last.borrow().clone(), made.verdict.solid);
                match &first {
                    None => first = Some(now),
                    Some(first) => ensure(*first == now, || {
                        format!("{} compiles differently a second time", known.name)
                    })?,
                }
            }
        }
        Ok(())
    };
    thrown(run.await)
}

/// Exports the filleted block and gives the reason why there is no exact file, or nothing if there is one.
///
/// # Errors
/// Throws any other failure.
#[wasm_bindgen]
pub async fn omitted(load: Function, limits_text: String) -> Outcome<Option<String>> {
    let run = async {
        let limits = limits(&limits_text)?;
        let part = exact::filleted();
        let (memory, order) = (memory(), Order::default());
        let made = exact::export(bridge(load), limits, &memory, &part, &order);
        match made.await? {
            Ok(_) => Ok(None),
            Err(StageError::NoExactFile(reason)) => Ok(Some(reason)),
            Err(error) => Err(error.to_string()),
        }
    };
    thrown(run.await)
}
