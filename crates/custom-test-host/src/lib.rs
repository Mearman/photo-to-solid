//! The cases of the custom models as a function for JavaScript. The suite of `crates/orchestrator` runs the same ones natively.

#![cfg(target_family = "wasm")]
// The cases are tests, which end with a panic where something is not so. The page then gets the reason through `failed`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[allow(dead_code)]
#[path = "../../orchestrator/tests/phase1_e2e/bench.rs"]
mod bench;
#[path = "../../orchestrator/tests/custom_models/cases.rs"]
mod cases;
mod host;

use std::rc::Rc;

use cases::Place;
use compute_backend::gpu::portable::{PortableBackend, Settings};
use compute_backend::meter::Meter;
use core_contracts::component::{BackendError, ComputeBackend};
use host::report;
use orchestrator::slots::Tier;
use probe_web::HostSigns;
use solid_testkit::counting::Allocator;
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

#[global_allocator]
static COUNTED: Allocator = Allocator;

/// The backend on the engine's adapter, or `None` where there is none and the plan requires none.
async fn portable(required: bool) -> Option<Rc<PortableBackend>> {
    let bytes = |name: &str| bench::limit(name, "bytes") as u64;
    let mut settings = Settings::new(bytes("tile_min"));
    settings.chunk_max = Some(bytes("mobile_chunk_max"));
    match PortableBackend::new(settings, Meter::new()).await {
        Ok(backend) => {
            assert_eq!(backend.interface(), "webgpu");
            Some(Rc::new(backend))
        }
        Err(BackendError::Unavailable(reason)) if !required => {
            report(&format!("no adapter: {reason}"));
            None
        }
        Err(error) => panic!("{error}"),
    }
}

/// Runs one case. `manifold` is the instantiated module of `manifold-3d`, `required` says that the plan assures this engine an adapter, and `touch_points` is what the page knows of the screen. A case that fails calls the page's `failed` with the reason and never returns.
#[wasm_bindgen]
pub async fn run(name: String, manifold: JsValue, required: bool, touch_points: u32) {
    std::panic::set_hook(Box::new(|info| host::failed(&info.to_string())));
    host::keep(manifold);
    let on_device = ["grammar_masking", "kernels_on_gpu"].contains(&name.as_str());
    let portable = if on_device {
        portable(required).await
    } else {
        None
    };
    let devices = portable
        .iter()
        .map(|own| Rc::clone(own) as Rc<dyn ComputeBackend>);
    let place = Place {
        devices: devices.collect(),
        portable: portable.clone(),
        tier: if HostSigns::read(touch_points).is_mobile() {
            Tier::Mobile
        } else {
            Tier::Larger
        },
    };
    report(&format!("{:?} tier", place.tier));
    match name.as_str() {
        "slot_swap" => cases::slot_swap(),
        "sparse_dispatch" => cases::sparse_dispatch(),
        "parametric_dispatch" => cases::parametric_dispatch(),
        "kernels_on_gpu" => cases::kernels_on_gpu(&place).await,
        "generated_is_inferred" => cases::generated_is_inferred(),
        "tier_selection" => cases::tier_selection(&place),
        "grammar_masking" => cases::grammar_masking(&place).await,
        "decoder_depth" => cases::decoder_depth(),
        "mobile_peak" => cases::mobile_peak(),
        _ => panic!("there is no case {name}"),
    }
}
