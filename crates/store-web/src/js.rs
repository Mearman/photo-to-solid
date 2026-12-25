//! Small helpers around JavaScript values.

use std::cell::Cell;

use js_sys::Uint8Array;
use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::{DomException, WorkerGlobalScope};

/// The worker that this code runs in.
pub(crate) fn scope() -> Result<WorkerGlobalScope, JsValue> {
    js_sys::global()
        .dyn_into()
        .map_err(|_| JsValue::from_str("this is no worker"))
}

/// Calls a method that `web-sys` binds only as unstable, although every supported browser has it.
pub(crate) fn invoke(
    object: &JsValue,
    method: &str,
    arguments: &[JsValue],
) -> Result<JsValue, JsValue> {
    let function: js_sys::Function = js_sys::Reflect::get(object, &method.into())?.dyn_into()?;
    function.apply(object, &arguments.iter().collect())
}

/// An object with these properties.
pub(crate) fn object(properties: &[(&str, JsValue)]) -> Result<JsValue, JsValue> {
    let object = js_sys::Object::new();
    for (name, value) in properties {
        js_sys::Reflect::set(&object, &(*name).into(), value)?;
    }
    Ok(object.into())
}

/// The browser's name for an error, such as `QuotaExceededError`.
pub(crate) fn name(error: &JsValue) -> String {
    if let Some(error) = error.dyn_ref::<DomException>() {
        return error.name();
    }
    match error.dyn_ref::<js_sys::Error>() {
        Some(error) => String::from(error.name()),
        None => String::new(),
    }
}

/// An error in the browser's words.
#[must_use]
pub fn reason(error: &JsValue) -> String {
    if let Some(error) = error.dyn_ref::<DomException>() {
        return format!("{}: {}", error.name(), error.message());
    }
    match error.dyn_ref::<js_sys::Error>() {
        Some(error) => format!("{}: {}", error.name(), error.message()),
        None => error.as_string().unwrap_or_else(|| format!("{error:?}")),
    }
}

/// An error of the browser's own kind, for a refusal that a recorder injects.
pub(crate) fn exception(name: &str) -> JsValue {
    let error = DomException::new_with_message_and_name("injected by the recorder", name);
    error.map_or_else(|error| error, Into::into)
}

thread_local! {
    static HELD: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// Bytes that this worker has the browser hold outside WebAssembly memory. They count towards an export's buffer (`A-082`).
pub(crate) struct Copied {
    bytes: Uint8Array,
    length: u64,
}

impl Copied {
    /// Copies `bytes` out, so that WebAssembly memory may grow while the browser still reads.
    pub(crate) fn new(bytes: &[u8]) -> Self {
        Self::of(Uint8Array::from(bytes))
    }

    /// Counts an array that the browser has made.
    pub(crate) fn of(bytes: Uint8Array) -> Self {
        let length = u64::from(bytes.length());
        HELD.with(|held| {
            let now = held.get().0 + length;
            held.set((now, held.get().1.max(now)));
        });
        Self { bytes, length }
    }

    pub(crate) const fn bytes(&self) -> &Uint8Array {
        &self.bytes
    }
}

impl Drop for Copied {
    fn drop(&mut self) {
        HELD.with(|held| held.set((held.get().0 - self.length, held.get().1)));
    }
}

/// The most bytes that the adapters of this worker had the browser hold at once since the last call, which starts the count again.
#[must_use]
pub fn take_held_peak() -> u64 {
    HELD.with(|held| {
        let (now, most) = held.get();
        held.set((now, now));
        most
    })
}
