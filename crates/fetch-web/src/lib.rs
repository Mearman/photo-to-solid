//! The registry of weights in a browser (`A-024`): the browser's own client, told neither to read nor to fill its cache. On any other target the crate is empty.
#![cfg(target_family = "wasm")]

use core_contracts::LocalFuture;
use js_sys::{Array, Function, Promise, Reflect, Uint8Array};
use orchestrator::registry::{Body, DownloadError, DownloadLimits, Pace, Registry, address};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, ReadableStreamDefaultReader, Request, RequestCache, RequestCredentials,
    RequestInit, RequestMode, Response,
};

/// A registry below one address, for a page or a worker.
#[derive(Clone, Debug)]
pub struct WebRegistry {
    /// The address, with or without a slash at its end.
    pub base: String,
    /// The time limits.
    pub limits: DownloadLimits,
}

/// What a script error says.
fn failed(error: &JsValue) -> DownloadError {
    let message = Reflect::get(error, &"message".into()).ok();
    let message = message.and_then(|message| message.as_string());
    DownloadError::Connection(message.unwrap_or_else(|| "the browser gave no reason".to_owned()))
}

/// Ends the request when it is dropped, so that nothing of a refused answer goes on arriving.
struct Running {
    controller: AbortController,
    pace: Pace,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.controller.abort();
    }
}

impl Running {
    /// Waits for `work` as long as the limits let the next byte take.
    async fn within(&self, work: Promise) -> Result<JsValue, DownloadError> {
        let now = js_sys::Date::now();
        let left = self.pace.left(now)?;
        let global = js_sys::global();
        let found = |name: &str| -> Result<Function, DownloadError> {
            let own = Reflect::get(&global, &name.into()).map_err(|error| failed(&error))?;
            own.dyn_into().map_err(|_| failed(&JsValue::NULL))
        };
        let (start, stop) = (found("setTimeout")?, found("clearTimeout")?);
        let late = JsValue::from_str("late");
        let mut timer = JsValue::UNDEFINED;
        let alarm = Promise::new(&mut |resolve, _| {
            let ring = resolve.bind1(&JsValue::UNDEFINED, &late);
            if let Ok(own) = start.call2(&JsValue::UNDEFINED, &ring, &left.into()) {
                timer = own;
            }
        });
        let ended = JsFuture::from(Promise::race(&Array::of2(&work, &alarm))).await;
        // The timer has rung or is not needed any more.
        drop(stop.call1(&JsValue::UNDEFINED, &timer));
        let ended = ended.map_err(|error| failed(&error))?;
        if ended == late {
            // The limit that was nearer names the failure, however late the timer rang.
            let passed = self.pace.left(now + left);
            return Err(passed.err().unwrap_or(DownloadError::Stalled));
        }
        Ok(ended)
    }
}

impl Registry for WebRegistry {
    fn open<'a>(
        &'a self,
        weight: &'a str,
    ) -> LocalFuture<'a, Result<Box<dyn Body + 'a>, DownloadError>> {
        Box::pin(async move {
            let text = |error: JsValue| failed(&error);
            let controller = AbortController::new().map_err(text)?;
            let options = RequestInit::new();
            options.set_method("GET");
            options.set_mode(RequestMode::Cors);
            options.set_credentials(RequestCredentials::Omit);
            options.set_cache(RequestCache::NoStore);
            options.set_signal(Some(&controller.signal()));
            let place = address(&self.base, weight);
            let request = Request::new_with_str_and_init(&place, &options).map_err(text)?;
            let running = Running {
                controller,
                pace: Pace::new(self.limits, js_sys::Date::now()),
            };
            let fetch = Reflect::get(&js_sys::global(), &"fetch".into()).map_err(text)?;
            let fetch: Function = fetch.dyn_into().map_err(|_| failed(&JsValue::NULL))?;
            let asked = fetch.call1(&JsValue::UNDEFINED, &request).map_err(text)?;
            // A refusal that nobody waits for any more is no error of the page.
            let asked: Promise = asked.unchecked_into();
            let answer = running.within(quiet(&asked)).await?;
            let answer: Response = answer.dyn_into().map_err(|_| failed(&JsValue::NULL))?;
            if !answer.ok() {
                return Err(DownloadError::Status(answer.status()));
            }
            let media_type = answer.headers().get("content-type").map_err(text)?;
            let reader = answer.body().map(|stream| stream.get_reader());
            let reader = reader
                .ok_or_else(|| DownloadError::Connection("the answer has no content".to_owned()))?;
            let body: Box<dyn Body> = Box::new(Arriving {
                running,
                media_type,
                reader: reader.unchecked_into(),
            });
            Ok(body)
        })
    }
}

/// The same promise, whose later refusal is taken note of.
fn quiet(promise: &Promise) -> Promise {
    thread_local! {
        /// It lives as long as the worker, since a promise may refuse long after its download.
        static IGNORED: Closure<dyn FnMut(JsValue)> = Closure::new(|_| {});
    }
    IGNORED.with(|ignored| drop(promise.catch(ignored)));
    promise.clone()
}

struct Arriving {
    running: Running,
    media_type: Option<String>,
    reader: ReadableStreamDefaultReader,
}

impl Body for Arriving {
    fn media_type(&self) -> Option<String> {
        self.media_type.clone()
    }

    fn next(&mut self) -> LocalFuture<'_, Result<Option<Vec<u8>>, DownloadError>> {
        Box::pin(async move {
            loop {
                let piece = self.running.within(quiet(&self.reader.read())).await?;
                let part = |name: &str| Reflect::get(&piece, &name.into());
                let part = |name| part(name).map_err(|error| failed(&error));
                if part("done")?.is_truthy() {
                    return Ok(None);
                }
                let bytes = Uint8Array::new(&part("value")?).to_vec();
                if !bytes.is_empty() {
                    let now = js_sys::Date::now();
                    self.running.pace.received(bytes.len(), now);
                    return Ok(Some(bytes));
                }
            }
        })
    }
}
