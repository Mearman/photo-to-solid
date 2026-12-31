//! Web Locks, which the browser releases when the tab or worker that holds one ends, however it ends (`A-113`).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::lock::{LockGuard, LockProvider};
use core_contracts::LocalFuture;
use js_sys::{Function, Promise};
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::js::{invoke, object, reason, scope};

/// The locks of one application in its origin.
#[derive(Clone, Copy, Debug, Default)]
pub struct WebLocks;

thread_local! {
    /// The locks that this worker has let go, by their full names, with what settles once the browser has taken each back.
    static RELEASED: RefCell<BTreeMap<String, Promise>> = RefCell::default();
}

/// A lock that is held until this value is dropped.
struct WebLock {
    name: String,
    release: Function,
    ended: Promise,
}

impl LockGuard for WebLock {}

impl Drop for WebLock {
    fn drop(&mut self) {
        // The browser gives the lock up some time after the promise that this resolves is settled. Calling it cannot fail.
        drop(self.release.call0(&JsValue::UNDEFINED));
        let (name, ended) = (std::mem::take(&mut self.name), self.ended.clone());
        RELEASED.with_borrow_mut(|released| released.insert(name, ended));
    }
}

/// The full name, so that the locks of another program on the same origin are left alone.
fn full(name: &str) -> String {
    format!("photo-to-solid-{name}")
}

impl WebLocks {
    fn manager() -> Result<JsValue, JsValue> {
        js_sys::Reflect::get(&scope()?.navigator(), &"locks".into())
    }

    /// Whether this browser offers locks at all.
    #[must_use]
    pub fn exist() -> bool {
        Self::manager().is_ok_and(|manager| !manager.is_undefined())
    }

    /// Asks for a lock, at once or when it becomes free, and resolves to the function that releases it, or to `None`.
    async fn request(name: &str, wait: bool) -> Result<Option<WebLock>, JsValue> {
        let options = object(&[("ifAvailable", (!wait).into())])?;
        let held: Rc<Cell<Option<Function>>> = Rc::default();
        let (keep, name) = (Rc::clone(&held), full(name));
        // A lock that this worker has let go would otherwise still seem to be taken.
        let released = RELEASED.with_borrow_mut(|released| released.remove(&name));
        if let Some(released) = released {
            JsFuture::from(released).await?;
        }
        let ended: Rc<Cell<Option<Promise>>> = Rc::default();
        let manager = Self::manager()?;
        let answered = Promise::new(&mut |answer, refuse| {
            let keep = Rc::clone(&keep);
            // The browser holds the lock for as long as the promise that this returns is open.
            let granted = Closure::once_into_js(move |lock: JsValue| -> JsValue {
                if lock.is_null() {
                    drop(answer.call0(&JsValue::UNDEFINED));
                    return JsValue::UNDEFINED;
                }
                let open = Promise::new(&mut |release, _| keep.set(Some(release)));
                drop(answer.call0(&JsValue::UNDEFINED));
                open.into()
            });
            let failed = Closure::<dyn FnMut(JsValue)>::once(move |error: JsValue| {
                drop(refuse.call1(&JsValue::UNDEFINED, &error));
            });
            let arguments = [name.as_str().into(), options.clone(), granted];
            let request = invoke(&manager, "request", &arguments).and_then(JsCast::dyn_into);
            match request {
                Ok(request) => {
                    let request: Promise = request;
                    drop(request.catch(&failed));
                    ended.set(Some(request));
                    // The browser calls it at most once, and only while the request is open.
                    failed.forget();
                }
                Err(error) => drop(
                    failed
                        .into_js_value()
                        .unchecked_into::<Function>()
                        .call1(&JsValue::UNDEFINED, &error),
                ),
            }
        });
        JsFuture::from(answered).await?;
        let held = held.take().zip(ended.take());
        Ok(held.map(|(release, ended)| WebLock {
            name,
            release,
            ended,
        }))
    }

    /// Resolves once nobody holds the lock called `name` any more.
    ///
    /// # Errors
    /// Returns the browser's error.
    pub async fn wait_for_release(name: &str) -> Result<(), String> {
        let taken = Self::request(name, true).await;
        taken.map(drop).map_err(|error| reason(&error))
    }
}

impl LockProvider for WebLocks {
    fn try_acquire<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Option<Box<dyn LockGuard>>, String>> {
        Box::pin(async move {
            let lock = Self::request(name, false).await;
            let lock = lock.map_err(|error| reason(&error))?;
            Ok(lock.map(|lock| Box::new(lock) as Box<dyn LockGuard>))
        })
    }
}
