//! The checks of `cad-testkit` as functions for JavaScript. Each takes the texts of the files that it needs, and throws the reason if it fails.

#![cfg(target_family = "wasm")]

use std::rc::Rc;

use brep_web::Bridge;
use cad_ir::exact::ExactKernel;
use cad_testkit::checks::{self, Outcomes, compile_all, compiler, limits, memory, same_outcomes};
use cad_testkit::exact::{self, Observed, Order};
use cad_testkit::kernel::BLOCK;
use cad_testkit::parts::{block, circle, extrusion, feature, known, level, part, rim};
use cad_testkit::{Checked, ensure};
use clipper_adapter::Clipper;
use core_contracts::names::ProvenanceTag;
use core_contracts::schema::{BooleanOperation, FeatureOperation, ParametricRepresentation};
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

/// A block with a bore and a rounded rim, with a text that no source which the loader compiles may hold.
fn filleted() -> ParametricRepresentation {
    let bore = level(-1.0, circle([20.0, 15.0], 6.0), Vec::new());
    let edges = rim(BLOCK);
    part([
        block("base", BLOCK),
        feature("bore", extrusion(bore, 12.0, BooleanOperation::Difference)),
        feature(
            "PLANTED-MARKER",
            FeatureOperation::Fillet { edges, radius: 2.0 },
        ),
    ])
}

/// Exports the filleted block, checks the tag of each face of its file, and gives what the kernel states about itself.
///
/// # Errors
/// Throws the first face with a wrong tag.
#[wasm_bindgen]
pub async fn step_sidecar(load: Function, limits_text: String) -> Outcome<String> {
    let run = async {
        let observed = Observed::new(bridge(load));
        let order = Order {
            measured: vec![1],
            ..Order::default()
        };
        let kernel = Rc::clone(&observed) as _;
        let memory = memory();
        let part = filleted();
        let made = exact::export(kernel, limits(&limits_text)?, &memory, &part, &order).await?;
        let made = made.map_err(|error| error.to_string())?;
        let read = exact::faces(observed.as_ref(), &made.file).await?;
        ensure(made.sidecar.facets == read.len() as u64, || {
            "the sidecar has not one tag for each face".to_owned()
        })?;
        let mut measured = 0;
        for (index, face) in read.iter().enumerate() {
            let front = face.surface.kind() == "plane"
                && face
                    .bounds
                    .iter()
                    .all(|corner| (corner[2] - BLOCK[2]).abs() < 1e-6);
            measured += usize::from(front);
            let mut runs = made.sidecar.regions.iter();
            let own = runs
                .find(|run| (run.first_face..run.first_face + run.faces).contains(&(index as u64)));
            let tagged = own.is_some_and(|run| run.tag == ProvenanceTag::Measured);
            ensure(tagged == front, || format!("a wrong tag on {face:?}"))?;
        }
        ensure(measured == 1, || format!("{measured} faces are measured"))?;
        exact::ambiguous_faces()?;
        let mut other = made.file.clone();
        other[100] ^= 1;
        let file = made.sidecar.file;
        ensure(
            memory.put(&made.file)? == file && memory.put(&other)? != file,
            || "the sidecar belongs to another file".to_owned(),
        )?;
        let identity = observed.identity.borrow().clone();
        serde_json::to_string(&identity).map_err(|error| error.to_string())
    };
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
        let part = filleted();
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
