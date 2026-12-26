//! The WebAssembly module of the package `clipper2-wasm`, which the host loads and hands in.

use js_sys::{Array, BigInt, Function, Reflect};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};

use crate::{Join, Operation, Paths, Refusal, check};

#[wasm_bindgen]
extern "C" {
    /// A list of the module: of points in a polygon, or of polygons.
    type List;

    #[wasm_bindgen(method, catch)]
    fn size(this: &List) -> Result<u32, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn get(this: &List, index: u32) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn push_back(this: &List, item: &JsValue) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch)]
    fn delete(this: &List) -> Result<(), JsValue>;
}

/// A value of the module that is deleted with its value here, since JavaScript never frees the module's memory by itself.
struct Owned(List);

impl Drop for Owned {
    fn drop(&mut self) {
        // A module that has failed frees nothing any more.
        drop(self.0.delete());
    }
}

/// What JavaScript threw.
fn thrown(error: JsValue) -> Refusal {
    Refusal(String::from(js_sys::Object::from(error).to_string()))
}

/// The library.
#[derive(Clone, Debug)]
pub struct Clipper {
    module: JsValue,
}

impl Clipper {
    /// Wraps the instantiated module of `clipper2-wasm`.
    #[must_use]
    pub const fn new(module: JsValue) -> Self {
        Self { module }
    }

    fn member(&self, names: &[&str]) -> Result<JsValue, Refusal> {
        let mut value = self.module.clone();
        for name in names {
            value = Reflect::get(&value, &(*name).into()).map_err(thrown)?;
        }
        if value.is_undefined() {
            return Err(Refusal(format!("it has no {}", names.join("."))));
        }
        Ok(value)
    }

    fn function(&self, name: &str) -> Result<Function, Refusal> {
        let function = self.member(&[name])?;
        function
            .dyn_into()
            .map_err(|_| Refusal(format!("its {name} is no function")))
    }

    fn call(&self, name: &str, arguments: &[&JsValue]) -> Result<Owned, Refusal> {
        let arguments: Array = arguments.iter().collect();
        let result = self.function(name)?.apply(&self.module, &arguments);
        Ok(Owned(result.map_err(thrown)?.unchecked_into()))
    }

    fn packed(&self, paths: &Paths) -> Result<Owned, Refusal> {
        check(paths)?;
        let list = Reflect::construct(&self.function("Paths64")?, &Array::new()).map_err(thrown)?;
        let list = Owned(list.unchecked_into());
        for path in paths {
            let numbers: Array = path
                .iter()
                .flatten()
                .map(|part| BigInt::from(*part))
                .collect();
            let path = self.call("MakePath64", &[&numbers])?;
            list.0.push_back(&path.0).map_err(thrown)?;
        }
        Ok(list)
    }

    fn unpacked(list: &Owned) -> Result<Paths, Refusal> {
        let part = |point: &JsValue, axis: &str| {
            let value = Reflect::get(point, &axis.into()).map_err(thrown)?;
            let value = value.dyn_into::<BigInt>();
            let value = value.ok().and_then(|value| i64::try_from(value).ok());
            value
                .ok_or_else(|| Refusal("it gave back a point without whole coordinates".to_owned()))
        };
        let mut paths = Paths::new();
        for index in 0..list.0.size().map_err(thrown)? {
            let path = Owned(list.0.get(index).map_err(thrown)?.unchecked_into());
            let mut points = Vec::new();
            for index in 0..path.0.size().map_err(thrown)? {
                let point = path.0.get(index).map_err(thrown)?;
                points.push([part(&point, "x")?, part(&point, "y")?]);
            }
            paths.push(points);
        }
        Ok(paths)
    }

    /// Combines two sets of polygons.
    ///
    /// # Errors
    /// Returns [`Refusal`] if the library gives an error, or a coordinate is too large for it.
    pub fn combine(
        &self,
        operation: Operation,
        subjects: &Paths,
        clips: &Paths,
    ) -> Result<Paths, Refusal> {
        let (subjects, clips) = (self.packed(subjects)?, self.packed(clips)?);
        let name = match operation {
            Operation::Intersection => "Intersection",
            Operation::Union => "Union",
            Operation::Difference => "Difference",
        };
        let operation = self.member(&["ClipType", name])?;
        let fill = self.member(&["FillRule", "NonZero"])?;
        let result = self.call("BooleanOp64", &[&operation, &fill, &subjects.0, &clips.0])?;
        Self::unpacked(&result)
    }

    /// Moves the boundary of polygons outwards by `by`, or inwards if it is negative.
    ///
    /// # Errors
    /// As for [`Clipper::combine`].
    pub fn offset(&self, paths: &Paths, by: f64, join: Join) -> Result<Paths, Refusal> {
        let paths = self.packed(paths)?;
        let (name, miter_limit, arc_tolerance) = match join {
            Join::Round(tolerance) => ("Round", 2.0, tolerance),
            Join::Miter(limit) => ("Miter", limit, 0.0),
        };
        let join = self.member(&["JoinType", name])?;
        let end = self.member(&["EndType", "Polygon"])?;
        let numbers = [by, miter_limit, arc_tolerance].map(JsValue::from);
        let [by, miter_limit, arc_tolerance] = &numbers;
        let arguments = [&paths.0, by, &join, &end, miter_limit, arc_tolerance];
        Self::unpacked(&self.call("InflatePaths64", &arguments)?)
    }
}
