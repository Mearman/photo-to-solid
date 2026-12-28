//! A job on the native host, whose heavy stages and exact exports run in helper processes of this program.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use core_contracts::artefact::{ContentAddress, Schema, decode};
use core_contracts::names::{CalibrationStatus, ExportFormat, StageKind};
use core_contracts::schema::{CalibrationResult, Export};
use core_contracts::stage::StageOutput;
use orchestrator::host::Host;
use orchestrator::host::Isolation;
use orchestrator::supervisor::{Opened, Orchestrator, OwnedJob};
use orchestrator::watchdog::TimeLimits;
use orchestrator::worker::Memory;
use recon_testkit::models;
use stage_runtime::native::host::{NativeHost, Setup as HostSetup};
use stage_runtime::native::memory::HostMemory;
use stage_runtime::native::{Parts, Unrecorded, helper as process};
use store_native::locks::FileLocks;
use store_native::storage::{Folders, NativeStorage};

use crate::bench::{Given, Setup, exact_kernel_in, limit};
use crate::memory::{self, Capped, Plan};
use crate::parametric::beside_a_target;

/// The first argument of a helper process.
pub const HELPER: &str = "--helper-of-phase1";

fn chunk() -> usize {
    limit("store_chunk_max", "bytes") as usize
}

/// What the application and each of its helpers build for themselves. `place` is where the kernel says that it runs.
fn parts(folder: &Path, place: &str, held: Arc<AtomicU64>) -> Parts {
    let plan = Plan::read(folder);
    let mut setup = match &plan {
        Some(plan) => Setup::with(&plan.changes()),
        None => Setup::new(),
    };
    setup.kernel = Some(exact_kernel_in(place));
    let workshop = setup.workshop(&models::Bench::new(), &Rc::default());
    let memory = Rc::new(HostMemory::new(held));
    let (workshop, memory) = match &plan {
        Some(plan) => memory::watch(workshop, memory, folder, plan),
        None => (workshop, memory as Rc<dyn Memory>),
    };
    Parts {
        storage: NativeStorage::new(Folders {
            durable: folder.join("durable"),
            purgeable: folder.join("purgeable"),
            user_visible: false,
        }),
        workshop,
        memory,
    }
}

/// Runs this process as a helper, which carries out one stage and ends.
pub fn helper(folder: &Path, lock: &str) -> Result<(), String> {
    let locks = FileLocks::new(folder.join("locks"));
    process::run(&locks, lock, chunk(), |held| {
        parts(folder, "helper-process", held)
    })
}

pub struct Native {
    orchestrator: Orchestrator,
    job: Box<OwnedJob>,
}

impl Native {
    /// Opens an application on this folder.
    pub fn new(folder: &Path) -> Self {
        for name in ["durable", "purgeable", "locks"] {
            std::fs::create_dir_all(folder.join(name)).unwrap();
        }
        let own = folder.to_owned();
        let host = NativeHost::new(HostSetup {
            build: Arc::new(move |held| parts(&own, "application", held)),
            helper: std::env::current_exe().unwrap(),
            helper_arguments: vec![HELPER.to_owned(), folder.display().to_string()],
            locks: folder.join("locks"),
            locks_work: true,
            isolation: Isolation::Boundary,
            decoder_isolation: Isolation::Boundary,
            chunk_max: chunk(),
            tick: Duration::from_millis(100),
            cancel_interval: Duration::from_secs(5),
            exit_limit: Duration::from_secs(60),
            recorder: Arc::new(Unrecorded),
        });
        let mut host: Rc<dyn Host> = Rc::new(host.unwrap());
        let mut budget = 4 << 30;
        if let Some(plan) = Plan::read(folder) {
            budget = plan.budget;
            host = Rc::new(Capped { inner: host, plan });
        }
        let stages = parts(folder, "application", Arc::default()).workshop.stages;
        // A loaded machine must not end a stage that gets on.
        let limits = TimeLimits {
            heartbeat: 600_000,
            stage_deadline: 600_000,
            exact_export: 600_000,
            tick: 5000,
        };
        pollster::block_on(async {
            let opened = Orchestrator::open(host, stages, Vec::new(), limits, budget, chunk());
            let orchestrator = opened.await.unwrap();
            let opened = orchestrator
                .open_job("native".parse().unwrap(), false)
                .await;
            let Opened::Owned(job) = opened.unwrap() else {
                panic!("the job is owned elsewhere");
            };
            Self { orchestrator, job }
        })
    }

    /// Starts a job and runs it as far as it goes.
    pub fn submit(&self, given: &Given) {
        let put = |bytes: &[u8]| {
            pollster::block_on(self.orchestrator.add_input(&self.job, bytes)).unwrap()
        };
        let (request, _) = given.request(&put);
        pollster::block_on(self.orchestrator.start(&self.job, request)).unwrap();
        pollster::block_on(self.orchestrator.run(&self.job)).unwrap();
    }

    fn read<T: Schema>(&self, address: ContentAddress) -> T {
        let record = &self.job.manifest().artefacts[&address];
        decode(&pollster::block_on(self.orchestrator.store().read(record)).unwrap()).unwrap()
    }

    /// How the job is calibrated: by what the fourth stage judged again, or else by what the second one found.
    fn status(&self) -> CalibrationStatus {
        let manifest = self.job.manifest();
        let output = |stage| &manifest.stages[&stage].output;
        let own = match output(StageKind::Solidification) {
            StageOutput::Solidification(output) => output.calibration,
            _ => None,
        };
        let first = match output(StageKind::Calibration) {
            StageOutput::Calibration(output) => output.calibration,
            _ => panic!("no calibration"),
        };
        let own = own.unwrap_or(first);
        self.read::<CalibrationResult>(own.address()).status()
    }

    /// Whether a stage of the job has ended.
    pub fn has(&self, stage: StageKind) -> bool {
        self.job.manifest().stages.contains_key(&stage)
    }

    /// The exact file that the job exports, if it does.
    pub fn step(&self) -> Option<Export> {
        let ended = self.orchestrator.export(&self.job, ExportFormat::Step);
        pollster::block_on(ended).unwrap();
        let manifest = self.job.manifest();
        let StageOutput::Export(output) = &manifest.stages.get(&StageKind::Export)?.output else {
            panic!("no export");
        };
        Some(self.read(output.export.address()))
    }
}

pub fn uncalibrated_blocks_step() {
    let base = std::env::temp_dir().join(format!("photo-to-solid-e2e-{}", std::process::id()));
    for calibrated in [false, true] {
        let folder = base.join(format!("{calibrated}"));
        let native = Native::new(&folder);
        // One photograph, whose target counts once the user says that it lies level with the part.
        let mut given = beside_a_target();
        given.choices.target_is_level = calibrated;
        native.submit(&given);
        let expected = if calibrated {
            CalibrationStatus::Calibrated
        } else {
            CalibrationStatus::Uncalibrated
        };
        assert_eq!(native.status(), expected);
        let file = native
            .step()
            .filter(|file| file.format == ExportFormat::Step);
        assert_eq!(
            file.is_some(),
            calibrated,
            "{:?}",
            native.job.manifest().diagnostic
        );
        if let Some(file) = file {
            let kernel = file.kernel.unwrap();
            assert_eq!(kernel.boundary, "helper-process", "{kernel:?}");
        }
    }
    std::fs::remove_dir_all(&base).unwrap();
}
