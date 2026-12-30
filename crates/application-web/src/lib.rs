//! The application in a browser (`A-032`). The orchestrator runs in a dedicated worker, which starts one worker for each stage (`A-058`). The page only hands the user's choices to this module and shows what comes back (`A-025`).
//!
//! A stage's worker and the orchestrator's both load the module of `manifold-3d` and hand it in, since a stage of solids calls it.
#![cfg(target_family = "wasm")]

use std::rc::Rc;

use application::request::{Options, Photo};
use application::session::{Session, Status};
use application::{LIMITS, ModelHost, Parts, workshop};
use artefact_store::probe::Unwatched;
use brep_web::Bridge;
use compute_backend::cpu::CpuBackend;
use core_contracts::limits::Limits;
use core_contracts::names::{ExportFormat, JobMode};
use ingestion_calibration::support::QualifiedSensors;
use js_sys::{Array, Function, Uint8Array};
use manifold_adapter::Manifold;
use orchestrator::compute::Clock;
use orchestrator::supervisor::Orchestrator;
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::Workshop;
use stage_runtime::web::host::{Setup, WebHost};
use stage_runtime::web::memory::WebMemory;
use stage_runtime::web::{Parts as HostParts, Unrecorded, boundary};
use store_web::digest::WebDigest;
use store_web::storage::WebStorage;
use wasm_bindgen::prelude::*;

/// The work per second that a run assumes until its first tile is finished.
const THROUGHPUT: f64 = 2e7;
/// What one heavy stage may hold, which the governor of each stage lowers to what its browser gives.
const BUDGET: u64 = 1 << 30;

struct Now;

impl Clock for Now {
    fn milliseconds(&self) -> f64 {
        js_sys::Date::now()
    }
}

fn text(error: impl std::fmt::Display) -> JsValue {
    JsValue::from(error.to_string())
}

fn composed(manifold: JsValue, exact: Function) -> Result<Workshop, String> {
    workshop(Parts {
        host: ModelHost::new(&[Rc::new(CpuBackend::new())], Rc::new(Now), THROUGHPUT),
        solids: Rc::new(Manifold::new(manifold)),
        exact: Rc::new(Bridge::new(exact)),
        // No record of the support matrix is approved, so no sensor is qualified.
        sensors: QualifiedSensors::default(),
    })
}

fn chunk(limits: &Limits) -> Result<usize, JsValue> {
    let bytes = limits.scalar("store_chunk_max", "bytes").map_err(text)?;
    Ok(bytes as usize)
}

/// Runs one stage in this worker, which the application then ends. `manifold` is the instantiated module of `manifold-3d`, and `exact` loads the bridge of the exact kernel.
///
/// # Errors
/// Returns why the worker could not start.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn boundary_main(manifold: JsValue, exact: Function) -> Result<(), JsValue> {
    let limits = Limits::parse(LIMITS).map_err(text)?;
    let digest = Rc::new(WebDigest::watched(Rc::new(Unwatched)));
    let build = async |_: &orchestrator::host::Assignment| {
        let storage = WebStorage::open(None).await;
        Ok(HostParts {
            storage: storage.map_err(|error| error.to_string())?,
            workshop: composed(manifold, exact)?,
            memory: Rc::new(WebMemory),
        })
    };
    boundary::run(build, digest, chunk(&limits)?)
        .await
        .map_err(JsValue::from)
}

/// The application, which runs in the orchestrator's worker.
#[wasm_bindgen]
pub struct Application {
    session: Session,
}

/// Opens the application. `script` is the address of the module that starts a stage's worker.
///
/// # Errors
/// Returns why the browser gives no storage or workers.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn open(
    script: String,
    manifold: JsValue,
    exact: Function,
) -> Result<Application, JsValue> {
    let limits = Limits::parse(LIMITS).map_err(text)?;
    let storage = WebStorage::open(None).await.map_err(text)?;
    let time = TimeLimits::read(&limits).map_err(text)?;
    let host = WebHost::new(Setup {
        script,
        storage,
        digest: Rc::new(WebDigest::watched(Rc::new(Unwatched))),
        locks_work: true,
        tick: u32::try_from(time.tick).unwrap_or(u32::MAX),
        recorder: Rc::new(Unrecorded),
    });
    let host = Rc::new(host.await?);
    let stages = composed(manifold, exact)?.stages;
    let opened = Orchestrator::open(host, stages, Vec::new(), time, BUDGET, chunk(&limits)?);
    let orchestrator = opened.await.map_err(text)?;
    let session = Session::open(orchestrator, "web").await?;
    Ok(Application { session })
}

fn named<T: Copy>(all: &[T], name: &str, of: fn(T) -> &'static str) -> Result<T, JsValue> {
    let found = all.iter().copied().find(|value| of(*value) == name);
    found.ok_or_else(|| text(format!("{name} is not known")))
}

fn shown(status: &Status) -> Result<String, JsValue> {
    serde_json::to_string(status).map_err(text)
}

#[wasm_bindgen]
#[allow(unsafe_code)]
impl Application {
    /// Runs a job over the photographs, whose bytes `files` holds in the order of `names`, and gives its status as JSON.
    ///
    /// # Errors
    /// Returns why the job could not be run.
    pub async fn submit(
        &self,
        names: Vec<String>,
        files: Array,
        mode: String,
        format: String,
        depth: Option<f64>,
    ) -> Result<String, JsValue> {
        let photos: Vec<Photo> = names
            .into_iter()
            .zip(files.iter())
            .map(|(name, file)| Photo {
                name,
                file: Uint8Array::new(&file).to_vec(),
            })
            .collect();
        let options = Options {
            mode: Some(named(JobMode::ALL, &mode, JobMode::name)?),
            route: None,
            format: named(ExportFormat::ALL, &format, ExportFormat::name)?,
            extrusion_depth: depth,
        };
        shown(&self.session.submit(&photos, &options).await?)
    }

    /// The bytes of the finished export.
    ///
    /// # Errors
    /// Returns that there is none or why it cannot be read.
    pub async fn export_file(&self) -> Result<Uint8Array, JsValue> {
        let record = self.session.export_record().await?;
        let bytes = self.session.read(record.file).await?;
        Ok(Uint8Array::from(bytes.as_slice()))
    }
}
