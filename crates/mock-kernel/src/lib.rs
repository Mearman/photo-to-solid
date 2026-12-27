//! A kernel for the slot that is none of the application's own.

use std::path::Path;
use std::rc::Rc;

use cad_ir::exact::ExactKernel;
use cad_testkit::kernel::{MockKernel, Script};

/// A file of this name among the libraries makes the kernel give a solid with a hole in its surface, which no gate may let through.
pub const OPEN: &str = "open";

/// The mock kernel, which has no libraries of its own.
#[must_use]
pub fn kernel(libraries: &Path, _: &str) -> Rc<dyn ExactKernel> {
    let script = Script::new();
    if libraries.join(OPEN).exists() {
        script.mesh.borrow_mut().triangles.pop();
        script.mesh.borrow_mut().measured.pop();
    }
    Rc::new(MockKernel(script))
}
