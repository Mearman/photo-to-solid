//! The WebAssembly module of the package `manifold-3d`, which the host loads and hands in.

use core_contracts::schema::BooleanOperation;
use js_sys::{Float64Array, Object, Reflect, Uint32Array};
use solid_engine::mesh::Mesh;
use solid_engine::work::EngineError;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};

use crate::{checked, refused};

#[wasm_bindgen]
extern "C" {
    /// The instantiated module, once its `setup` has run.
    type Module;

    type RawSolid;

    #[wasm_bindgen(method, catch)]
    fn status(this: &RawSolid) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch, js_name = getMesh64)]
    fn mesh(this: &RawSolid) -> Result<RawMesh, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn delete(this: &RawSolid) -> Result<(), JsValue>;

    type RawMesh;

    #[wasm_bindgen(method, getter, js_name = numProp)]
    fn width(this: &RawMesh) -> u32;

    #[wasm_bindgen(method, getter, js_name = vertProperties)]
    fn properties(this: &RawMesh) -> Float64Array;

    #[wasm_bindgen(method, getter, js_name = triVerts)]
    fn corners(this: &RawMesh) -> Uint32Array;
}

/// The library.
#[derive(Clone, Debug)]
pub struct Manifold {
    module: JsValue,
}

/// What JavaScript threw.
fn thrown(error: JsValue) -> EngineError {
    let error: js_sys::JsString = js_sys::Object::from(error).to_string();
    refused(String::from(error))
}

/// A solid that is deleted with its value, since JavaScript never frees the module's memory by itself.
struct OwnedSolid(RawSolid);

impl Drop for OwnedSolid {
    fn drop(&mut self) {
        // A module that has failed frees nothing any more.
        drop(self.0.delete());
    }
}

impl OwnedSolid {
    fn accept(raw: JsValue) -> Result<Self, EngineError> {
        let solid = Self(raw.unchecked_into());
        let status = solid.0.status().map_err(thrown)?;
        match status.as_string().as_deref() {
            Some("NoError") => Ok(solid),
            _ => Err(refused(format_args!("its error {status:?}"))),
        }
    }
}

impl Manifold {
    /// Wraps the instantiated module of `manifold-3d`, whose `setup` the host has called.
    #[must_use]
    pub const fn new(module: JsValue) -> Self {
        Self { module }
    }

    fn class(&self, name: &str) -> Result<js_sys::Function, EngineError> {
        let class = Reflect::get(&self.module, &name.into()).map_err(thrown)?;
        class
            .dyn_into()
            .map_err(|_| refused(format_args!("it has no {name}")))
    }

    fn solid(&self, mesh: &Mesh) -> Result<OwnedSolid, EngineError> {
        mesh.check()?;
        let options = Object::new();
        let points = Float64Array::from(mesh.positions.as_flattened());
        let corners = Uint32Array::from(mesh.triangles.as_flattened());
        for (name, value) in [
            ("numProp", JsValue::from(3)),
            ("vertProperties", points.into()),
            ("triVerts", corners.into()),
        ] {
            Reflect::set(&options, &name.into(), &value).map_err(thrown)?;
        }
        let build = |class: &str, argument: &JsValue| {
            let arguments = js_sys::Array::of1(argument);
            Reflect::construct(&self.class(class)?, &arguments).map_err(thrown)
        };
        OwnedSolid::accept(build("Manifold", &build("Mesh64", &options)?)?)
    }

    /// Combines two closed solids. The faces of the result are `inferred`.
    ///
    /// # Errors
    /// Returns [`EngineError::Input`] if the library refuses a solid.
    pub fn combine(
        &self,
        operation: BooleanOperation,
        left: &Mesh,
        right: &Mesh,
    ) -> Result<Mesh, EngineError> {
        let (left, right) = (self.solid(left)?, self.solid(right)?);
        let name = match operation {
            BooleanOperation::Union => "union",
            BooleanOperation::Difference => "difference",
            BooleanOperation::Intersection => "intersection",
        };
        let class = self.class("Manifold")?;
        let combine = Reflect::get(&class, &name.into()).map_err(thrown)?;
        let combine: js_sys::Function = combine
            .dyn_into()
            .map_err(|_| refused(format_args!("it has no {name}")))?;
        let result = combine.call2(&class, &left.0, &right.0).map_err(thrown)?;
        let mesh = OwnedSolid::accept(result)?.0.mesh().map_err(thrown)?;
        if mesh.width() != 3 {
            return Err(refused(format_args!(
                "it gave {} numbers for each vertex",
                mesh.width()
            )));
        }
        let (points, corners) = (mesh.properties().to_vec(), mesh.corners().to_vec());
        checked(Mesh::inferred(
            points.as_chunks::<3>().0.to_vec(),
            corners.as_chunks::<3>().0.to_vec(),
        ))
    }
}
