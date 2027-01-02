//! An exact export that dies, hangs, waits, or fails where a scenario says, in the application of the stage runtime's tests.
//!
//! The kernel is the host's own. What stands round it logs each call before the kernel hears of it, as `exact <call>`, and then does what the scenario asks at that call. The features count from zero.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use cad_ir::exact::{
    Absent, Beside, Description, ExactKernel, ExactSolid, Identity, KernelError, KernelFuture,
    Operation, Tessellation,
};
use cad_ir::matching::Face;
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::component::SolidKernel;
use core_contracts::ladder::Configuration;
use core_contracts::model_slot::ModelLease;
use core_contracts::names::{MemoryKind, StepKind};
use core_contracts::schema::ParametricRepresentation;
use core_contracts::stage::{
    Allocation, ArtefactWriter, Chunk, ExportInput, ExportOutput, ExportStage, StageContext,
    StageDeclaration, StageError,
};
use core_contracts::version::ContractVersion;
use orchestrator::worker::Workshop;
use runtime_testkit::mocks::Edge;
use serde::{Deserialize, Serialize};

use crate::bench::Plan;
use crate::checks;

/// Where the kernel of a job comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Supply {
    /// From where the host keeps it.
    Shipped,
    /// From this folder, on a host that has one.
    Folder(String),
    /// From nowhere, since the user has turned exact export off.
    Disabled,
    /// From a server that cannot be reached, in a browser.
    Offline,
    /// From a server that answers every request for it with an error, in a browser.
    Refusing,
}

/// What happens at one place of an export.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Act {
    /// Native code crashes.
    Dies,
    /// It never comes back.
    Hangs,
    /// It takes this many milliseconds more.
    Waits(u64),
    /// The library fails in these words.
    Fails(String),
    /// The host refuses memory.
    NoMemory,
}

/// What the stages of an exact job are told.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Own {
    /// The part that reconstruction gives.
    pub part: ParametricRepresentation,
    /// The declared faces of the part that reconstruction tags as `measured`.
    pub measured: Vec<u64>,
    /// The kernel.
    pub kernel: Supply,
    /// Each place, as the log names it after `exact `, with what happens there until the scenario heals.
    pub acts: Vec<(String, Act)>,
}

/// What each host brings for the application of these tests.
pub struct Means {
    /// The exact kernel, which logs what it knows of its own loading.
    pub kernel: fn(&Supply, Rc<dyn Edge>) -> Rc<dyn ExactKernel>,
    /// What computes the mesh Booleans.
    pub booleans: fn() -> Rc<dyn SolidKernel>,
    /// Milliseconds since some moment.
    pub now: fn() -> f64,
    /// The most memory in bytes that the kernel's process or module has held.
    pub peak: fn() -> u64,
}

/// The means of this host, which every process and worker of the test program sets before it runs anything.
pub static MEANS: OnceLock<Means> = OnceLock::new();

/// The stages for the text of a scenario, for [`runtime_testkit::scenario::OWN`].
///
/// # Panics
/// Panics if the test program has set no means or wrote a text that is no [`Own`].
#[must_use]
pub fn workshop(own: &str, edge: Rc<dyn Edge>) -> Workshop {
    let (Some(means), Ok(own)) = (MEANS.get(), serde_json::from_str::<Own>(own)) else {
        unreachable!("the test program has no means, or its scenario is not its own");
    };
    let Ok(limits) = checks::limits(include_str!("../../../configs/limits.json")) else {
        unreachable!("T-001 tests that the thresholds can be read");
    };
    let kernel = match &own.kernel {
        Supply::Disabled => Rc::new(Absent("exact export is turned off".to_owned())),
        supply => (means.kernel)(supply, Rc::clone(&edge)),
    };
    let strikes = Rc::new(Strikes {
        acts: own.acts,
        edge: Rc::clone(&edge),
        judging: Cell::new(false),
    });
    let plan = Plan::new(limits, (means.booleans)(), own.part);
    plan.measured.replace(own.measured);
    plan.exact.replace(Rc::new(StruckKernel {
        kernel,
        strikes: Rc::clone(&strikes),
        means,
    }));
    let mut workshop = plan.workshop()(edge);
    workshop.stages.export = Rc::new(StruckStage {
        stage: workshop.stages.export,
        strikes,
    });
    workshop
}

/// What happens where, and the log.
struct Strikes {
    acts: Vec<(String, Act)>,
    edge: Rc<dyn Edge>,
    /// Whether the solid is divided and nothing has been told since, which is while the gate judges it.
    judging: Cell<bool>,
}

impl Strikes {
    /// The act at a place that the export has reached.
    fn reached(&self, place: &str) -> Option<&Act> {
        self.edge.log(&format!("exact {place}"));
        let mut acts = self.acts.iter();
        let found = acts.find(|(at, _)| at == place && !self.edge.healed());
        found.map(|(_, act)| act)
    }

    /// Dies, hangs, or waits. What fails is for the caller to say.
    async fn carry_out(&self, act: &Act) {
        match act {
            Act::Dies => self.edge.trap().await,
            Act::Hangs => {
                self.edge.log("hang exact");
                self.edge.hang().await;
            }
            Act::Waits(milliseconds) => self.edge.wait(*milliseconds).await,
            Act::Fails(_) | Act::NoMemory => {}
        }
    }

    async fn call(&self, place: &str) -> Result<(), KernelError> {
        let Some(act) = self.reached(place) else {
            return Ok(());
        };
        self.carry_out(act).await;
        match act {
            Act::Fails(words) => Err(KernelError::Refused(words.clone())),
            _ => Ok(()),
        }
    }
}

struct StruckKernel {
    kernel: Rc<dyn ExactKernel>,
    strikes: Rc<Strikes>,
    means: &'static Means,
}

struct StruckSolid<'a> {
    solid: Box<dyn ExactSolid + 'a>,
    strikes: Rc<Strikes>,
    features: Cell<u32>,
    means: &'static Means,
    /// What the kernel states of itself, with the time that it took to start in milliseconds.
    started: RefCell<Option<(String, f64)>>,
}

impl ExactKernel for StruckKernel {
    fn open(&self) -> KernelFuture<'_, (Identity, Box<dyn ExactSolid + '_>)> {
        Box::pin(async move {
            self.strikes.call("open").await?;
            let before = (self.means.now)();
            let (identity, solid) = self.kernel.open().await?;
            let record = serde_json::to_string(&identity.record);
            let record = record.map_err(|error| KernelError::Refused(error.to_string()))?;
            let took = (self.means.now)() - before;
            let solid: Box<dyn ExactSolid + '_> = Box::new(StruckSolid {
                solid,
                strikes: Rc::clone(&self.strikes),
                features: Cell::new(0),
                means: self.means,
                started: RefCell::new(Some((record, took))),
            });
            Ok((identity, solid))
        })
    }
}

impl ExactSolid for StruckSolid<'_> {
    fn apply<'a>(&'a mut self, operation: &'a Operation) -> KernelFuture<'a, ()> {
        Box::pin(async move {
            let number = self.features.get();
            self.features.set(number + 1);
            self.strikes.call(&format!("feature {number}")).await?;
            self.solid.apply(operation).await
        })
    }

    fn edges(&self) -> KernelFuture<'_, Vec<Beside>> {
        self.solid.edges()
    }

    fn describe(&self) -> KernelFuture<'_, Description> {
        self.solid.describe()
    }

    fn tessellate(&self, chord: f64, degrees: f64) -> KernelFuture<'_, Tessellation> {
        Box::pin(async move {
            self.strikes.call("tessellate").await?;
            let pieces = self.solid.tessellate(chord, degrees).await?;
            self.strikes.judging.set(true);
            Ok(pieces)
        })
    }

    fn write(&self) -> KernelFuture<'_, Vec<u8>> {
        Box::pin(async move {
            self.strikes.call("write").await?;
            self.solid.write().await
        })
    }

    fn read<'a>(&'a self, file: &'a [u8]) -> KernelFuture<'a, Vec<Face>> {
        Box::pin(async move {
            self.strikes.call("read").await?;
            let faces = self.solid.read(file).await?;
            // By now the kernel has done all that an export asks of it.
            if let Some((record, took)) = self.started.take() {
                let peak = (self.means.peak)();
                let line = format!(
                    "measured {{\"kernel\":{record},\"cold_start_ms\":{took},\"peak_bytes\":{peak}}}"
                );
                self.strikes.edge.log(&line);
            }
            Ok(faces)
        })
    }
}

impl Drop for StruckSolid<'_> {
    fn drop(&mut self) {
        self.strikes.edge.log("exact solid released");
    }
}

/// The application's export stage with an eye on what the orchestrator is told.
struct StruckStage {
    stage: Rc<dyn ExportStage>,
    strikes: Rc<Strikes>,
}

impl ExportStage for StruckStage {
    fn contract(&self) -> ContractVersion {
        self.stage.contract()
    }

    fn declare(&self, input: &ExportInput, configuration: &Configuration) -> StageDeclaration {
        self.stage.declare(input, configuration)
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ExportInput,
    ) -> LocalFuture<'a, Result<ExportOutput, StageError>> {
        Box::pin(async move {
            if !matches!(input, ExportInput::Part(_)) {
                return self.stage.run(context, input).await;
            }
            // An attempt that is ended has to leave none of this.
            context.write_scratch("exact", b"scratch").await?;
            let context = StruckContext {
                inner: context,
                strikes: &self.strikes,
            };
            self.stage.run(&context, input).await
        })
    }
}

struct StruckContext<'a> {
    inner: &'a dyn StageContext,
    strikes: &'a Strikes,
}

impl StageContext for StruckContext<'_> {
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
            self.strikes.judging.set(false);
            self.inner.step(kind, name).await?;
            let place = format!("step {}", name.unwrap_or_default());
            match self.strikes.reached(&place) {
                Some(Act::NoMemory) => Err(StageError::AllocationFailed {
                    requested: u64::MAX,
                }),
                _ => Ok(()),
            }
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

    /// The gate reports its work from inside its own loops, so an act there strikes in the middle of the judgement. The harness blocks or ends the boundary within the call and never through its future.
    fn work_unit_done(&self) {
        if self.strikes.judging.take() {
            match self.strikes.reached("gate") {
                Some(Act::Dies) => drop(self.strikes.edge.trap()),
                Some(Act::Hangs) => {
                    self.strikes.edge.log("hang exact");
                    drop(self.strikes.edge.hang());
                }
                _ => {}
            }
        }
        self.inner.work_unit_done();
    }

    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError> {
        self.inner.model_slot(model)
    }
}
