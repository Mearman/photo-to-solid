//! What every shell of `A-032` packages, so that no shell holds any of it (`A-025`): the stages composed from the components that need no weights, and the host that those components report to.
//!
//! A shell supplies what differs between platforms: the deployment [`orchestrator::host::Host`], the exact kernel, the kernel of solids, a clock, and the compute backends. It shows what [`Told`] holds.

pub mod object;
pub mod offers;
pub mod preview;
pub mod request;
pub mod session;
#[cfg(feature = "fault-injection")]
pub mod trial;
pub mod weights;

use std::cell::RefCell;
use std::rc::Rc;

use cad_ir::compile::MeshCompiler;
use cad_ir::compose::Joiner;
use cad_ir::exact::{EitherStage, ExactKernel, ExactStage};
use cad_ir::parts::{ContourParts, PartLimits};
use cad_ir::settings::CadLimits;
use core_contracts::component::{ComputeBackend, SolidKernel};
use core_contracts::ladder::MemoryTier;
use core_contracts::limits::Limits;
use core_contracts::names::StageKind;
use core_contracts::stage::{SolidificationStage, StageContext};
use ingestion_calibration::calibration::Calibration;
use ingestion_calibration::conditions::AcceptedConditions;
use ingestion_calibration::decode::Decoder;
use ingestion_calibration::ingestion::Ingestion;
use ingestion_calibration::settings::Settings;
use ingestion_calibration::solver::DefaultSolver;
use ingestion_calibration::support::QualifiedSensors;
use measured_recon::components::{
    CarvingModel, GraphCutSegmenter, Host, InflationModel, Kept, MeasuredModel, ReconLimits,
    ReliefModel, planned,
};
use measured_recon::views::Cameras;
use orchestrator::adapters::TripoModel;
use orchestrator::compute::{Clock, Note, Run, Surroundings};
use orchestrator::dispatch::{Dispatcher, Permission};
use orchestrator::inference::{Engine, GraphRuntime, WeightFormat};
use orchestrator::pipeline::Stages;
use orchestrator::reconstruction::{Reconstruction, Routes};
use orchestrator::routing::RouteLimits;
use orchestrator::worker::Workshop;
use solid_engine::components::{FileExporter, RayCastAnalyser};
use solid_engine::settings::SolidLimits;
use solid_engine::stage::{FileStage, SolidStage};

/// The thresholds that every build carries (`configs/limits.json`).
pub const LIMITS: &str = include_str!("../../../configs/limits.json");
/// The capture conditions that every build carries.
pub const CONDITIONS: &str = include_str!("../../../configs/calibration_conditions.json");

/// The bytes of one tile of a kernel, which a lower tier halves, so that an attempt after one that ran out of memory holds less at a time.
const fn tile_bytes(tier: MemoryTier) -> u64 {
    match tier {
        MemoryTier::Minimum => 1 << 22,
        MemoryTier::Reduced => 1 << 23,
        MemoryTier::Balanced => 1 << 24,
        MemoryTier::Full => 1 << 25,
    }
}

/// What the stages say to the user and to the log. A shell only shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// The reports for the user.
    pub reports: Vec<String>,
    /// The lines for the log.
    pub log: Vec<String>,
}

/// The host of the models of reconstruction.
pub struct ModelHost {
    dispatcher: Dispatcher,
    clock: Rc<dyn Clock>,
    told: RefCell<Told>,
    throughput: f64,
}

impl ModelHost {
    /// A host that computes on these backends, whose kernels are all enabled. `throughput` is the work per second that a run assumes until its first tile is finished.
    #[must_use]
    pub fn new(
        backends: &[Rc<dyn ComputeBackend>],
        clock: Rc<dyn Clock>,
        throughput: f64,
    ) -> Rc<Self> {
        let dispatcher = Dispatcher::default();
        for backend in backends {
            dispatcher.add(Rc::clone(backend), &Permission::All);
        }
        Rc::new(Self {
            dispatcher,
            clock,
            told: RefCell::default(),
            throughput,
        })
    }

    /// Takes what was said since the last call.
    pub fn take(&self) -> Told {
        self.told.take()
    }
}

impl Host for ModelHost {
    fn run<'a>(&'a self, context: &'a dyn StageContext) -> Run<'a> {
        let around = Surroundings {
            stage: StageKind::Reconstruction,
            dispatcher: &self.dispatcher,
            clock: self.clock.as_ref(),
            report: &|_| {},
            note: &|_: Note| {},
            throughput: self.throughput,
            tile_bytes: &tile_bytes,
            chunk_max: None,
        };
        Run::new(context, around)
    }

    fn tell(&self, report: &str) {
        self.told.borrow_mut().reports.push(report.to_owned());
    }

    fn log(&self, line: &str) {
        self.told.borrow_mut().log.push(line.to_owned());
    }
}

impl Engine for ModelHost {
    fn run<'a>(&'a self, context: &'a dyn StageContext) -> Run<'a> {
        Host::run(self, context)
    }
}

/// What a shell supplies to the stages.
pub struct Parts {
    /// The host of the models.
    pub host: Rc<ModelHost>,
    /// The kernel of solids.
    pub solids: Rc<dyn SolidKernel>,
    /// The exact kernel.
    pub exact: Rc<dyn ExactKernel>,
    /// Reads the weights of the neural components.
    pub weights: Rc<dyn WeightFormat>,
    /// The depth sensors that an approved record qualifies (`A-090`).
    pub sensors: QualifiedSensors,
}

/// Composes the five stages with the decoder of input images. Each slot has its component that needs no weights (`A-122`), and the one for a single photograph also those that the build ships weights for.
///
/// # Errors
/// Returns what is wrong with the thresholds or the capture conditions that the build carries.
pub fn workshop(parts: Parts) -> Result<Workshop, String> {
    assembled(parts, |stage| Rc::new(stage))
}

/// [`workshop`] with the fourth stage as `solidifying` gives it, which a test build replaces.
fn assembled(
    parts: Parts,
    solidifying: impl FnOnce(SolidStage) -> Rc<dyn SolidificationStage>,
) -> Result<Workshop, String> {
    fn read<T, E: std::fmt::Display>(value: Result<T, E>) -> Result<T, String> {
        value.map_err(|error| error.to_string())
    }
    let limits = read(Limits::parse(LIMITS))?;
    let settings = read(Settings::read(&limits))?;
    let solid = read(SolidLimits::read(&limits))?;
    let cad = read(CadLimits::read(&limits))?;
    let route = read(RouteLimits::read(&limits))?;
    let recon = read(ReconLimits::read(&limits))?;
    let conditions = read(AcceptedConditions::parse(CONDITIONS))?;
    let solver = Rc::new(DefaultSolver {
        settings,
        conditions: conditions.clone(),
        sensors: parts.sensors,
    });
    let runtime = GraphRuntime::new(Rc::clone(&parts.host) as Rc<dyn Engine>, parts.weights);
    let host: Rc<dyn Host> = parts.host;
    let kept = Kept::default();
    let compiler = Rc::new(MeshCompiler {
        limits: cad,
        gate: solid.gate,
        kernel: Rc::clone(&parts.solids),
        proposer: None,
        extent: None,
    });
    let routes = Routes {
        measured: Some(Rc::new(MeasuredModel {
            limits: recon,
            host: Rc::clone(&host),
            kept: kept.clone(),
        })),
        registration: true,
        sparse: None,
        carving: Rc::new(CarvingModel {
            limits: recon,
            host: Rc::clone(&host),
            kept: kept.clone(),
        }),
        single: vec![
            Rc::new(InflationModel),
            Rc::new(TripoModel::new(Rc::new(runtime))),
        ],
        relief: vec![Rc::new(ReliefModel { limits: recon })],
        parametric: vec![Rc::new(ContourParts {
            limits: read(PartLimits::read(&limits))?,
            compiler: Rc::clone(&compiler) as _,
        })],
    };
    let analyser = Rc::new(RayCastAnalyser { limits: solid });
    let composer = Rc::new(Joiner {
        route,
        solid,
        compiler: Rc::clone(&compiler) as _,
        kernel: parts.solids,
    });
    Ok(Workshop {
        stages: Stages {
            ingestion: Rc::new(Ingestion {
                settings,
                segmenter: Rc::new(GraphCutSegmenter),
            }),
            calibration: Rc::new(Calibration {
                settings,
                conditions,
                solver: Rc::clone(&solver) as _,
            }),
            reconstruction: Rc::new(Reconstruction {
                limits: route,
                routes,
                geometry: Rc::new(Cameras {
                    limits: recon,
                    host,
                    kept,
                }),
                peak: planned,
            }),
            solidification: solidifying(SolidStage {
                limits: solid,
                analyser: Rc::clone(&analyser) as _,
                compiler: Some(compiler as _),
                solver: Some(solver),
                composer: Some(composer),
            }),
            export: Rc::new(EitherStage {
                printable: Rc::new(FileStage {
                    limits: solid,
                    exporter: Rc::new(FileExporter { limits: solid }),
                }),
                exact: Rc::new(ExactStage {
                    cad,
                    solid,
                    kernel: parts.exact,
                    analyser,
                }),
            }),
        },
        decoder: Rc::new(Decoder),
    })
}
