//! What the page gives the cases: the files of the repository, the solid kernel, and a place for their reports.

use std::cell::RefCell;

use manifold_adapter::Manifold;
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
extern "C" {
    /// The bytes of a file of the repository, or nothing where there is none.
    #[wasm_bindgen(js_namespace = globalThis, js_name = repositoryFile)]
    fn repository_file(path: &str) -> Option<Vec<u8>>;

    /// Takes a line of the report.
    #[wasm_bindgen(js_namespace = globalThis)]
    pub fn report(line: &str);

    /// Ends the test with the reason why it failed.
    #[wasm_bindgen(js_namespace = globalThis)]
    pub fn failed(reason: &str);
}

thread_local! {
    static KERNEL: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

/// Keeps the module of the solid kernel for [`solid_kernel`].
pub fn keep(module: JsValue) {
    KERNEL.replace(Some(module));
}

/// The solid kernel of a browser.
pub fn solid_kernel() -> Manifold {
    Manifold::new(KERNEL.with_borrow(Clone::clone).unwrap())
}

/// The bytes of a file of the repository, or `None` where there is none.
pub fn file(path: &str) -> Option<Vec<u8>> {
    repository_file(path)
}
