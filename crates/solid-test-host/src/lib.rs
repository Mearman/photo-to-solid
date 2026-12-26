//! The checks of `solid-testkit` as functions for JavaScript. Each takes the texts of the files that it needs, and throws the reason if it fails.

#![cfg(target_family = "wasm")]

use clipper_adapter::Clipper;
use manifold_adapter::Manifold;
use serde::de::DeserializeOwned;
use solid_testkit::checks::{self, Digests, Surfaces, Verdicts};
use solid_testkit::kernels::{self, Results, port_statement};
use solid_testkit::{Checked, ensure, exact, limits};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

type Outcome<T = ()> = Result<T, JsValue>;

fn thrown<T>(result: Checked<T>) -> Outcome<T> {
    result.map_err(|reason| js_error(&reason))
}

fn js_error(reason: &str) -> JsValue {
    wasm_bindgen::JsError::new(reason).into()
}

fn stored<T: DeserializeOwned>(text: &str) -> Checked<T> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

/// Every predicate against rational arithmetic.
#[wasm_bindgen]
pub fn exact_predicates() -> Outcome {
    thrown(exact::exact_predicates())
}

/// Every defect, with the verdicts that the native build gives.
#[wasm_bindgen]
pub fn gate_predicates(limits_text: &str, verdicts: &str) -> Outcome {
    let run = || {
        let native: Verdicts = stored(verdicts)?;
        let found = checks::gate_predicates(&limits(limits_text)?)?;
        ensure(found == native, || {
            format!("{found:?} where the native build gives {native:?}")
        })
    };
    thrown(run())
}

/// The test for self-intersection. Returns the number of pairs in the densest fixture.
#[wasm_bindgen]
pub fn self_intersection(limits_text: &str) -> Outcome<f64> {
    let run = || checks::self_intersection(&limits(limits_text)?);
    thrown(run()).map(|pairs| pairs as f64)
}

/// The measurement of walls.
#[wasm_bindgen]
pub fn wall_sampling(limits_text: &str) -> Outcome {
    thrown(limits(limits_text).and_then(|limits| checks::wall_sampling(&limits)))
}

/// Both methods of repair, against each other and against the native results.
#[wasm_bindgen]
pub fn repair_methods(limits_text: &str, tolerance: f64, surfaces: &str) -> Outcome {
    let run = || {
        let native: Surfaces = stored(surfaces)?;
        checks::repair_methods(&limits(limits_text)?, tolerance, Some(&native))
    };
    thrown(run()).map(drop)
}

/// The files of one solid, against the stored digests.
#[wasm_bindgen]
pub fn serialise_identical(digests: &str) -> Outcome {
    let run = || {
        let native: Digests = stored(digests)?;
        let found = checks::serialise()?;
        ensure(found == native, || {
            format!("{found:?} where {native:?} is stored")
        })
    };
    thrown(run())
}

/// Every Boolean fixture through the instantiated module of `manifold-3d`, against the native results.
#[wasm_bindgen]
pub fn booleans(module: JsValue, limits_text: &str, tolerance: f64, results: &str) -> Outcome {
    let run = || {
        let native: Results = stored(results)?;
        let kernel = Manifold::new(module);
        kernels::booleans(
            &limits(limits_text)?,
            tolerance,
            Some(&native),
            |operation, left, right| kernel.combine(operation, left, right),
        )
    };
    thrown(run()).map(drop)
}

/// Every offset fixture through the instantiated module of `clipper2-wasm`. Returns what the Rust port does with them in this build.
#[wasm_bindgen]
pub fn offsets(module: JsValue) -> Outcome<String> {
    let run = || {
        kernels::offsets(&Clipper::new(module))?;
        let statement = port_statement();
        ensure(statement.passes == statement.reason.is_none(), || {
            "the statement contradicts itself".to_owned()
        })?;
        Ok(statement.to_string())
    };
    thrown(run())
}
