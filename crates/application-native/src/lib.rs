//! The application on a native host: the desktop and mobile shells embed it, and only show what it gives.
//!
//! A heavy stage runs in a helper process, which is the embedding program started again. The program hands its arguments to [`helper`] first of all.

use std::cell::Cell;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use application::preview::preview;
use application::request::{Options, Photo};
use application::session::Session;
use application::weights::{Catalogue, Offered, registry};
use application::{LIMITS, ModelHost, Parts};
use artefact_store::delivery::Destination;
use compute_backend::cpu::CpuBackend;
use compute_backend::model::StoredModels;
use core_contracts::LocalFuture;
use core_contracts::component::ComputeBackend;
use core_contracts::limits::Limits;
use fetch_native::NativeRegistry;
use ingestion_calibration::sensor_frames::read;
pub use ingestion_calibration::sensor_frames::{Interface, RawFrame};
use ingestion_calibration::support::QualifiedSensors;
use manifold_adapter::Manifold;
use orchestrator::bundle::{Sink, Source};
use orchestrator::compute::Clock;
use orchestrator::governor::{Bounds, MemoryTelemetry};
use orchestrator::host::{Host, Isolation};
use orchestrator::registry::{DownloadLimits, Registry};
use orchestrator::supervisor::Orchestrator;
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::{Memory, Workshop};
pub use stage_runtime::native::host::Remote;
use stage_runtime::native::host::{NativeHost, Setup};
use stage_runtime::native::memory::HostMemory;
pub use stage_runtime::native::meter::Exchange;
use stage_runtime::native::{Parts as HostParts, Recorder, helper as process};
use store_native::delivery::UserFolder;
use store_native::locks::FileLocks;
use store_native::storage::{Folders, NativeStorage};

/// The first argument of a helper process.
pub const HELPER: &str = "--stage-helper";
/// The work per second that a run assumes until its first tile is finished.
const THROUGHPUT: f64 = 1e8;

/// The log of the boundaries that the application started, in `log.txt` beside its data. It holds what ran since the application was opened, and names stages, tiers, and backends, but nothing of the user's.
struct Log(Mutex<File>);

impl Log {
    fn begin(data: &Path) -> Result<Self, String> {
        let file = data.join("log.txt");
        let begun = File::create(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        Ok(Self(Mutex::new(begun)))
    }
}

impl Recorder for Log {
    fn note(&self, line: &str) {
        let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // The job must go on where the disk has no room for a line about it.
        drop(writeln!(file, "{line}"));
    }
}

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
    /// The folder of `slots.json` and `anchor.json`, which say what weights the build ships. Without one it ships none.
    pub weights: Option<PathBuf>,
    /// The program that is started for each heavy stage, which hands its arguments to [`helper`]. Without one the stages run in threads, as they must where the system lets no application start a process (`A-133`).
    pub program: Option<PathBuf>,
}

/// The faults that the test asks for, of which there are none without its file.
#[cfg(feature = "fault-injection")]
fn trial(places: &Places) -> Result<application::trial::Trial, String> {
    let file = places.data.join("trial.json");
    match std::fs::read_to_string(&file) {
        Ok(text) => application::trial::Trial::read(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

fn composed(places: &Places, boundary: &str) -> Result<Workshop, String> {
    let backends: Vec<Rc<dyn ComputeBackend>> = vec![Rc::new(CpuBackend::new())];
    #[cfg(feature = "fault-injection")]
    let trial = trial(places)?;
    #[cfg(feature = "fault-injection")]
    let (backends, compose) = (trial.backends(backends), |parts| trial.workshop(parts));
    #[cfg(not(feature = "fault-injection"))]
    let compose = application::workshop;
    compose(Parts {
        host: ModelHost::new(&backends, Rc::new(Started(Instant::now())), THROUGHPUT),
        solids: Rc::new(Manifold),
        exact: exact_slot::kernel(&places.libraries, boundary),
        weights: Rc::new(StoredModels),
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
    let memory: Rc<dyn Memory> = Rc::new(HostMemory::new(held));
    #[cfg(feature = "fault-injection")]
    let memory = trial(places)
        .unwrap_or_else(|reason| unreachable!("the test names its faults: {reason}"))
        .memory(memory);
    HostParts {
        storage: NativeStorage::new(Folders {
            durable: places.data.join("durable"),
            purgeable: places.data.join("purgeable"),
            user_visible: false,
        }),
        workshop,
        memory,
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
        weights: None,
        program: None,
    };
    let locks = FileLocks::new(places.data.join("locks"));
    Some(chunk().and_then(|chunk| {
        process::run(&locks, lock, chunk, |held| {
            host_parts(&places, "helper-process", held)
        })
    }))
}

pub use application::session::Status;

/// The registry of weights that the build names.
fn published() -> Result<NativeRegistry, String> {
    let base = registry()?.ok_or("no registry of weights is published yet")?;
    let limits = DownloadLimits::read(&limits()?).map_err(|error| error.to_string())?;
    Ok(NativeRegistry {
        base,
        limits,
        authorities: None,
    })
}

/// An application that owns one job.
pub struct Application {
    session: Session,
    host: Rc<NativeHost>,
    /// The free memory that the shell was last told, which only Android's tells.
    told: Rc<Cell<Option<u64>>>,
    /// Where the installation keeps its files, which a test build reads its faults from.
    #[cfg(feature = "fault-injection")]
    places: Places,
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
        let isolation = if places.program.is_some() {
            Isolation::Boundary
        } else {
            Isolation::Thread
        };
        let host = NativeHost::new(Setup {
            build: Arc::new(move |held| host_parts(&own, "application", held)),
            // The host starts no process where the stages run in threads.
            helper: places.program.clone().unwrap_or_default(),
            helper_arguments: vec![
                HELPER.to_owned(),
                places.data.display().to_string(),
                places.libraries.display().to_string(),
            ],
            locks: places.data.join("locks"),
            locks_work: true,
            isolation,
            decoder_isolation: isolation,
            chunk_max: chunk,
            tick: Duration::from_millis(100),
            cancel_interval: Duration::from_secs(5),
            exit_limit: Duration::from_secs(60),
            recorder: Arc::new(Log::begin(&places.data)?),
        })?;
        let host = Rc::new(host);
        let shared = Rc::clone(&host) as Rc<dyn Host>;
        let stages = composed(places, "application")?.stages;
        let catalogue = match &places.weights {
            Some(folder) => {
                let read = |name: &str| {
                    let file = folder.join(name);
                    std::fs::read_to_string(&file)
                        .map_err(|error| format!("{}: {error}", file.display()))
                };
                Catalogue::read(&read("slots.json")?, &read("anchor.json")?)?
            }
            None => Catalogue::default(),
        };
        #[cfg(feature = "fault-injection")]
        let catalogue = trial(places)?.catalogue(catalogue)?;
        let time = TimeLimits::read(&limits_of).map_err(|error| error.to_string())?;
        // What one heavy stage may hold follows from what the host has free before each run (`A-003`).
        let bounds = Bounds::read(&limits_of).map_err(|error| error.to_string())?;
        let told = Rc::new(Cell::new(None));
        let own = Rc::clone(&told);
        let telemetry = MemoryTelemetry::default();
        let budget = move || {
            let free = own.get().or_else(probe_native::free_memory);
            let mobile = cfg!(any(target_os = "android", target_os = "ios"));
            bounds.budgets(telemetry.read(free), None, mobile).memory
        };
        pollster::block_on(async {
            let opened =
                Orchestrator::open(shared, stages, catalogue.anchors(), time, budget(), chunk);
            let orchestrator = opened.await.map_err(|error| error.to_string())?;
            let session = Session::open(orchestrator, job, catalogue, Box::new(budget)).await?;
            Ok(Self {
                session,
                host,
                told,
                #[cfg(feature = "fault-injection")]
                places: places.clone(),
            })
        })
    }

    /// Keeps the free memory in bytes that the shell read, for a system that gives this figure only to its own interface.
    pub fn tell_free_memory(&self, bytes: u64) {
        self.told.set(Some(bytes));
    }

    /// Stores the photographs, starts the job, and runs it as far as it goes.
    ///
    /// # Errors
    /// Returns why an input could not be stored or the job not be started or run.
    pub fn submit(&self, photos: &[Photo], options: &Options) -> Result<Status, String> {
        self.ran(self.session.submit(photos, options))
    }

    /// Waits for a call that runs the job. A request to stop that comes too late for it must not stop the next one.
    fn ran<T>(&self, call: impl Future<Output = T>) -> T {
        let ended = pollster::block_on(call);
        self.host.forget_cancel();
        ended
    }

    /// What asks the running job to stop, from another thread than the one that runs it.
    #[must_use]
    pub fn remote(&self) -> Remote {
        self.host.remote()
    }

    /// The time that the exchange of artefacts between stages has taken since the application was opened (`A-039`, `A-059`).
    #[must_use]
    pub fn exchange(&self) -> Exchange {
        self.host.exchange()
    }

    /// Does what the user chose among the [`Status::ways`], and runs the job as far as it then goes.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it failed.
    pub fn take(&self, action: &str) -> Result<Status, String> {
        self.ran(self.session.take(action))
    }

    /// How the job stands that an earlier run left, or `None` where there is none.
    ///
    /// # Errors
    /// Returns why what it holds cannot be read.
    pub fn standing(&self) -> Result<Option<Status>, String> {
        pollster::block_on(self.session.standing())
    }

    /// Writes the file that one of the [`Status::ways`] gives.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it could not be written.
    pub fn save(&self, action: &str, file: &Path) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("{}: {error}", file.display());
        // Under another name until it is whole.
        let part = file.with_added_extension("part");
        let mut sink = FileSink(File::create(&part).map_err(failed)?);
        let saved = pollster::block_on(self.session.save(action, &mut sink));
        let saved = saved.and_then(|()| sink.0.sync_all().map_err(failed));
        drop(sink);
        match saved {
            Ok(()) => std::fs::rename(&part, file).map_err(failed),
            Err(reason) => {
                std::fs::remove_file(&part).map_err(failed)?;
                Err(reason)
            }
        }
    }

    /// Takes a job that another device saved in `file`.
    ///
    /// # Errors
    /// Returns why the file is refused.
    pub fn bring(&self, file: &Path) -> Result<Status, String> {
        let open = File::open(file).map_err(|error| format!("{}: {error}", file.display()))?;
        let mut source = FileSource(BufReader::new(open));
        pollster::block_on(self.session.bring(&mut source))
    }

    /// A picture of the solid as a BMP file, from the front, the side, or above, by its number from 0.
    ///
    /// # Errors
    /// Returns that the job has no solid yet or that there is no such view.
    pub fn object(&self, view: usize) -> Result<Vec<u8>, String> {
        pollster::block_on(self.session.object(view))
    }

    /// Sets the scale by a length in millimetres between two places of a picture, and runs the job on.
    ///
    /// # Errors
    /// Returns that a place is not on the object, or why the job could not go on.
    pub fn measure(
        &self,
        view: usize,
        places: [[f64; 2]; 2],
        millimetres: f64,
    ) -> Result<Status, String> {
        self.ran(self.session.measure(view, places, millimetres))
    }

    /// The neural components for one photograph that this device can hold.
    ///
    /// # Errors
    /// Returns the store's refusal to look.
    pub fn components(&self) -> Result<Vec<Offered>, String> {
        pollster::block_on(self.session.components())
    }

    /// Fetches the weights of a component from the registry that the build names, because the user asked for it.
    ///
    /// # Errors
    /// Returns that no registry is published, or why a weight was not stored.
    pub fn download(&self, id: &str) -> Result<(), String> {
        pollster::block_on(self.session.download(&*self.registry()?, id))
    }

    /// Fetches one weight whose download failed, because the user asked for it.
    ///
    /// # Errors
    /// As [`Application::download`].
    pub fn retry(&self, weight: &str) -> Result<(), String> {
        pollster::block_on(self.session.retry(&*self.registry()?, weight))
    }

    /// The registry that weights are fetched from.
    fn registry(&self) -> Result<Box<dyn Registry>, String> {
        #[cfg(feature = "fault-injection")]
        {
            let requests = self.places.data.join("requests.txt");
            let note = move |line: &str| {
                use std::fs::OpenOptions;
                let file = OpenOptions::new().create(true).append(true).open(&requests);
                // The test fails by the missing line where it cannot be written.
                drop(file.and_then(|mut file| writeln!(file, "{line}")));
            };
            if let Some(registry) = trial(&self.places)?.registry(Rc::new(note)) {
                return Ok(Box::new(registry));
            }
        }
        Ok(Box::new(published()?))
    }

    /// How the job stands.
    #[must_use]
    pub fn status(&self) -> Status {
        self.session.status()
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
        let (orchestrator, job) = (&self.session.orchestrator, self.session.job());
        let delivered = orchestrator.deliver(&job, name, &sidecar, destination);
        pollster::block_on(delivered)
            .map_err(|error| format!("nothing was saved in {}: {error}", folder.display()))?;
        Ok(())
    }
}

/// Writes what the job gives into a file.
struct FileSink(File);

impl Sink for FileSink {
    fn write<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), String>> {
        let written = self.0.write_all(bytes);
        Box::pin(std::future::ready(
            written.map_err(|error| error.to_string()),
        ))
    }
}

/// Reads a job from a file.
struct FileSource(BufReader<File>);

impl Source for FileSource {
    fn read(&mut self, length: usize) -> LocalFuture<'_, Result<Vec<u8>, String>> {
        let mut bytes = vec![0; length];
        let read = self.0.read_exact(&mut bytes);
        let read = read.map(|()| bytes).map_err(|error| error.to_string());
        Box::pin(std::future::ready(read))
    }

    fn at_end(&mut self) -> LocalFuture<'_, Result<bool, String>> {
        let rest = self.0.fill_buf().map(<[u8]>::is_empty);
        Box::pin(std::future::ready(rest.map_err(|error| error.to_string())))
    }
}

/// What a mobile shell calls through its bindings: the photographs one by one, then the job. Android lets an application start the programs that it packages, and iOS none (`A-133`).
pub struct Mobile {
    application: Application,
    remote: Remote,
    photos: std::cell::RefCell<Vec<Photo>>,
}

impl Mobile {
    /// Opens the application on the folders that the system gives it, with the `program` for its heavy stages where the system lets it start one. `weights` is the folder of `slots.json` and `anchor.json` that the shell installed, without which the build offers no neural component.
    ///
    /// # Errors
    /// Returns why it could not be opened.
    pub fn open(
        data: &str,
        libraries: &str,
        weights: Option<&str>,
        program: Option<&str>,
    ) -> Result<Self, String> {
        let places = Places {
            data: data.into(),
            libraries: libraries.into(),
            weights: weights.map(PathBuf::from),
            program: program.map(PathBuf::from),
        };
        let application = Application::open(&places, "mobile")?;
        Ok(Self {
            remote: application.remote(),
            application,
            photos: std::cell::RefCell::default(),
        })
    }

    /// As [`Application::tell_free_memory`].
    pub fn tell_free_memory(&self, bytes: u64) {
        self.application.tell_free_memory(bytes);
    }

    /// The neural components for one photograph that this device can hold, in JSON.
    ///
    /// # Errors
    /// Returns the store's refusal to look.
    pub fn components(&self) -> Result<String, String> {
        let offered = self.application.components()?;
        serde_json::to_string(&offered).map_err(|error| error.to_string())
    }

    /// As [`Application::download`].
    ///
    /// # Errors
    /// As [`Application::download`].
    pub fn download(&self, id: &str) -> Result<(), String> {
        self.application.download(id)
    }

    /// As [`Application::retry`].
    ///
    /// # Errors
    /// As [`Application::download`].
    pub fn retry(&self, weight: &str) -> Result<(), String> {
        self.application.retry(weight)
    }

    /// Takes a photograph for the next job.
    pub fn add_photo(&self, name: &str, file: &[u8]) {
        self.photos.borrow_mut().push(Photo {
            name: name.to_owned(),
            file: file.to_vec(),
            frame: None,
        });
    }

    /// Adds what the depth sensor gave with the photograph that was taken last (`A-038`).
    ///
    /// # Errors
    /// Returns that there is no photograph, or what is wrong with the frame.
    pub fn add_sensor_frame(&self, frame: RawFrame) -> Result<(), String> {
        read(&frame)?;
        let mut photos = self.photos.borrow_mut();
        let photo = photos.last_mut().ok_or("no photograph was taken")?;
        photo.frame = Some(frame);
        Ok(())
    }

    /// What the stages read of the frame that came with the photograph that was taken last, in JSON: the sensor's model, the depth in metres, and the camera (`A-038`).
    ///
    /// # Errors
    /// Returns that the photograph has no frame.
    pub fn sensor_view(&self) -> Result<String, String> {
        let photos = self.photos.borrow();
        let frame = photos.last().and_then(|photo| photo.frame.as_ref());
        let view = read(frame.ok_or("the photograph has no frame of a sensor")?)?;
        Ok(serde_json::json!({
            "sensor_model": view.sensor_model,
            "depth": view.depth,
            "depth_focal_px": view.depth_focal_px,
            "rotation": view.rotation,
            "translation": view.translation,
            "image_focal_px": view.image_focal_px,
            "principal_point": view.principal_point,
        })
        .to_string())
    }

    /// Writes a small copy of one of the photographs taken since the last job to `file`, for the user to mark.
    ///
    /// # Errors
    /// Returns that there is none of that number, or why it could not be read or written.
    pub fn preview(&self, number: usize, file: &str) -> Result<(), String> {
        let pixels_max = limits()?.scalar("image_pixels_max", "pixels");
        let pixels_max = pixels_max.map_err(|error| error.to_string())? as u64;
        let photos = self.photos.borrow();
        let photo = photos.get(number).ok_or("there is no such photograph")?;
        let copy = preview(&photo.file, pixels_max)?;
        std::fs::write(file, copy).map_err(|error| error.to_string())
    }

    /// Forgets the photographs taken since the last job.
    pub fn clear(&self) {
        self.photos.borrow_mut().clear();
    }

    /// Runs a job over the photographs taken so far, with the choices in JSON, and gives its [`Status`] in JSON. The photographs stay for the next job.
    ///
    /// # Errors
    /// Returns why the job could not be run.
    pub fn submit(&self, choices: &str) -> Result<String, String> {
        let options = Options::read(choices)?;
        let status = self.application.submit(&self.photos.borrow(), &options)?;
        serde_json::to_string(&status).map_err(|error| error.to_string())
    }

    /// Asks the running job to stop, and does not wait for it. The shell calls this from its own thread while another one waits for the job, and it touches nothing else that the job uses.
    pub fn cancel(&self) {
        self.remote.cancel();
    }

    /// Writes a picture of the solid to `file`, from the front, the side, or above, by its number from 0.
    ///
    /// # Errors
    /// Returns that the job has no solid yet, or why the file could not be written.
    pub fn object(&self, view: usize, file: &str) -> Result<(), String> {
        let picture = self.application.object(view)?;
        std::fs::write(file, picture).map_err(|error| error.to_string())
    }

    /// Sets the scale by a length in millimetres between two places of a picture, given as `x, y, x, y` in shares of its sides, and gives the job's [`Status`] in JSON.
    ///
    /// # Errors
    /// Returns that a place is not on the object, or why the job could not go on.
    pub fn measure(&self, view: usize, places: &[f64], millimetres: f64) -> Result<String, String> {
        let [a, b, c, d] = places else {
            return Err("a length has two ends".to_owned());
        };
        let places = [[*a, *b], [*c, *d]];
        let status = self.application.measure(view, places, millimetres)?;
        serde_json::to_string(&status).map_err(|error| error.to_string())
    }

    /// Does what the user chose about a job that has stopped, and gives its [`Status`] in JSON.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it failed.
    pub fn take(&self, action: &str) -> Result<String, String> {
        let status = self.application.take(action)?;
        serde_json::to_string(&status).map_err(|error| error.to_string())
    }

    /// The [`Status`] in JSON of the job that an earlier run left, or `null` where there is none.
    ///
    /// # Errors
    /// Returns why what it holds cannot be read.
    pub fn standing(&self) -> Result<String, String> {
        let status = self.application.standing()?;
        serde_json::to_string(&status).map_err(|error| error.to_string())
    }

    /// Writes the file that one of the job's ways gives.
    ///
    /// # Errors
    /// Returns that the job does not offer it, or why it could not be written.
    pub fn save(&self, action: &str, file: &str) -> Result<(), String> {
        self.application.save(action, Path::new(file))
    }

    /// Takes a job that another device saved in `file`, and gives its [`Status`] in JSON.
    ///
    /// # Errors
    /// Returns why the file is refused.
    pub fn bring(&self, file: &str) -> Result<String, String> {
        let status = self.application.bring(Path::new(file))?;
        serde_json::to_string(&status).map_err(|error| error.to_string())
    }

    /// Writes the finished export and its sidecar.
    ///
    /// # Errors
    /// Returns why there is none or it could not be written.
    pub fn export_to(&self, file: &str) -> Result<(), String> {
        self.application.export_to(Path::new(file))
    }
}
