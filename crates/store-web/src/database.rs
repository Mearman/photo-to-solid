//! IndexedDB as futures: one database with a few stores, and transactions that ask for strict durability.

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Function, Promise};
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    IdbDatabase, IdbKeyRange, IdbObjectStore, IdbOpenDbRequest, IdbRequest, IdbTransaction,
    IdbTransactionMode,
};

use crate::js::{invoke, object, scope};

const NAME: &str = "photo-to-solid";
const VERSION: u32 = 1;

/// What is published: for each key, where its bytes are and how many.
pub(crate) const ITEMS: &str = "items";
/// The bytes of items that are not in files, by the name that their item gives.
pub(crate) const BYTES: &str = "bytes";
/// What the writers of areas have: staged items, claims, scratch files, and reserves, by a path that starts with the area.
pub(crate) const AREAS: &str = "areas";

const STORES: [&str; 3] = [ITEMS, BYTES, AREAS];

/// A connection.
#[derive(Clone)]
pub(crate) struct Database {
    inner: IdbDatabase,
}

/// Resolves with a request's result, or rejects with its error.
fn settled(request: &IdbRequest) -> Promise {
    Promise::new(&mut |resolve, reject| {
        let (success, failure) = (request.clone(), request.clone());
        let done = Closure::once_into_js(move || {
            let result = success.result().unwrap_or(JsValue::UNDEFINED);
            drop(resolve.call1(&JsValue::UNDEFINED, &result));
        });
        let failed = Closure::once_into_js(move |event: web_sys::Event| {
            // A failed request would otherwise end the whole transaction before its caller has seen why.
            event.prevent_default();
            let error = failure.error().ok().flatten();
            drop(reject.call1(
                &JsValue::UNDEFINED,
                &error.map_or(JsValue::UNDEFINED, Into::into),
            ));
        });
        request.set_onsuccess(Some(done.unchecked_ref::<Function>()));
        request.set_onerror(Some(failed.unchecked_ref::<Function>()));
    })
}

pub(crate) async fn result(request: &IdbRequest) -> Result<JsValue, JsValue> {
    JsFuture::from(settled(request)).await
}

/// A transaction that is waited for to its end.
pub(crate) struct Transaction {
    inner: IdbTransaction,
    ended: Promise,
}

impl Transaction {
    pub(crate) fn store(&self, name: &str) -> Result<IdbObjectStore, JsValue> {
        self.inner.object_store(name)
    }

    /// The durability that the browser has accepted, in its own word. An old one that knows none gives nothing.
    pub(crate) fn durability(&self) -> String {
        let known = js_sys::Reflect::get(&self.inner, &"durability".into());
        known
            .ok()
            .and_then(|known| known.as_string())
            .unwrap_or_default()
    }

    /// Commits. The data has reached the device, as far as the browser promises, when this returns.
    pub(crate) async fn commit(self) -> Result<(), JsValue> {
        JsFuture::from(self.ended).await.map(drop)
    }

    /// Gives up every change.
    pub(crate) async fn abort(self) {
        if self.inner.abort().is_ok() {
            // It ends in an error by design.
            drop(JsFuture::from(self.ended).await);
        }
    }
}

impl Database {
    pub(crate) async fn open() -> Result<Self, JsValue> {
        let factory = scope()?
            .indexed_db()?
            .ok_or("this browser has no IndexedDB")?;
        let request: IdbOpenDbRequest = factory.open_with_u32(NAME, VERSION)?;
        let failure: Rc<RefCell<Option<JsValue>>> = Rc::default();
        let (opening, failed) = (request.clone(), Rc::clone(&failure));
        let upgrade = Closure::<dyn FnMut()>::new(move || {
            let created = opening.result().and_then(|database| {
                let database: IdbDatabase = database.unchecked_into();
                STORES
                    .iter()
                    .try_for_each(|store| database.create_object_store(store).map(drop))
            });
            if let Err(error) = created {
                failed.replace(Some(error));
            }
        });
        request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
        let database = result(&request).await?;
        if let Some(error) = failure.take() {
            return Err(error);
        }
        Ok(Self {
            inner: database.unchecked_into(),
        })
    }

    fn begin(&self, stores: &[&str], mode: IdbTransactionMode) -> Result<Transaction, JsValue> {
        let names: Array = stores.iter().map(|name| JsValue::from_str(name)).collect();
        let mode = match mode {
            IdbTransactionMode::Readonly => "readonly",
            _ => "readwrite",
        };
        let options = object(&[("durability", "strict".into())])?;
        let arguments = [names.into(), mode.into(), options];
        let inner = invoke(&self.inner, "transaction", &arguments)?;
        let inner: IdbTransaction = inner.dyn_into()?;
        let watched = inner.clone();
        let ended = Promise::new(&mut |resolve, reject| {
            let failed = watched.clone();
            let failure = Closure::once_into_js(move || {
                let error = failed.error().map_or(JsValue::UNDEFINED, Into::into);
                drop(reject.call1(&JsValue::UNDEFINED, &error));
            });
            watched.set_oncomplete(Some(&resolve));
            watched.set_onabort(Some(failure.unchecked_ref()));
        });
        Ok(Transaction { inner, ended })
    }

    pub(crate) fn read(&self, stores: &[&str]) -> Result<Transaction, JsValue> {
        self.begin(stores, IdbTransactionMode::Readonly)
    }

    pub(crate) fn write(&self, stores: &[&str]) -> Result<Transaction, JsValue> {
        self.begin(stores, IdbTransactionMode::Readwrite)
    }

    pub(crate) async fn get(&self, store: &str, key: &str) -> Result<JsValue, JsValue> {
        let transaction = self.read(&[store])?;
        result(&transaction.store(store)?.get(&key.into())?).await
    }

    pub(crate) async fn put(&self, store: &str, key: &str, value: &JsValue) -> Result<(), JsValue> {
        let transaction = self.write(&[store])?;
        let request = transaction.store(store)?.put_with_key(value, &key.into())?;
        // The transaction's end tells of a request that failed, too, but not with the request's own error.
        if let Err(error) = result(&request).await {
            transaction.abort().await;
            return Err(error);
        }
        transaction.commit().await
    }

    pub(crate) async fn delete(&self, store: &str, key: &str) -> Result<(), JsValue> {
        let transaction = self.write(&[store])?;
        drop(transaction.store(store)?.delete(&key.into())?);
        transaction.commit().await
    }

    /// The keys that start with `prefix`, in ascending order.
    pub(crate) async fn keys(&self, store: &str, prefix: &str) -> Result<Vec<String>, JsValue> {
        let transaction = self.read(&[store])?;
        let keys = result(
            &transaction
                .store(store)?
                .get_all_keys_with_key(&starting(prefix)?)?,
        )
        .await?;
        Ok(keys
            .unchecked_into::<Array>()
            .iter()
            .filter_map(|key| key.as_string())
            .collect())
    }
}

/// Every key that starts with `prefix`.
fn starting(prefix: &str) -> Result<JsValue, JsValue> {
    // All keys are plain ASCII, so the highest code unit comes after each of them.
    IdbKeyRange::bound(&prefix.into(), &format!("{prefix}\u{ffff}").into()).map(Into::into)
}
