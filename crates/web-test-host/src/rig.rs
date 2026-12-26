//! The harness side: the tests of the kit, on functions that the test runner implements with its driver.

use artefact_store::storage::Key;
use js_sys::{Promise, Uint8Array};
use runtime_testkit::rig::{AppId, Rig, RigFuture, Traits};
use runtime_testkit::scenario::Scenario;
use runtime_testkit::{host_cases, ingestion_cases};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    /// What the test runner offers. Each method returns a promise, and each result is a plain value.
    pub type Driver;

    #[wasm_bindgen(method)]
    fn fresh(this: &Driver) -> Promise;
    #[wasm_bindgen(method)]
    fn start(this: &Driver, scenario: &str) -> Promise;
    #[wasm_bindgen(method)]
    fn log(this: &Driver) -> Promise;
    #[wasm_bindgen(method)]
    fn wait(this: &Driver, app: u32, text: &str, from: f64) -> Promise;
    #[wasm_bindgen(method)]
    fn kill(this: &Driver, app: u32) -> Promise;
    /// Says a word to an application: `cancel`, `lose`, or `go`.
    #[wasm_bindgen(method)]
    fn say(this: &Driver, app: u32, word: &str) -> Promise;
    #[wasm_bindgen(method)]
    fn freeze(this: &Driver, app: u32, milliseconds: f64) -> Promise;
    #[wasm_bindgen(method)]
    fn hide(this: &Driver, app: u32, milliseconds: f64) -> Promise;
    #[wasm_bindgen(method)]
    fn release(this: &Driver) -> Promise;
    #[wasm_bindgen(method)]
    fn ended(this: &Driver, app: u32) -> Promise;
    #[wasm_bindgen(method)]
    fn stored(this: &Driver) -> Promise;
    #[wasm_bindgen(method)]
    fn read(this: &Driver, key: &str) -> Promise;
    #[wasm_bindgen(method)]
    fn flip(this: &Driver, key: &str) -> Promise;
    #[wasm_bindgen(method)]
    fn remove(this: &Driver, key: &str) -> Promise;
    #[wasm_bindgen(method)]
    fn delivered(this: &Driver) -> Promise;
    #[wasm_bindgen(method, js_name = clearDelivered)]
    fn clear_delivered(this: &Driver) -> Promise;
    /// Opens a second tab that holds the synchronous handle of an item's file until the next `fresh`.
    #[wasm_bindgen(method)]
    pub fn hold(this: &Driver, key: &str) -> Promise;
    /// The number of stage workers that live although the browser has had time to end them.
    #[wasm_bindgen(method)]
    pub fn workers(this: &Driver) -> Promise;
    /// Whether the plan's conventions require an adapter for WebGPU in this engine and environment.
    #[wasm_bindgen(method, js_name = requiresAdapter)]
    pub fn requires_adapter(this: &Driver) -> Promise;
    /// Whether the browser runs on a mobile host.
    #[wasm_bindgen(method, js_name = isMobile)]
    pub fn is_mobile(this: &Driver) -> Promise;
    /// Builds the release compute module and says whether its size is `within` or `beyond` its bound.
    #[wasm_bindgen(method, js_name = bundleSize)]
    pub fn bundle_size(this: &Driver) -> Promise;
    /// Clears the origin, as a browser does under storage pressure.
    #[wasm_bindgen(method, js_name = clearOrigin)]
    pub fn clear_origin(this: &Driver) -> Promise;
}

/// The driver as a rig.
pub struct WebRig(pub Driver);

/// Waits for the driver and turns its error into text.
pub async fn answer(promise: Promise) -> Result<JsValue, String> {
    JsFuture::from(promise)
        .await
        .map_err(|error| store_web::reason(&error))
}

fn json<T: serde::de::DeserializeOwned>(value: &JsValue) -> Result<T, String> {
    let text = value.as_string().ok_or("the driver gave no text")?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

macro_rules! ask {
    ($promise:expr) => {
        Box::pin(async move { answer($promise).await.map(drop) })
    };
}

impl Rig for WebRig {
    fn traits(&self) -> Traits {
        Traits {
            browser: true,
            isolates: true,
            processes: false,
            flush: "flush",
            publish: "transaction",
            background: true,
        }
    }

    fn fresh(&self) -> RigFuture<'_, ()> {
        ask!(self.0.fresh())
    }

    fn start<'a>(&'a self, scenario: &'a Scenario) -> RigFuture<'a, AppId> {
        Box::pin(async move {
            let text = serde_json::to_string(scenario).map_err(|error| error.to_string())?;
            let number = answer(self.0.start(&text)).await?.as_f64();
            Ok(AppId(number.ok_or("the driver gave no number")? as u32))
        })
    }

    fn log(&self) -> RigFuture<'_, Vec<String>> {
        Box::pin(async move { json(&answer(self.0.log()).await?) })
    }

    fn wait<'a>(&'a self, app: AppId, text: &'a str, from: usize) -> RigFuture<'a, usize> {
        Box::pin(async move {
            let index = answer(self.0.wait(app.0, text, from as f64))
                .await?
                .as_f64();
            Ok(index.ok_or("the driver gave no index")? as usize)
        })
    }

    fn kill(&self, app: AppId) -> RigFuture<'_, ()> {
        ask!(self.0.kill(app.0))
    }

    fn kill_boundary(&self, app: AppId) -> RigFuture<'_, ()> {
        ask!(self.0.say(app.0, "lose"))
    }

    fn freeze(&self, app: AppId, milliseconds: u64) -> RigFuture<'_, ()> {
        ask!(self.0.freeze(app.0, milliseconds as f64))
    }

    fn hide(&self, app: AppId, milliseconds: u64) -> RigFuture<'_, ()> {
        ask!(self.0.hide(app.0, milliseconds as f64))
    }

    fn cancel(&self, app: AppId) -> RigFuture<'_, ()> {
        ask!(self.0.say(app.0, "cancel"))
    }

    fn release(&self) -> RigFuture<'_, ()> {
        ask!(self.0.release())
    }

    fn ended(&self, app: AppId) -> RigFuture<'_, ()> {
        ask!(self.0.ended(app.0))
    }

    fn stored(&self) -> RigFuture<'_, Vec<(String, u64)>> {
        Box::pin(async move { json(&answer(self.0.stored()).await?) })
    }

    fn read<'a>(&'a self, key: &'a Key) -> RigFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            let bytes = answer(self.0.read(key.as_str())).await?;
            let is_there = !bytes.is_null() && !bytes.is_undefined();
            Ok(is_there.then(|| Uint8Array::new(&bytes).to_vec()))
        })
    }

    fn flip<'a>(&'a self, key: &'a Key) -> RigFuture<'a, ()> {
        ask!(self.0.flip(key.as_str()))
    }

    fn delete<'a>(&'a self, key: &'a Key) -> RigFuture<'a, ()> {
        ask!(self.0.remove(key.as_str()))
    }

    fn delivered(&self) -> RigFuture<'_, Vec<(String, Vec<u8>)>> {
        Box::pin(async move {
            let files = js_sys::Array::from(&answer(self.0.delivered()).await?);
            let file = |file: JsValue| {
                let file = js_sys::Array::from(&file);
                let name = file.get(0).as_string().ok_or("a download without a name")?;
                Ok((name, Uint8Array::new(&file.get(1)).to_vec()))
            };
            files.iter().map(file).collect()
        })
    }

    /// Only a folder has a file that could change under the application.
    fn flip_delivered<'a>(&'a self, name: &'a str) -> RigFuture<'a, ()> {
        Box::pin(std::future::ready(Err(format!("{name} was handed over"))))
    }

    fn clear_delivered(&self) -> RigFuture<'_, ()> {
        ask!(self.0.clear_delivered())
    }
}

/// The names of every test of the browsers, as a list in JSON. The runner gives the prefix that it runs them under.
#[wasm_bindgen]
#[allow(unsafe_code)]
#[must_use]
pub fn test_names(suite: &str) -> String {
    if suite == "ingestion" {
        let names = ingestion_cases::NAMES.iter();
        let names: Vec<_> = names.map(|name| format!("web::{name}")).collect();
        return serde_json::to_string(&names).unwrap_or_default();
    }
    let host = host_cases::NAMES.iter().map(|name| format!("host::{name}"));
    let web = crate::cases::NAMES
        .iter()
        .map(|name| format!("web::{name}"));
    let names: Vec<_> = host.chain(web).collect();
    serde_json::to_string(&names).unwrap_or_default()
}

/// The names of the compute tests, those that only a mobile host runs apart from the others, as an object of two lists in JSON.
#[wasm_bindgen]
#[allow(unsafe_code)]
#[must_use]
pub fn compute_test_names() -> String {
    use crate::compute_cases::{MOBILE, NAMES};
    serde_json::json!({ "web": NAMES, "webmobile": MOBILE }).to_string()
}

/// Runs one compute test, whose name has no prefix, on the driver.
///
/// # Errors
/// Returns what the test found wrong.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn run_compute_test(name: String, driver: Driver) -> Result<(), JsValue> {
    let rig = WebRig(driver);
    let ended = crate::compute_cases::run(&name, &rig).await;
    ended.map_err(|error| js_sys::Error::new(&error).into())
}

/// Runs one test on the driver.
///
/// # Errors
/// Returns what the test found wrong.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn run_test(name: String, driver: Driver) -> Result<(), JsValue> {
    let rig = WebRig(driver);
    let ended = match name.split_once("::") {
        Some(("host", case)) => host_cases::run(case, &rig).await,
        Some((_, case)) if ingestion_cases::NAMES.contains(&case) => {
            ingestion_cases::run(case, &rig).await
        }
        Some((_, case)) => crate::cases::run(case, &rig).await,
        None => Err("a test has a prefix".to_owned()),
    };
    ended.map_err(|error| js_sys::Error::new(&error).into())
}
