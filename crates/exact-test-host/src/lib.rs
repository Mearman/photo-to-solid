//! The test application of the stage runtime with the exact kernel in its export stage: the application and its workers in a page, and the harness in Node.
#![cfg(target_family = "wasm")]

use std::rc::Rc;

use artefact_store::manifest::JobManifest;
use brep_web::Bridge;
use cad_ir::exact::{Absent, ExactKernel};
use cad_testkit::cases::{self, bored, meshed, own, stepped};
use cad_testkit::struck::{MEANS, Means, Supply, workshop};
use cad_testkit::{Checked, ensure};
use core_contracts::component::SolidKernel;
use core_contracts::names::ExportFormat;
use js_sys::{Function, Promise, Reflect};
use manifold_adapter::Manifold;
use runtime_testkit::fixture::Order;
use runtime_testkit::rig::{Rig, finish};
use runtime_testkit::scenario::{OWN, Scenario, Step, reported};
use wasm_bindgen::prelude::*;
use web_test_host::rig::{Driver, WebRig, answer};

// ---- The application

/// Something that `tests/browser/host/worker.js` leaves in the worker's global scope.
fn given(name: &str) -> Result<JsValue, JsValue> {
    Reflect::get(&js_sys::global(), &name.into())
}

/// The number that a function of the worker's global scope gives.
fn number(name: &str) -> f64 {
    let function = given(name).and_then(JsCast::dyn_into::<Function>);
    let number = function.and_then(|function| function.call0(&JsValue::NULL));
    number
        .ok()
        .and_then(|number| number.as_f64())
        .unwrap_or(0.0)
}

const HERE: Means = Means {
    kernel: |_, _| match given("exactKernel").and_then(JsCast::dyn_into::<Function>) {
        Ok(load) => Rc::new(Bridge::new(load)) as Rc<dyn ExactKernel>,
        Err(_) => Rc::new(Absent("the worker's script offers no kernel".to_owned())),
    },
    booleans: || {
        Rc::new(Manifold::new(given("manifold").unwrap_or(JsValue::NULL))) as Rc<dyn SolidKernel>
    },
    now: || number("exactNow"),
    peak: || number("exactMemory") as u64,
};

/// Runs when the module is instantiated, before anything of the application.
#[wasm_bindgen(start)]
#[allow(unsafe_code)]
fn start() {
    // Each worker has a module of its own, so nothing has set them before.
    drop(MEANS.set(HERE));
    let _: Result<(), _> = OWN.set(workshop);
}

// ---- The harness

#[wasm_bindgen]
extern "C" {
    /// What the runner of these tests offers beside the driver's own methods.
    type Server;

    /// How many requests for a file of the exact kernel the server has had since the last `fresh`.
    #[wasm_bindgen(method, js_name = kernelRequests)]
    fn kernel_requests(this: &Server) -> Promise;
}

const NAMES: &[&str] = &[
    "exact_gate",
    "export_rerun",
    "export_timeout",
    "isolated_worker",
    "measurements_recorded",
    "organic_job_loads_no_kernel",
    "runtime_failure_prompt",
    "step_export_sidecar",
    "worker_unavailable",
];

/// The names of the tests that need the whole application, as a list in JSON.
#[wasm_bindgen]
#[allow(unsafe_code)]
#[must_use]
pub fn exact_test_names() -> String {
    let names: Vec<_> = NAMES.iter().map(|name| format!("web::{name}")).collect();
    serde_json::to_string(&names).unwrap_or_default()
}

/// Runs one test on the driver, and gives what it measured, if it measures something.
///
/// # Errors
/// Throws what the test found wrong.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn run_exact_test(name: String, driver: Driver) -> Result<Option<String>, JsValue> {
    let rig = WebRig(driver);
    let ended = run(name.trim_start_matches("web::"), &rig).await;
    ended.map_err(|error| js_sys::Error::new(&error).into())
}

async fn run(name: &str, rig: &WebRig) -> Checked<Option<String>> {
    match name {
        "exact_gate" => cases::exact_gate_ends(rig).await?,
        "export_rerun" | "export_timeout" => cases::export_ends(rig).await?,
        "isolated_worker" => cases::isolated_worker(rig).await?,
        "measurements_recorded" => {
            let measured = cases::measurements_recorded(rig).await?;
            let text = serde_json::to_string(&measured);
            return text.map(Some).map_err(|error| error.to_string());
        }
        "organic_job_loads_no_kernel" => organic_job_loads_no_kernel(rig).await?,
        "runtime_failure_prompt" => cases::runtime_failure_prompt(rig).await?,
        "step_export_sidecar" => cases::step_export_sidecar(rig).await?,
        "worker_unavailable" => cases::worker_unavailable(rig).await?,
        name => return Err(format!("no test {name}")),
    }
    Ok(None)
}

async fn requests(rig: &WebRig) -> Checked<f64> {
    let server: &Server = rig.0.unchecked_ref();
    let count = answer(server.kernel_requests()).await?.as_f64();
    count.ok_or_else(|| "the server gives no count".to_owned())
}

/// An organic job that runs to its 3MF file fetches nothing of the exact kernel. A STEP export in the same session then does (`A-097`).
async fn organic_job_loads_no_kernel(rig: &WebRig) -> Checked {
    rig.fresh().await?;
    let mut organic = Order::new();
    organic.photos.clear();
    let mut exact = organic.clone();
    exact.format = ExportFormat::Step;
    exact.route = None;
    let steps = vec![
        Step::Run,
        Step::Report,
        Step::Hold,
        Step::Submit(exact),
        Step::Run,
        Step::Report,
    ];
    let part = bored();
    let scenario = own(Scenario::job(organic, steps), &part, Supply::Shipped, &[])?;
    let app = rig.start(&scenario).await?;
    let held = rig.wait(app, "holding", 0).await?;
    let before = requests(rig).await?;
    let printed = report(&rig.log().await?[..held], 0)?;
    meshed(rig, &printed).await?;
    ensure(before == 0.0, || {
        format!("the organic job asked {before} times for the exact kernel")
    })?;
    rig.release().await?;
    let log = finish(rig, app, 0).await?;
    stepped(rig, &report(&log, 1)?).await?;
    let after = requests(rig).await?;
    // The module and its loader.
    ensure(after == 2.0, || {
        format!("the STEP export asked {after} times for the exact kernel")
    })
}

fn report(log: &[String], number: usize) -> Checked<JobManifest> {
    let mut lines = log.iter().filter(|line| line.starts_with("report "));
    reported(lines.nth(number).ok_or("no report")?)
}
