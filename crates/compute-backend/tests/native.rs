//! The suite `native` of `T-003`, which `scripts/native_dispatch.sh` runs on every host.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

use std::rc::Rc;

use compute_backend::meter::Meter;
use compute_backend::workload::deviation;
use core_contracts::component::ComputeBackend;

use common::{TILE_MIN, reference, run, tolerance, workload};

/// A native backend, with a way to read which pipelines ran.
struct Native {
    name: &'static str,
    backend: Rc<dyn ComputeBackend>,
    ran: Box<dyn Fn() -> Vec<(String, Vec<String>)>>,
}

macro_rules! native {
    ($name:expr, $opened:expr) => {{
        let backend = Rc::new($opened.unwrap_or_else(|error| panic!("{}: {error}", $name)));
        let log = Rc::clone(&backend);
        Native {
            name: $name,
            backend,
            ran: Box::new(move || {
                let ran = log.take_dispatched().into_iter();
                ran.map(|one| (one.kernel, one.pipelines)).collect()
            }),
        }
    }};
}

#[cfg(target_os = "macos")]
fn backends(meter: &Meter) -> Vec<Native> {
    use compute_backend::gpu::metal::{MatrixPath, backend};
    vec![
        native!("metal", backend(None, TILE_MIN, meter.clone())),
        native!(
            "metal-simd",
            backend(Some(MatrixPath::SimdGroup), TILE_MIN, meter.clone())
        ),
        native!(
            "metal-tensor",
            backend(Some(MatrixPath::Tensor), TILE_MIN, meter.clone())
        ),
    ]
}

#[cfg(target_os = "linux")]
fn backends(meter: &Meter) -> Vec<Native> {
    use compute_backend::gpu::cuda;
    use compute_backend::gpu::vulkan::{self, DeviceChoice};
    let vulkan = |choice| {
        let library = vulkan::driver_library();
        vulkan::backend(library, choice, TILE_MIN, meter.clone())
    };
    // The software adapter is what the hosted Linux environment has.
    let mut all = vec![native!("vulkan-software", vulkan(DeviceChoice::Software))];
    if std::env::var("PHOTO_TO_SOLID_ENVIRONMENT").as_deref() != Ok("linux-ci") {
        let library = cuda::driver_library();
        all.push(native!(
            "cuda",
            cuda::backend(library, TILE_MIN, meter.clone())
        ));
        all.push(native!("vulkan", vulkan(DeviceChoice::Gpu)));
    }
    all
}

#[test]
fn every_registered_kernel() {
    let mut wrong = Vec::new();
    for native in backends(&Meter::new()) {
        println!("{:?}", native.backend.device());
        for case in workload().cases {
            let output = run(native.backend.as_ref(), &case);
            let far = deviation(&output, &reference("cpu_reference", &case.kernel));
            println!(
                "{}: {}: {far:.2e} {:?}",
                native.name,
                case.kernel,
                (native.ran)()
            );
            if far > tolerance(case.kernel().unwrap().precision) {
                wrong.push((native.name, case.kernel));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}
