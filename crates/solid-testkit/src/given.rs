//! The engine's own stages inside the mock host, on a mesh that the test gives in place of a field.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::component::{Exporter, PrintabilityAnalyser};
use core_contracts::ladder::Configuration;
use core_contracts::model_slot::ModelLease;
use core_contracts::names::{MemoryKind, StepKind};
use core_contracts::schema::{GateVerdict, PrintabilityReport, ProvenanceTags};
use core_contracts::stage::{
    Allocation, ArtefactWriter, Chunk, SolidificationInput, SolidificationOutput,
    SolidificationStage, StageContext, StageDeclaration, StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use runtime_testkit::memory_host::MakeWorkshop;
use runtime_testkit::mocks::{Edge, Mocks};
use solid_engine::components::{FileExporter, RayCastAnalyser};
use solid_engine::mesh::Mesh;
use solid_engine::settings::SolidLimits;
use solid_engine::stage::{FileStage, SolidStage};

/// How a stage ends when it reaches a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// Native code crashes.
    Dies,
    /// It never comes back.
    Hangs,
}

/// A part of the fourth stage's output that is made to describe another solid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The verdict of the gate.
    Verdict,
    /// The printability report.
    Report,
    /// The tags.
    Provenance,
}

/// What the test decides. It is shared with every boundary of the mock host.
pub struct Plan {
    /// The thresholds.
    pub limits: Cell<SolidLimits>,
    /// The mesh in the units of the reconstruction.
    pub mesh: RefCell<Mesh>,
    /// The step at which the stage ends badly, once.
    pub fate: RefCell<Option<(&'static str, Fate)>>,
    /// The part of the output that describes another solid.
    pub stray: Cell<Option<Part>>,
    /// Another analyser than the engine's.
    pub analyser: RefCell<Option<Rc<dyn PrintabilityAnalyser>>>,
    /// Another exporter than the engine's.
    pub exporter: RefCell<Option<Rc<dyn Exporter>>>,
}

impl Plan {
    /// A plan in which everything goes well.
    #[must_use]
    pub fn new(limits: SolidLimits, mesh: Mesh) -> Rc<Self> {
        Rc::new(Self {
            limits: Cell::new(limits),
            mesh: RefCell::new(mesh),
            fate: RefCell::default(),
            stray: Cell::default(),
            analyser: RefCell::default(),
            exporter: RefCell::default(),
        })
    }

    /// The mocks with the engine's stages in the place of the last two.
    #[must_use]
    pub fn workshop(self: &Rc<Self>) -> MakeWorkshop {
        let plan = Rc::clone(self);
        Rc::new(move |edge| {
            let limits = plan.limits.get();
            let mut workshop = Mocks::workshop(Rc::clone(&edge));
            let analyser = plan.analyser.borrow().clone();
            let exporter = plan.exporter.borrow().clone();
            workshop.stages.solidification = Rc::new(Given {
                plan: Rc::clone(&plan),
                edge,
                stage: SolidStage {
                    compiler: None,
                    solver: None,
                    composer: None,
                    limits,
                    analyser: analyser.unwrap_or_else(|| Rc::new(RayCastAnalyser { limits })),
                },
            });
            workshop.stages.export = Rc::new(FileStage {
                limits,
                exporter: exporter.unwrap_or_else(|| Rc::new(FileExporter { limits })),
            });
            workshop
        })
    }
}

struct Given {
    plan: Rc<Plan>,
    edge: Rc<dyn Edge>,
    stage: SolidStage,
}

impl SolidificationStage for Given {
    fn contract(&self) -> ContractVersion {
        self.stage.contract()
    }

    fn declare(
        &self,
        input: &SolidificationInput,
        configuration: &Configuration,
    ) -> StageDeclaration {
        let mut declaration = self.stage.declare(input, configuration);
        // The mock host plans with little memory, which the engine's own estimate would exceed.
        declaration.peak.bytes >>= 10;
        declaration
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a SolidificationInput,
    ) -> LocalFuture<'a, Result<SolidificationOutput, StageError>> {
        Box::pin(async move {
            let tier = context.configuration().memory_tier.name();
            self.edge.log(&format!("solidify {tier} {}", input.format));
            let context = Watched {
                inner: context,
                plan: &self.plan,
                edge: self.edge.as_ref(),
            };
            let mesh = self.plan.mesh.borrow().clone();
            let mut output = self.stage.solidify_mesh(&context, input, mesh).await?;
            match self.plan.stray.get() {
                None => {}
                Some(Part::Verdict) => {
                    let mut verdict: GateVerdict = read_artefact(&context, output.verdict).await?;
                    verdict.solid = ArtefactRef::new(output.report.address());
                    output.verdict = write_artefact(&context, &verdict).await?;
                }
                Some(Part::Report) => {
                    let mut report: PrintabilityReport =
                        read_artefact(&context, output.report).await?;
                    report.solid = ArtefactRef::new(output.verdict.address());
                    output.report = write_artefact(&context, &report).await?;
                }
                Some(Part::Provenance) => {
                    let mut tags: ProvenanceTags =
                        read_artefact(&context, output.provenance).await?;
                    tags.solid = output.verdict.address();
                    output.provenance = write_artefact(&context, &tags).await?;
                }
            }
            Ok(output)
        })
    }
}

/// The stage's own context, with an eye on the steps that it names.
struct Watched<'a> {
    inner: &'a dyn StageContext,
    plan: &'a Plan,
    edge: &'a dyn Edge,
}

impl StageContext for Watched<'_> {
    fn configuration(&self) -> &Configuration {
        self.inner.configuration()
    }

    fn size<'a>(&'a self, address: ContentAddress) -> LocalFuture<'a, Result<u64, StageError>> {
        self.inner.size(address)
    }

    fn chunk_size(&self) -> u64 {
        self.inner.chunk_size()
    }

    fn read_chunk<'a>(
        &'a self,
        address: ContentAddress,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>> {
        self.inner.read_chunk(address, index)
    }

    fn read_weight<'a>(
        &'a self,
        weight: &'a str,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>> {
        self.inner.read_weight(weight, index)
    }

    fn weights(&self) -> Vec<String> {
        self.inner.weights()
    }

    fn component(&self) -> Option<&str> {
        self.inner.component()
    }

    fn step<'a>(
        &'a self,
        kind: StepKind,
        name: Option<&'a str>,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            self.inner.step(kind, name).await?;
            let name = name.unwrap_or_default();
            self.edge.log(&format!("step {name}"));
            let due = self.plan.fate.borrow().filter(|(step, _)| *step == name);
            if let Some((_, fate)) = due {
                self.plan.fate.replace(None);
                match fate {
                    Fate::Dies => self.edge.trap().await,
                    Fate::Hangs => self.edge.hang().await,
                }
            }
            Ok(())
        })
    }

    fn continue_with<'a>(
        &'a self,
        configuration: &'a Configuration,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        self.inner.continue_with(configuration)
    }

    fn may_reacquire(&self) -> LocalFuture<'_, Result<bool, StageError>> {
        self.inner.may_reacquire()
    }

    fn submitting(&self, active: bool) {
        self.inner.submitting(active);
    }

    fn decode<'a>(
        &'a self,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<Result<ContentAddress, String>, StageError>> {
        self.inner.decode(image)
    }

    fn write_scratch<'a>(
        &'a self,
        name: &'a str,
        bytes: &'a [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        self.inner.write_scratch(name, bytes)
    }

    fn read_scratch<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Result<Vec<u8>, StageError>> {
        self.inner.read_scratch(name)
    }

    fn admit(&self, bytes: u64) -> Result<(), StageError> {
        self.inner.admit(bytes)
    }

    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Result<Box<dyn Allocation>, StageError> {
        self.inner.allocate(kind, bytes)
    }

    fn create<'a>(&'a self) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>> {
        self.inner.create()
    }

    fn create_transient<'a>(
        &'a self,
    ) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>> {
        self.inner.create_transient()
    }

    fn work_unit_done(&self) {
        self.inner.work_unit_done();
    }

    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError> {
        self.inner.model_slot(model)
    }
}
