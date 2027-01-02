//! The work units that the steps of the pipeline itself report, apart from those of the components that they call.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use cad_ir::compose::Joiner;
use cad_ir::parts::{ContourParts, PartLimits};
use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::choices::MarkedRegion;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ParametricCompiler, ReconstructionModel,
    ReconstructionViews, SolidKernel,
};
use core_contracts::ladder::Configuration;
use core_contracts::model_slot::ModelLease;
use core_contracts::names::{MemoryKind, Route, StageKind, StepKind};
use core_contracts::schema::{
    BooleanOperation, CompileReport, Mesh as MeshArtefact, ParametricRepresentation,
};
use core_contracts::stage::{
    Allocation, ArtefactWriter, Chunk, ReconstructionOutput, SolidificationInput, StageContext,
    StageError, read_artefact,
};
use measured_recon::components::{InflationModel, ReconLimits};
use measured_recon::views::Cameras;
use orchestrator::reconstruction::{PosedBy, ViewGeometry};
use recon_testkit::models;
use solid_engine::mesh::Mesh;
use solid_engine::stage::{Composer, read_mesh, read_shape};
use solid_engine::work::Work;

use crate::bench::*;
use crate::jobs::*;

/// A stage's own context that counts the units reported through it.
struct Tally<'a> {
    inner: &'a dyn StageContext,
    units: &'a Cell<u64>,
}

impl StageContext for Tally<'_> {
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
        self.inner.step(kind, name)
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
        self.units.set(self.units.get() + 1);
        self.inner.work_unit_done();
    }

    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError> {
        self.inner.model_slot(model)
    }
}

/// The units that a component reports by itself.
struct Counted<T> {
    inner: T,
    units: Rc<Cell<u64>>,
    joined: RefCell<Option<ArtefactRef<MeshArtefact>>>,
}

impl<T> Counted<T> {
    fn new(inner: T, units: &Rc<Cell<u64>>) -> Rc<Self> {
        Rc::new(Self {
            inner,
            units: Rc::clone(units),
            joined: RefCell::default(),
        })
    }
}

impl<T: Component> Component for Counted<T> {
    fn info(&self) -> ComponentInfo {
        self.inner.info()
    }
}

impl<T: ParametricCompiler> ParametricCompiler for Counted<T> {
    fn compile<'a>(
        &'a self,
        context: &'a dyn StageContext,
        representation: ArtefactRef<ParametricRepresentation>,
    ) -> ComponentFuture<'a, ArtefactRef<CompileReport>> {
        Box::pin(async move {
            let units = &self.units;
            let context = Tally {
                inner: context,
                units,
            };
            self.inner.compile(&context, representation).await
        })
    }
}

impl<T: SolidKernel> SolidKernel for Counted<T> {
    fn boolean<'a>(
        &'a self,
        context: &'a dyn StageContext,
        operation: BooleanOperation,
        left: ArtefactRef<MeshArtefact>,
        right: ArtefactRef<MeshArtefact>,
    ) -> ComponentFuture<'a, ArtefactRef<MeshArtefact>> {
        Box::pin(async move {
            let units = &self.units;
            let context = Tally {
                inner: context,
                units,
            };
            let made = self.inner.boolean(&context, operation, left, right).await?;
            self.joined.replace(Some(made));
            Ok(made)
        })
    }
}

/// Runs a model, and notes how many units it reported.
struct Watched {
    inner: Rc<dyn ReconstructionModel>,
    units: Rc<Cell<u64>>,
}

impl Component for Watched {
    fn info(&self) -> ComponentInfo {
        self.inner.info()
    }
}

impl ReconstructionModel for Watched {
    fn routes(&self) -> &[Route] {
        self.inner.routes()
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            let units = &self.units;
            let context = Tally {
                inner: context,
                units,
            };
            self.inner.reconstruct(&context, views, seed).await
        })
    }
}

/// The units that tracing, rectifying, intersecting, and comparing report for a part of these photographs.
fn of_part(given: &Given) -> u64 {
    let (all, compiled) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let setup = Setup::new();
    let (compiler, limits) = (setup.compiler(), PartLimits::read(&setup.limits).unwrap());
    let compiler = Counted::new(compiler, &compiled);
    let units = Rc::clone(&all);
    let setup = setup.reroute(move |routes| {
        let inner = Rc::new(ContourParts {
            limits,
            compiler: Rc::clone(&compiler) as _,
        });
        routes.parametric = vec![Rc::new(Watched {
            inner,
            units: Rc::clone(&units),
        })];
    });
    let bench = Bench::new(&setup);
    bench.submit(given);
    bench.view(StageKind::Reconstruction);
    assert!(bench.has(StageKind::Reconstruction), "{}", bench.failure());
    // Each photograph is traced by one unit for each row of cells, of which there is one more than of pixels.
    let rows: usize = given.photos.iter().map(|photo| photo.size[1] + 1).sum();
    all.get() - compiled.get() - rows as u64
}

/// The units of placing a generated shape, and of comparing it with a second view.
struct Placing {
    units: Rc<RefCell<Vec<u64>>>,
}

impl Component for Placing {
    fn info(&self) -> ComponentInfo {
        InflationModel.info()
    }
}

impl ReconstructionModel for Placing {
    fn routes(&self) -> &[Route] {
        &[Route::SparseView]
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            let first = ReconstructionViews {
                images: views.images[..1].to_vec(),
                masks: views.masks[..1].to_vec(),
                ..views.clone()
            };
            let own = InflationModel.reconstruct(context, &first, seed).await?;
            let cameras = Cameras {
                limits: ReconLimits::read(&limits(&[])).unwrap(),
                host: models::Bench::new(),
                kept: Default::default(),
            };
            let by = PosedBy::Registration;
            let found = cameras.register(context, views, by).await?.unwrap();
            let set = ReconstructionViews {
                poses: Some(found.poses),
                ..views.clone()
            };
            // Either step meshes the shape first, which the engine counts.
            let engine = Counter(Cell::new(0));
            let field = read_shape(context, own.shape).await?;
            solid_engine::extraction::extract(&field, &engine).unwrap();
            let meshing = engine.0.get();
            // The first call finds the points that registration left, which is work of its own.
            for _ in 0..2 {
                let units = Cell::new(0);
                let context = Tally {
                    inner: context,
                    units: &units,
                };
                let placed = cameras.place(&context, &set, 0, &own, None).await?.unwrap();
                self.units.borrow_mut().push(units.replace(0) - meshing);
                let agreed = cameras.compare(&context, &set, 1, &own, &placed.placement);
                assert!(agreed.await?.is_some());
                self.units.borrow_mut().push(units.get() - meshing);
            }
            // The outlines of both halves of a hybrid are one unit each.
            let mask = read_artefact(context, views.masks[0]).await?;
            let marked = MarkedRegion {
                image: mask.image,
                coverage: mask.coverage,
            };
            let units = Cell::new(0);
            let context = Tally {
                inner: context,
                units: &units,
            };
            cameras.region(&context, views.masks[0], &marked).await?;
            self.units.borrow_mut().push(units.replace(0));
            cameras.rest(&context, views.masks[0], &marked).await?;
            self.units.borrow_mut().push(units.get());
            Ok(own)
        })
    }
}

/// Counts what the steps of an engine report.
struct Counter(Cell<u64>);

impl Work for Counter {
    fn unit(&self) {
        self.0.set(self.0.get() + 1);
    }

    fn stopped(&self) -> bool {
        false
    }
}

/// Joins as the application does, and notes the units of the joining itself.
struct Joining {
    inner: Joiner,
    parts: Rc<Cell<u64>>,
    kernel: Rc<Counted<manifold_adapter::Manifold>>,
    own: Rc<Cell<u64>>,
}

impl Composer for Joining {
    fn compose<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a SolidificationInput,
        organic: Mesh,
        part: Mesh,
    ) -> LocalFuture<'a, Result<Mesh, StageError>> {
        Box::pin(async move {
            let all = Cell::new(0);
            self.parts.set(0);
            let watched = Tally {
                inner: context,
                units: &all,
            };
            let made = self.inner.compose(&watched, input, organic, part).await?;
            // The engine's own steps count for themselves.
            let joined = self.kernel.joined.borrow().unwrap();
            let joined = read_mesh(context, joined).await?;
            let engine = Counter(Cell::new(0));
            let gate = &self.inner.solid.gate;
            let tidied = solid_engine::slivers::tidy(&joined, gate, &engine).unwrap();
            let tidied = tidied.placed([1.0, 0.0, 0.0, 0.0], 1.0).unwrap();
            solid_engine::mesh::Solid::round(&tidied, &engine).unwrap();
            let (mut tagged, far) = (tidied.clone(), tidied.diagonal());
            solid_engine::provenance::carry(&tidied, &mut tagged, far, far, &engine).unwrap();
            self.own.set(all.get() - self.parts.get() - engine.0.get());
            Ok(made)
        })
    }
}

pub fn work_units() {
    // One photograph is one unit, and so is its rectification.
    let plate = all().remove(5).given;
    assert_eq!(of_part(&plate), 1 + 1, "a part of one photograph");
    // Each of four photographs is a unit, and so are each prism that is cut and each view that is compared.
    let sides = all().remove(6).given;
    assert_eq!(of_part(&sides), 4 + 4 + 4, "a part of four photographs");

    // The front and the back give one prism, which is compared with the second of them.
    let mut opposite = sides;
    opposite.photos.drain(1..3);
    opposite.choices.axes.drain(1..3);
    opposite.choices.axes[1].image = photo(1);
    opposite.choices.extrusion_depth = Some(40.0);
    assert_eq!(
        of_part(&opposite),
        2 + 1 + 1,
        "a part of two opposite photographs"
    );

    // Placing tries each of the other 23 quarter turns and then searches in seven rounds, and a comparison is one unit.
    let units = Rc::new(RefCell::new(Vec::new()));
    let noted = Rc::clone(&units);
    let mut job = all().remove(2);
    job.setup = job.setup.reroute(move |routes| {
        routes.sparse = Some(Rc::new(Placing {
            units: Rc::clone(&noted),
        }));
    });
    let bench = Bench::new(&job.setup);
    bench.submit(&job.given);
    bench.view(StageKind::Reconstruction);
    assert!(bench.has(StageKind::Reconstruction), "{}", bench.failure());
    assert_eq!(units.borrow()[1..], [1, 23 + 7, 1, 1, 1], "{units:?}");

    // A composition is two Booleans and a check of each marked view.
    for count in [1, 4] {
        let own = Rc::new(Cell::new(0));
        let noted = Rc::clone(&own);
        let mut job = hybrid(count);
        job.setup.composer = Some(Rc::new(move |joiner, compiler| {
            let parts = Rc::new(Cell::new(0));
            let kernel = Counted::new(manifold_adapter::Manifold, &parts);
            Rc::new(Joining {
                inner: Joiner {
                    compiler: Counted::new(compiler, &parts),
                    kernel: Rc::clone(&kernel) as _,
                    ..joiner
                },
                parts,
                kernel,
                own: Rc::clone(&noted),
            })
        }));
        job.finished();
        assert_eq!(own.get(), 2 + count as u64, "{count} marked views");
    }
}
