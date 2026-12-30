//! The application on a native host: the desktop and mobile shells embed it, and only show what it gives.
//!
//! A heavy stage runs in a helper process, which is the embedding program started again. The program hands its arguments to [`helper`] first of all.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use application::request::{Options, Photo, Store, request};
use application::{LIMITS, ModelHost, Parts, workshop};
use artefact_store::store::Destination;
use compute_backend::cpu::CpuBackend;
use core_contracts::LocalFuture;
use core_contracts::artefact::{ContentAddress, decode};
use core_contracts::limits::Limits;
use core_contracts::names::{JobState, StageKind};
use core_contracts::schema::Export;
use core_contracts::stage::StageOutput;
use ingestion_calibration::support::QualifiedSensors;
use manifold_adapter::Manifold;
use orchestrator::compute::Clock;
use orchestrator::host::{Host, Isolation};
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::Workshop;
use stage_runtime::native::host::{NativeHost, Setup};
use stage_runtime::native::memory::HostMemory;
use stage_runtime::native::{Parts as HostParts, Unrecorded, helper as process};
use store_native::delivery::UserFolder;
use store_native::locks::FileLocks;
use store_native::storage::{Folders, NativeStorage};

/// The first argument of a helper process.
pub const HELPER: &str = "--stage-helper";
/// The work per second that a run assumes until its first tile is finished.
const THROUGHPUT: f64 = 1e8;

struct Started(Instant);

impl Clock for Started {
    fn milliseconds(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

/// Where an installation keeps its files and libraries.
#[derive(Clone, Debug)]
pub struct Places {
    /// The application's own folder, which the system does not purge.
    pub data: PathBuf,
    /// The folder of the libraries that the application packages, the exact kernel among them.
    pub libraries: PathBuf,
}

fn composed(places: &Places, boundary: &str) -> Result<Workshop, String> {
    workshop(Parts {
        host: ModelHost::new(
            &[Rc::new(CpuBackend::new())],
            Rc::new(Started(Instant::now())),
            THROUGHPUT,
        ),
        solids: Rc::new(Manifold),
        exact: exact_slot::kernel(&places.libraries, boundary),
        // No record of the support matrix is approved, so no sensor is qualified.
        sensors: QualifiedSensors::default(),
    })
}

fn limits() -> Result<Limits, String> {
    Limits::parse(LIMITS).map_err(|error| error.to_string())
}

fn chunk() -> Result<usize, String> {
    let bytes = limits()?.scalar("store_chunk_max", "bytes");
    Ok(bytes.map_err(|error| error.to_string())? as usize)
}

fn host_parts(places: &Places, boundary: &str, held: Arc<AtomicU64>) -> HostParts {
    let workshop = composed(places, boundary)
        .unwrap_or_else(|reason| unreachable!("the build composes: {reason}"));
    HostParts {
        storage: NativeStorage::new(Folders {
            durable: places.data.join("durable"),
            purgeable: places.data.join("purgeable"),
            user_visible: false,
        }),
        workshop,
        memory: Rc::new(HostMemory::new(held)),
    }
}

/// Where the arguments are those of a helper process, runs the one stage that they ask for and tells how it ended. Otherwise gives `None`, and the program is the application.
#[must_use]
pub fn helper(arguments: &[String]) -> Option<Result<(), String>> {
    let [first, data, libraries, lock] = arguments else {
        return None;
    };
    if first != HELPER {
        return None;
    }
    let places = Places {
        data: data.into(),
        libraries: libraries.into(),
    };
    let locks = FileLocks::new(places.data.join("locks"));
    Some(chunk().and_then(|chunk| {
        process::run(&locks, lock, chunk, |held| {
            host_parts(&places, "helper-process", held)
        })
    }))
}

struct Inputs<'a>(&'a Application);

impl Store for Inputs<'_> {
    fn put<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<ContentAddress, String>> {
        Box::pin(async move {
            let added = self.0.orchestrator.add_input(&self.0.job, bytes).await;
            added.map_err(|error| error.to_string())
        })
    }
}

/// What a job holds, for a shell to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The state.
    pub state: JobState,
    /// The stages that have ended.
    pub ended: Vec<StageKind>,
    /// Why the job went no further, where it says.
    pub diagnostic: Option<String>,
}

/// An application that owns one job.
pub struct Application {
    orchestrator: Orchestrator,
    job: Box<OwnedJob>,
}

impl Application {
    /// Opens the job of this name, and creates it where the store does not know it.
    ///
    /// # Errors
    /// Returns why the host, the store, or the job could not be opened, or that another instance owns the job.
    pub fn open(places: &Places, job: &str) -> Result<Self, String> {
        for name in ["durable", "purgeable", "locks"] {
            std::fs::create_dir_all(places.data.join(name)).map_err(|error| error.to_string())?;
        }
        let limits_of = limits()?;
        let chunk = chunk()?;
        let own = places.clone();
        let host = NativeHost::new(Setup {
            build: Arc::new(move |held| host_parts(&own, "application", held)),
            helper: std::env::current_exe().map_err(|error| error.to_string())?,
            helper_arguments: vec![
                HELPER.to_owned(),
                places.data.display().to_string(),
                places.libraries.display().to_string(),
            ],
            locks: places.data.join("locks"),
            locks_work: true,
            isolation: Isolation::Boundary,
            decoder_isolation: Isolation::Boundary,
            chunk_max: chunk,
            tick: Duration::from_millis(100),
            cancel_interval: Duration::from_secs(5),
            exit_limit: Duration::from_secs(60),
            recorder: Arc::new(Unrecorded),
        })?;
        let host: Rc<dyn Host> = Rc::new(host);
        let stages = composed(places, "application")?.stages;
        let time = TimeLimits::read(&limits_of).map_err(|error| error.to_string())?;
        // What one heavy stage may hold, which the governor of each stage lowers to what its host has free.
        let budget = 4 << 30;
        let name = job.parse().map_err(|_| format!("{job} names no job"))?;
        pollster::block_on(async {
            let opened = Orchestrator::open(host, stages, Vec::new(), time, budget, chunk);
            let orchestrator = opened.await.map_err(|error| error.to_string())?;
            let opened = orchestrator.open_job(name, false).await;
            let Opened::Owned(job) = opened.map_err(|error| error.to_string())? else {
                return Err("another instance owns the job".to_owned());
            };
            Ok(Self { orchestrator, job })
        })
    }

    /// Stores the photographs, starts the job, and runs it as far as it goes.
    ///
    /// # Errors
    /// Returns why an input could not be stored or the job not be started or run.
    pub fn submit(&self, photos: &[Photo], options: &Options) -> Result<Status, String> {
        pollster::block_on(async {
            let request = request(&Inputs(self), photos, options).await?;
            let started = self.orchestrator.start(&self.job, request).await;
            started.map_err(|error| error.to_string())?;
            let ran = self.orchestrator.run(&self.job).await;
            ran.map_err(|error| error.to_string())?;
            Ok(self.status())
        })
    }

    /// How the job stands.
    #[must_use]
    pub fn status(&self) -> Status {
        let manifest = self.job.manifest();
        Status {
            state: manifest.state,
            ended: manifest.stages.keys().copied().collect(),
            diagnostic: manifest.diagnostic.map(|diagnostic| diagnostic.reason),
        }
    }

    /// Writes the finished export to `file`, and its sidecar beside it.
    ///
    /// # Errors
    /// Returns why there is no finished export or it could not be written.
    pub fn export_to(&self, file: &Path) -> Result<(), String> {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("the destination names no file")?;
        let folder = file.parent().ok_or("the destination has no folder")?;
        let sidecar = format!("{name}.provenance.json");
        let chosen = UserFolder::new(folder.to_owned());
        let destination = Destination::Folder(&chosen);
        let delivered = self
            .orchestrator
            .deliver(&self.job, name, &sidecar, destination);
        pollster::block_on(delivered).map_err(|error| error.to_string())?;
        Ok(())
    }

    /// The record of the finished export.
    ///
    /// # Errors
    /// Returns that there is none or why it cannot be read.
    pub fn export_record(&self) -> Result<Export, String> {
        let manifest = self.job.manifest();
        let record = manifest.stages.get(&StageKind::Export);
        let Some(StageOutput::Export(output)) = record.map(|record| &record.output) else {
            return Err("the job has no finished export".to_owned());
        };
        let listed = &manifest.artefacts[&output.export.address()];
        let bytes = pollster::block_on(self.orchestrator.store().read(listed));
        decode(&bytes.map_err(|error| error.to_string())?).map_err(|error| error.to_string())
    }
}
