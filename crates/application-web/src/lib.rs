//! The application in a browser (`A-032`). The orchestrator runs in a dedicated worker, which starts one worker for each stage (`A-058`). The page only hands the user's choices to this module and shows what comes back (`A-025`).
//!
//! A stage's worker and the orchestrator's both load the module of `manifold-3d` and hand it in, since a stage of solids calls it.
#![cfg(target_family = "wasm")]

use std::rc::Rc;

use application::request::{Options, Photo};
use application::session::{Session, Status};
use application::weights::{Catalogue, registry};
use application::{LIMITS, ModelHost, Parts};
use artefact_store::probe::Unwatched;
use brep_web::Bridge;
use compute_backend::cpu::CpuBackend;
use compute_backend::model::StoredModels;
use core_contracts::LocalFuture;
use core_contracts::component::ComputeBackend;
use core_contracts::limits::Limits;
use fetch_web::WebRegistry;
use ingestion_calibration::support::QualifiedSensors;
use js_sys::{Array, Function, Uint8Array};
use manifold_adapter::Manifold;
use orchestrator::bundle::{Sink, Source};
use orchestrator::compute::Clock;
use orchestrator::governor::Bounds;
use orchestrator::host::Host;
#[cfg(feature = "fault-injection")]
use orchestrator::registry::{Body, DownloadError};
use orchestrator::registry::{DownloadLimits, Registry};
use orchestrator::supervisor::Orchestrator;
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::{Memory, Workshop};
use probe_web::HostSigns;
use stage_runtime::web::host::{Setup, WebHost};
use stage_runtime::web::memory::WebMemory;
use stage_runtime::web::{Parts as HostParts, Recorder, boundary};
use store_web::digest::WebDigest;
use store_web::storage::WebStorage;
use wasm_bindgen::prelude::*;

/// The work per second that a run assumes until its first tile is finished.
const THROUGHPUT: f64 = 2e7;

/// Hands each line about a boundary to a function of the script.
struct Log(Function);

impl Recorder for Log {
    fn note<'a>(&'a self, line: &'a str) -> LocalFuture<'a, ()> {
        // The job must go on where nobody can take a line about it.
        drop(self.0.call1(&JsValue::NULL, &JsValue::from(line)));
        Box::pin(std::future::ready(()))
    }
}

struct Now;

impl Clock for Now {
    fn milliseconds(&self) -> f64 {
        js_sys::Date::now()
    }
}

fn text(error: impl std::fmt::Display) -> JsValue {
    JsValue::from(error.to_string())
}

/// The faults that the test asks for, of which there are none without its text.
#[cfg(feature = "fault-injection")]
fn trial() -> Result<application::trial::Trial, String> {
    let text = js_sys::Reflect::get(&js_sys::global(), &JsValue::from("trial"));
    match text.ok().and_then(|text| text.as_string()) {
        Some(text) => application::trial::Trial::read(&text),
        None => Ok(Default::default()),
    }
}

fn composed(manifold: JsValue, exact: Function) -> Result<Workshop, String> {
    let backends: Vec<Rc<dyn ComputeBackend>> = vec![Rc::new(CpuBackend::new())];
    #[cfg(feature = "fault-injection")]
    let trial = trial()?;
    #[cfg(feature = "fault-injection")]
    let (backends, compose) = (trial.backends(backends), |parts| trial.workshop(parts));
    #[cfg(not(feature = "fault-injection"))]
    let compose = application::workshop;
    compose(Parts {
        host: ModelHost::new(&backends, Rc::new(Now), THROUGHPUT),
        solids: Rc::new(Manifold::new(manifold)),
        exact: Rc::new(Bridge::new(exact)),
        weights: Rc::new(StoredModels),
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
        let memory: Rc<dyn Memory> = Rc::new(WebMemory);
        #[cfg(feature = "fault-injection")]
        let memory = trial()?.memory(memory);
        Ok(HostParts {
            storage: storage.map_err(|error| error.to_string())?,
            workshop: composed(manifold, exact)?,
            memory,
        })
    };
    boundary::run(build, digest, chunk(&limits)?)
        .await
        .map_err(JsValue::from)
}

/// The registry of weights that the build names.
fn published() -> Result<WebRegistry, JsValue> {
    let base = registry()?.ok_or_else(|| text("no registry of weights is published yet"))?;
    let limits = Limits::parse(LIMITS).map_err(text)?;
    let limits = DownloadLimits::read(&limits).map_err(text)?;
    Ok(WebRegistry { base, limits })
}

/// The application, which runs in the orchestrator's worker.
#[wasm_bindgen]
pub struct Application {
    session: Session,
    host: Rc<WebHost>,
    /// The registry of the stand-in weights, where the trial names them.
    #[cfg(feature = "fault-injection")]
    requests: Option<application::trial::TrialRegistry>,
}

/// Opens the application. `script` is the address of the module that starts a stage's worker, `log` takes each line about the workers that it starts, and `touch_points` is what the page reads of `navigator.maxTouchPoints`, which no worker has. `slots` and `anchor` are the two files of the bundle that say what weights it ships.
///
/// # Errors
/// Returns why the browser gives no storage or workers.
#[wasm_bindgen]
#[allow(unsafe_code)]
pub async fn open(
    script: String,
    manifold: JsValue,
    exact: Function,
    log: Function,
    touch_points: u32,
    slots: String,
    anchor: String,
) -> Result<Application, JsValue> {
    let limits = Limits::parse(LIMITS).map_err(text)?;
    let storage = WebStorage::open(None).await.map_err(text)?;
    let time = TimeLimits::read(&limits).map_err(text)?;
    #[cfg(feature = "fault-injection")]
    let requested = log.clone();
    let host = WebHost::new(Setup {
        script,
        storage,
        digest: Rc::new(WebDigest::watched(Rc::new(Unwatched))),
        locks_work: true,
        tick: u32::try_from(time.tick).unwrap_or(u32::MAX),
        recorder: Rc::new(Log(log)),
    });
    let host = Rc::new(host.await?);
    let stages = composed(manifold, exact)?.stages;
    let catalogue = Catalogue::read(&slots, &anchor)?;
    #[cfg(feature = "fault-injection")]
    let (catalogue, requests) = {
        let trial = trial()?;
        let note = move |line: &str| drop(requested.call1(&JsValue::NULL, &JsValue::from(line)));
        (trial.catalogue(catalogue)?, trial.registry(Rc::new(note)))
    };
    // A browser tells no free memory, so each kind of host has its bound (`A-003`).
    let bounds = Bounds::read(&limits).map_err(text)?;
    let mobile = HostSigns::read(touch_points).is_mobile();
    let budget = bounds.budgets(None, None, mobile).memory;
    let shared = Rc::clone(&host) as Rc<dyn Host>;
    let opened = Orchestrator::open(
        shared,
        stages,
        catalogue.anchors(),
        time,
        budget,
        chunk(&limits)?,
    );
    let orchestrator = opened.await.map_err(text)?;
    let session = Session::open(orchestrator, "web", catalogue, Box::new(move || budget)).await?;
    Ok(Application {
        session,
        host,
        #[cfg(feature = "fault-injection")]
        requests,
    })
}

/// The parts of a file in the memory of the browser, which a blob takes as they are.
struct Pieces(Array);

impl Sink for Pieces {
    fn write<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), String>> {
        self.0.push(&Uint8Array::from(bytes));
        Box::pin(std::future::ready(Ok(())))
    }
}

/// A file that the page has read.
struct Bytes {
    file: Vec<u8>,
    read: usize,
}

impl Source for Bytes {
    fn read(&mut self, length: usize) -> LocalFuture<'_, Result<Vec<u8>, String>> {
        let end = self.read.checked_add(length);
        let part = end.and_then(|end| self.file.get(self.read..end));
        let part = part.map(<[u8]>::to_vec);
        self.read += part.as_ref().map_or(0, Vec::len);
        Box::pin(std::future::ready(
            part.ok_or_else(|| "the file is cut short".to_owned()),
        ))
    }

    fn at_end(&mut self) -> LocalFuture<'_, Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.read == self.file.len())))
    }
}

/// A registry that the application keeps.
#[cfg(feature = "fault-injection")]
struct Borrowed<'a>(&'a application::trial::TrialRegistry);

#[cfg(feature = "fault-injection")]
impl Registry for Borrowed<'_> {
    fn open<'a>(
        &'a self,
        weight: &'a str,
    ) -> LocalFuture<'a, Result<Box<dyn Body + 'a>, DownloadError>> {
        self.0.open(weight)
    }
}

fn shown(status: &Status) -> Result<String, JsValue> {
    serde_json::to_string(status).map_err(text)
}

impl Application {
    /// The registry that weights are fetched from.
    fn registry(&self) -> Result<Box<dyn Registry + '_>, JsValue> {
        #[cfg(feature = "fault-injection")]
        if let Some(requests) = &self.requests {
            return Ok(Box::new(Borrowed(requests)));
        }
        Ok(Box::new(published()?))
    }

    /// Waits for a call that runs the job, and gives the status as JSON. A request to stop that comes too late for it must not stop the next one.
    async fn ran(
        &self,
        call: impl Future<Output = Result<Status, String>>,
    ) -> Result<String, JsValue> {
        let ended = call.await;
        self.host.forget_cancel();
        shown(&ended?)
    }
}

#[wasm_bindgen]
#[allow(unsafe_code)]
impl Application {
    /// Runs a job over the photographs, whose bytes `files` holds in the order of `names`, with the choices in JSON, and gives its status as JSON.
    ///
    /// # Errors
    /// Returns why the job could not be run.
    pub async fn submit(
        &self,
        names: Vec<String>,
        files: Array,
        choices: String,
    ) -> Result<String, JsValue> {
        let photos: Vec<Photo> = names
            .into_iter()
            .zip(files.iter())
            .map(|(name, file)| Photo {
                name,
                file: Uint8Array::new(&file).to_vec(),
                frame: None,
            })
            .collect();
        let options = Options::read(&choices)?;
        self.ran(self.session.submit(&photos, &options)).await
    }

    /// The neural components for one photograph that this device can hold, in JSON.
    ///
    /// # Errors
    /// Returns the store's refusal to look.
    pub async fn components(&self) -> Result<String, JsValue> {
        serde_json::to_string(&self.session.components().await?).map_err(text)
    }

    /// Fetches the weights of a component from the registry that the build names, because the user asked for it.
    ///
    /// # Errors
    /// Returns that no registry is published, or why a weight was not stored.
    pub async fn download(&self, id: String) -> Result<(), JsValue> {
        Ok(self.session.download(&*self.registry()?, &id).await?)
    }

    /// Fetches one weight whose download failed, because the user asked for it.
    ///
    /// # Errors
    /// As [`Application::download`].
    pub async fn retry(&self, weight: String) -> Result<(), JsValue> {
        Ok(self.session.retry(&*self.registry()?, &weight).await?)
    }

    /// Asks the running job to stop, whose own call then gives how it stands.
    pub fn cancel(&self) {
        self.host.remote().cancel();
    }

    /// A picture of the solid as a BMP file, from the front, the side, or above, by its number from 0.
    ///
    /// # Errors
    /// Returns that the job has no solid yet or that there is no such view.
    pub async fn object(&self, view: usize) -> Result<Vec<u8>, JsValue> {
        Ok(self.session.object(view).await?)
    }

    /// Sets the scale by a length in millimetres between two places of a picture, given as `x, y, x, y`, and gives the job's status as JSON.
    ///
    /// # Errors
    /// Returns that a place is not on the object, or why the job could not go on.
    pub async fn measure(
        &self,
        view: usize,
        places: Vec<f64>,
        millimetres: f64,
    ) -> Result<String, JsValue> {
        let [a, b, c, d] = places.as_slice() else {
            return Err(JsValue::from("a length has two ends"));
        };
        let places = [[*a, *b], [*c, *d]];
        self.ran(self.session.measure(view, places, millimetres))
            .await
    }

    /// Does what the user chose about a job that has stopped, and gives its status as JSON.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it failed.
    pub async fn take(&self, action: String) -> Result<String, JsValue> {
        self.ran(self.session.take(&action)).await
    }

    /// The status as JSON of the job that an earlier visit left, or `null` where there is none.
    ///
    /// # Errors
    /// Returns why what it holds cannot be read.
    pub async fn standing(&self) -> Result<String, JsValue> {
        serde_json::to_string(&self.session.standing().await?).map_err(text)
    }

    /// The parts, in order, of the file that one of the job's ways gives.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it cannot be read.
    pub async fn save(&self, action: String) -> Result<Array, JsValue> {
        let mut parts = Pieces(Array::new());
        self.session.save(&action, &mut parts).await?;
        Ok(parts.0)
    }

    /// Takes a job that another device saved, and gives its status as JSON.
    ///
    /// # Errors
    /// Returns why the file is refused.
    pub async fn bring(&self, file: Vec<u8>) -> Result<String, JsValue> {
        let mut source = Bytes { file, read: 0 };
        shown(&self.session.bring(&mut source).await?)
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
