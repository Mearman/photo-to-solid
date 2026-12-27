//! The one place that names the exact kernel of a native build (`A-016`).
//!
//! Everything else sees the shared trait. A build chooses the kernel by a feature of this crate, so a distribution that may not hold OCCT is built without any part of it.

use std::path::Path;
use std::rc::Rc;

use cad_ir::exact::ExactKernel;

#[cfg(all(feature = "occt", feature = "mock"))]
compile_error!("the slot holds one kernel: build with --no-default-features and one feature");

/// The kernel of this build, whose libraries, if it has any, lie in `libraries`. `boundary` says where the host runs exact exports, for the record.
#[cfg(all(feature = "occt", not(feature = "mock")))]
#[must_use]
pub fn kernel(libraries: &Path, boundary: &str) -> Rc<dyn ExactKernel> {
    Rc::new(occt_adapter::Occt::new(libraries, boundary))
}

/// The kernel of this build, whose libraries, if it has any, lie in `libraries`. `boundary` says where the host runs exact exports, for the record.
#[cfg(all(feature = "mock", not(feature = "occt")))]
#[must_use]
pub fn kernel(libraries: &Path, boundary: &str) -> Rc<dyn ExactKernel> {
    mock_kernel::kernel(libraries, boundary)
}

/// The kernel of this build, which has none, so a job leaves out its STEP file and says so (`A-147`).
#[cfg(not(any(feature = "occt", feature = "mock")))]
#[must_use]
pub fn kernel(_: &Path, _: &str) -> Rc<dyn ExactKernel> {
    Rc::new(cad_ir::exact::Absent(
        "this build has no exact kernel".to_owned(),
    ))
}
