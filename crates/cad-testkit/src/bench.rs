//! A job for a parametric part on the mock host, with the real compiler, gate, and exact export stage, and a mock organic route.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use cad_ir::compile::{Extent, MeshCompiler, Proposer};
use cad_ir::exact::{Absent, EitherStage, ExactKernel, ExactStage};
use cad_ir::settings::CadLimits;
use core_contracts::LocalFuture;
use core_contracts::artefact::ArtefactRef;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ParametricCompiler, SolidKernel,
};
use core_contracts::ladder::Configuration;
use core_contracts::names::ProvenanceTag;
use core_contracts::schema::{
    BooleanOperation, Mesh, ParametricRepresentation, ProvenanceRegion, ProvenanceTags,
};
use core_contracts::stage::{
    ReconstructedShape, ReconstructionInput, ReconstructionOutput, ReconstructionStage,
    SolidificationInput, SolidificationOutput, SolidificationStage, StageContext, StageDeclaration,
    StageError, write_artefact,
};
use core_contracts::version::ContractVersion;
use runtime_testkit::memory_host::MakeWorkshop;
use runtime_testkit::mocks::{Edge, Mocks};
use solid_engine::components::{FileExporter, RayCastAnalyser};
use solid_engine::settings::SolidLimits;
use solid_engine::stage::{FileStage, SolidStage};
use solid_testkit::given::Fate;
use solid_testkit::shapes::cuboid;

use crate::kernel::BLOCK;

/// What the test decides. It is shared with every boundary of the mock host.
pub struct Plan {
    /// The thresholds of compilation.
    pub cad: Cell<CadLimits>,
    /// The thresholds of the gate and the report.
    pub solid: SolidLimits,
    /// The part that reconstruction gives.
    pub part: RefCell<ParametricRepresentation>,
    /// The declared faces that are `measured`.
    pub measured: RefCell<Vec<u64>>,
    /// What computes the mesh Booleans.
    pub booleans: Rc<dyn SolidKernel>,
    /// How often the Booleans run before the next one ends badly, and how, once.
    pub fate: Cell<Option<(usize, Fate)>>,
    /// What answers a failed compilation.
    pub proposer: RefCell<Option<Rc<dyn Proposer>>>,
    /// Another compiler than the default one.
    pub compiler: RefCell<Option<Rc<dyn ParametricCompiler>>>,
    /// The dimension that the user gave.
    pub extent: Cell<Option<Extent>>,
    /// The exact kernel.
    pub exact: RefCell<Rc<dyn ExactKernel>>,
}

impl Plan {
    /// A plan in which everything goes well, without an exact kernel.
    #[must_use]
    pub fn new(
        (cad, solid): (CadLimits, SolidLimits),
        booleans: Rc<dyn SolidKernel>,
        part: ParametricRepresentation,
    ) -> Rc<Self> {
        Rc::new(Self {
            cad: Cell::new(cad),
            solid,
            part: RefCell::new(part),
            measured: RefCell::default(),
            booleans,
            fate: Cell::default(),
            proposer: RefCell::default(),
            compiler: RefCell::default(),
            extent: Cell::default(),
            exact: RefCell::new(Rc::new(Absent("this build has no exact kernel".to_owned()))),
        })
    }

    /// The mocks with this crate's stages in their place.
    #[must_use]
    pub fn workshop(self: &Rc<Self>) -> MakeWorkshop {
        let plan = Rc::clone(self);
        Rc::new(move |edge| {
            let mut workshop = Mocks::workshop(Rc::clone(&edge));
            let limits = plan.solid;
            let analyser = Rc::new(RayCastAnalyser { limits });
            workshop.stages.reconstruction = Rc::new(Routes {
                plan: Rc::clone(&plan),
                edge: Rc::clone(&edge),
                organic: Rc::clone(&workshop.stages.reconstruction),
            });
            let compiler = plan.compiler.borrow().clone().unwrap_or_else(|| {
                Rc::new(MeshCompiler {
                    limits: plan.cad.get(),
                    gate: limits.gate,
                    kernel: Rc::new(Watched {
                        plan: Rc::clone(&plan),
                        edge: Rc::clone(&edge),
                    }),
                    proposer: plan.proposer.borrow().clone(),
                    extent: plan.extent.get(),
                })
            });
            workshop.stages.solidification = Rc::new(Parametric {
                edge: Rc::clone(&edge),
                stage: SolidStage {
                    limits,
                    analyser: Rc::clone(&analyser) as _,
                    compiler: Some(compiler),
                    solver: None,
                    composer: None,
                },
                organic: Rc::clone(&workshop.stages.solidification),
            });
            workshop.stages.export = Rc::new(EitherStage {
                printable: Rc::new(FileStage {
                    limits,
                    exporter: Rc::new(FileExporter { limits }),
                }),
                exact: Rc::new(ExactStage {
                    cad: plan.cad.get(),
                    solid: limits,
                    kernel: plan.exact.borrow().clone(),
                    analyser,
                }),
            });
            workshop
        })
    }
}

/// Reconstruction that gives the plan's part, or takes the mock organic route where the job names one.
struct Routes {
    plan: Rc<Plan>,
    edge: Rc<dyn Edge>,
    organic: Rc<dyn ReconstructionStage>,
}

impl ReconstructionStage for Routes {
    fn contract(&self) -> ContractVersion {
        self.organic.contract()
    }

    fn declare(
        &self,
        input: &ReconstructionInput,
        configuration: &Configuration,
    ) -> StageDeclaration {
        self.organic.declare(input, configuration)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ReconstructionInput,
    ) -> LocalFuture<'a, Result<ReconstructionOutput, StageError>> {
        Box::pin(async move {
            let ReconstructionInput {
                images,
                masks,
                poses,
                calibration,
                priors,
                route,
                ..
            } = input;
            let read = format!("{images:?} {masks:?} {poses:?} {calibration:?} {priors:?}");
            if let Some(route) = route {
                self.edge.log(&format!("organic {route}: {read}"));
                return self.organic.run(context, input).await;
            }
            self.edge.log(&format!("parametric: {read}"));
            let part = self.plan.part.borrow().clone();
            let part = write_artefact(context, &part).await?;
            let measured = self.plan.measured.borrow().clone();
            let tags = ProvenanceTags {
                solid: part.address(),
                regions: measured
                    .into_iter()
                    .map(|first_face| ProvenanceRegion {
                        first_face,
                        faces: 1,
                        tag: ProvenanceTag::Measured,
                    })
                    .collect(),
            };
            Ok(ReconstructionOutput::of(
                ReconstructedShape::Parametric(part),
                write_artefact(context, &tags).await?,
            ))
        })
    }
}

/// The fourth stage of the engine for a parametric part, and the mock one for any other.
struct Parametric {
    edge: Rc<dyn Edge>,
    stage: SolidStage,
    organic: Rc<dyn SolidificationStage>,
}

impl SolidificationStage for Parametric {
    fn contract(&self) -> ContractVersion {
        self.stage.contract()
    }

    fn declare(
        &self,
        input: &SolidificationInput,
        configuration: &Configuration,
    ) -> StageDeclaration {
        // The mock host plans with little memory, which the engine's own estimate would exceed.
        self.organic.declare(input, configuration)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a SolidificationInput,
    ) -> LocalFuture<'a, Result<SolidificationOutput, StageError>> {
        Box::pin(async move {
            match input.shape {
                ReconstructedShape::Parametric(_) => {
                    self.edge.log("compile");
                    self.stage.run(context, input).await
                }
                _ => {
                    self.edge.log("repairable solid");
                    // Whatever the mock route gave stands for a block, which the real exporter can write.
                    let solid = cuboid([0.0; 3], BLOCK);
                    self.stage.solidify_mesh(context, input, solid).await
                }
            }
        })
    }
}

/// The mesh Booleans with an eye on when they run.
struct Watched {
    plan: Rc<Plan>,
    edge: Rc<dyn Edge>,
}

impl Component for Watched {
    fn info(&self) -> ComponentInfo {
        self.plan.booleans.info()
    }
}

impl SolidKernel for Watched {
    fn boolean<'a>(
        &'a self,
        context: &'a dyn StageContext,
        operation: BooleanOperation,
        left: ArtefactRef<Mesh>,
        right: ArtefactRef<Mesh>,
    ) -> ComponentFuture<'a, ArtefactRef<Mesh>> {
        Box::pin(async move {
            self.edge.log(&format!("boolean {operation:?}"));
            match self.plan.fate.get() {
                Some((0, fate)) => {
                    self.plan.fate.set(None);
                    match fate {
                        Fate::Dies => self.edge.trap().await,
                        Fate::Hangs => self.edge.hang().await,
                    }
                }
                Some((left, fate)) => self.plan.fate.set(Some((left - 1, fate))),
                None => {}
            }
            self.plan
                .booleans
                .boolean(context, operation, left, right)
                .await
        })
    }
}
