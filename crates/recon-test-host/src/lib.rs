//! The browser tests of measured reconstruction as functions for JavaScript. Each returns the lines of its report, and throws the reason if it fails.

#![cfg(target_family = "wasm")]

use std::rc::Rc;

use compute_backend::cpu::CpuBackend;
use compute_backend::gpu::portable::{PortableBackend, Settings, WGPU};
use compute_backend::meter::Meter;
use core_contracts::component::{BackendError, Component, ComputeBackend};
use core_contracts::limits::Limits;
use orchestrator::dispatch::{Dispatcher, Permission};
use recon_testkit::reference::{Files, Tolerances, compare};
use recon_testkit::registering::on_cpu;
use recon_testkit::small_scene::{Built, build, decode, ran_on};
use recon_testkit::{Checked, Counter, ensure, kernels};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

macro_rules! file {
    ($path:literal) => {
        include_bytes!(concat!("../../../", $path))
    };
}

const LIMITS: &str = include_str!("../../../configs/limits.json");
const TOLERANCES: &str = include_str!("../../../configs/parity_tolerances.json");
const WORKLOAD: &str = include_str!("../../../tests/fixtures/compute/dispatch_workload.json");

type Outcome = Result<String, JsValue>;

fn thrown(result: Checked<String>) -> Outcome {
    result.map_err(|reason| wasm_bindgen::JsError::new(&reason).into())
}

fn photos() -> Checked<Vec<Vec<u8>>> {
    let files: [&[u8]; 7] = [
        file!("tests/fixtures/measured/small-scene/photos/view-0.png"),
        file!("tests/fixtures/measured/small-scene/photos/view-1.png"),
        file!("tests/fixtures/measured/small-scene/photos/view-2.png"),
        file!("tests/fixtures/measured/small-scene/photos/view-3.png"),
        file!("tests/fixtures/measured/small-scene/photos/view-4.png"),
        file!("tests/fixtures/measured/small-scene/photos/view-5.png"),
        file!("tests/fixtures/measured/small-scene/photos/view-6.png"),
    ];
    decode(&files.map(<[u8]>::to_vec))
}

/// The backend on the engine's adapter. Where there is none, the reason, which is a failure if the plan requires one.
async fn portable(required: bool) -> Checked<Result<PortableBackend, String>> {
    let limits = Limits::parse(LIMITS).map_err(|error| error.to_string())?;
    let bytes = |name: &str| {
        limits
            .scalar(name, "bytes")
            .map(|bytes| bytes as u64)
            .map_err(|error| error.to_string())
    };
    let mut settings = Settings::new(bytes("tile_min")?);
    // The bound of mobile browsers costs a desktop's nothing here, since no tile of these checks comes near it.
    settings.chunk_max = Some(bytes("mobile_chunk_max")?);
    match PortableBackend::new(settings, Meter::new()).await {
        Ok(backend) => {
            ensure(backend.interface() == "webgpu", || {
                format!("{} is no WebGPU", backend.interface())
            })?;
            Ok(Ok(backend))
        }
        Err(BackendError::Unavailable(reason)) if !required => {
            Ok(Err(format!("no adapter: {reason}")))
        }
        Err(error) => Err(error.to_string()),
    }
}

fn beside_the_cpu(backend: PortableBackend) -> Dispatcher {
    let dispatcher = on_cpu();
    dispatcher.add(Rc::new(backend), &Permission::All);
    dispatcher
}

async fn built(dispatcher: &Dispatcher) -> Checked<Built> {
    build(&photos()?, dispatcher, &Counter::new()).await
}

/// The run of the small scene computes every matching and depth kernel on WebGPU, unless `required` is false and the engine exposes no adapter.
#[wasm_bindgen]
pub async fn matching_on_gpu(required: bool) -> Outcome {
    let run = async || {
        let backend = match portable(required).await? {
            Ok(backend) => backend,
            Err(reason) => return Ok(reason),
        };
        let device = format!("{:?}", backend.device());
        let built = built(&beside_the_cpu(backend)).await?;
        ran_on(&built.ran, WGPU)?;
        Ok(format!("{:?} on {device}", built.ran))
    };
    thrown(run().await)
}

/// Both kernels on the processor agree with the reference that was computed without them. Returns the instructions that this module uses.
#[wasm_bindgen]
pub async fn cpu_cross_isa() -> Outcome {
    let run = async || {
        let reference = |kernel: &str| match kernel {
            "nearest-fp32" => {
                Ok(file!("tests/fixtures/compute/external_reference/nearest-fp32.f32").to_vec())
            }
            "plane-cost-fp32" => {
                Ok(file!("tests/fixtures/compute/external_reference/plane-cost-fp32.f32").to_vec())
            }
            _ => Err(format!("no reference for {kernel}")),
        };
        let backend = CpuBackend::new();
        let tolerance = kernels::tolerance(TOLERANCES)?;
        kernels::compare(
            &backend,
            &kernels::workload(WORKLOAD)?,
            tolerance,
            &reference,
        )
        .await?;
        Ok(format!("{:?}", backend.path()))
    };
    thrown(run().await)
}

/// The small scene agrees with upstream's result, on WebGPU where the engine exposes an adapter and else on the processor.
#[wasm_bindgen]
pub async fn small_scene(required: bool) -> Outcome {
    let run = async || {
        let (dispatcher, id) = match portable(required).await? {
            Ok(backend) => (beside_the_cpu(backend), WGPU.to_owned()),
            Err(_) => (on_cpu(), CpuBackend::new().info().id),
        };
        let built = built(&dispatcher).await?;
        ran_on(&built.ran, &id)?;
        let files = Files {
            reference: file!("tests/fixtures/measured/small-scene/reference.json").to_vec(),
            cloud: file!("tests/fixtures/measured/small-scene/cloud.ply").to_vec(),
            mesh: file!("tests/fixtures/measured/small-scene/mesh.ply").to_vec(),
        };
        compare(
            &built.outcome(),
            &files.parse()?,
            &Tolerances::read(TOLERANCES)?,
        )?;
        Ok(format!(
            "matching and depth estimation ran on {:?}",
            built.ran
        ))
    };
    thrown(run().await)
}
