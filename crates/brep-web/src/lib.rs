//! Exact solids in browsers (`A-029`): the calls to the bridge in `packages/brep-worker`, which runs in the worker of the export attempt and is loaded only when a part is exported.

#![cfg(target_family = "wasm")]

use cad_ir::exact::{
    BRIDGE, Beside, Description, ExactKernel, ExactSolid, Identity, KernelError, KernelFuture,
    Operation, Tessellation,
};
use cad_ir::matching::Face;
use js_sys::{Float64Array, Function, JsString, Object, Promise, Uint8Array, Uint32Array};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    /// What `open` of the bridge gives.
    type Opened;

    #[wasm_bindgen(method, getter)]
    fn identity(this: &Opened) -> String;

    #[wasm_bindgen(method, catch)]
    fn solid(this: &Opened) -> Result<Raw, JsValue>;

    /// One solid of the bridge.
    type Raw;

    #[wasm_bindgen(method, catch)]
    fn apply(this: &Raw, operation: &str) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch)]
    fn edges(this: &Raw) -> Result<String, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn describe(this: &Raw) -> Result<String, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn tessellate(this: &Raw, chord: f64, degrees: f64) -> Result<Pieces, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn write(this: &Raw) -> Result<Promise, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn read(this: &Raw, file: &Uint8Array) -> Result<Promise, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn close(this: &Raw) -> Result<(), JsValue>;

    type Pieces;

    #[wasm_bindgen(method, getter)]
    fn positions(this: &Pieces) -> Float64Array;

    #[wasm_bindgen(method, getter)]
    fn triangles(this: &Pieces) -> Uint32Array;

    #[wasm_bindgen(method, getter)]
    fn faces(this: &Pieces) -> Uint32Array;
}

/// The bridge, which loads its kernel when a part is first exported.
#[derive(Clone, Debug)]
pub struct Bridge {
    load: Function,
}

/// What JavaScript threw, in its own words.
fn words(error: JsValue) -> String {
    let error: JsString = Object::from(error).to_string();
    let error = String::from(error);
    let plain = error.strip_prefix("Error: ");
    plain.unwrap_or(&error).to_owned()
}

fn refused(error: JsValue) -> KernelError {
    KernelError::Refused(words(error))
}

fn read<T: DeserializeOwned>(text: &str) -> Result<T, KernelError> {
    serde_json::from_str(text)
        .map_err(|error| KernelError::Refused(format!("the bridge gave no message: {error}")))
}

fn text(value: &impl Serialize) -> Result<String, KernelError> {
    serde_json::to_string(value).map_err(|error| KernelError::Refused(error.to_string()))
}

impl Bridge {
    /// A bridge that `load` opens. It takes nothing, fetches the bridge and its kernel, and gives a promise of what `open` of `packages/brep-worker` gives.
    #[must_use]
    pub const fn new(load: Function) -> Self {
        Self { load }
    }
}

impl ExactKernel for Bridge {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        Box::pin(async move {
            let missing = |error| KernelError::Unavailable(words(error));
            let promise = self.load.call0(&JsValue::NULL).map_err(missing)?;
            let promise: Promise = promise.unchecked_into();
            let opened = JsFuture::from(promise).await.map_err(missing)?;
            let opened: Opened = opened.unchecked_into();
            let identity: Identity = read(&opened.identity())?;
            // A bridge that speaks another language is not asked for anything (`A-184`).
            BRIDGE
                .check("exact-kernel-bridge", identity.bridge)
                .map_err(|mismatch| KernelError::Unavailable(mismatch.to_string()))?;
            let solid: Box<dyn ExactSolid> = Box::new(Solid(opened.solid().map_err(refused)?));
            Ok((identity, solid))
        })
    }
}

/// A solid of the bridge.
struct Solid(Raw);

impl Drop for Solid {
    fn drop(&mut self) {
        // A kernel that has failed frees nothing any more.
        drop(self.0.close());
    }
}

impl Solid {
    fn divided(&self, chord: f64, degrees: f64) -> Result<Tessellation, KernelError> {
        let pieces = self.0.tessellate(chord, degrees).map_err(refused)?;
        Ok(Tessellation {
            positions: pieces.positions().to_vec().as_chunks::<3>().0.to_vec(),
            triangles: pieces.triangles().to_vec().as_chunks::<3>().0.to_vec(),
            faces: pieces.faces().to_vec(),
        })
    }
}

fn ready<'a, T: 'a>(value: Result<T, KernelError>) -> KernelFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

impl ExactSolid for Solid {
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()> {
        ready(text(operation).and_then(|text| self.0.apply(&text).map_err(refused)))
    }

    fn edges(&self) -> KernelFuture<'_, Vec<Beside>> {
        ready(self.0.edges().map_err(refused).and_then(|text| read(&text)))
    }

    fn describe(&self) -> KernelFuture<'_, Description> {
        ready(
            self.0
                .describe()
                .map_err(refused)
                .and_then(|text| read(&text)),
        )
    }

    fn tessellate(&self, chord: f64, degrees: f64) -> KernelFuture<'_, Tessellation> {
        ready(self.divided(chord, degrees))
    }

    fn write(&self) -> KernelFuture<'_, Vec<u8>> {
        Box::pin(async move {
            let file = JsFuture::from(self.0.write().map_err(refused)?);
            let file = file.await.map_err(refused)?;
            Ok(Uint8Array::new(&file).to_vec())
        })
    }

    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>> {
        Box::pin(async move {
            let faces = self.0.read(&Uint8Array::from(file)).map_err(refused)?;
            let faces = JsFuture::from(faces).await.map_err(refused)?;
            read(&faces.as_string().unwrap_or_default())
        })
    }
}
