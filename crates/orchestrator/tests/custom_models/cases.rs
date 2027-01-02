//! The custom models in the application's own pipeline, with the checkpoints of `configs/checkpoints.json` and the mock ones that `training/make_mocks.py` writes: the cases of the suite `runtime` of T-009, for native hosts and browsers.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use artefact_store::store::WeightAnchor;
use cad_ir::decoder::{DecodedStage, DecoderModel, DecoderSizes};
use cad_ir::grammar::Grammar;
use cad_ir::parts::{ContourParts, PartLimits};
use cad_ir::settings::CadLimits;
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::choices::{Question, UserChoices};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ComputeBackend, InferenceRuntime,
    ReconstructionModel, ReconstructionViews, Tensor,
};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::{
    ElementType, JobMode, JobState, ProvenanceTag, Route, StageKind, ViewStatus,
};
use core_contracts::schema::{
    ArrayRef, FeatureOperation, Mask, ParametricRepresentation, RawInput,
};
use core_contracts::stage::{
    ComponentChoice, ReconstructedShape, ReconstructionOutput, StageContext, StageError,
    read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;
use measured_recon::camera::Camera;
use orchestrator::components::{Catalogue, ComponentError};
use orchestrator::generator::{GeneratorModel, GeneratorSizes};
use orchestrator::governor::Precision;
use orchestrator::inference::GraphRuntime;
use orchestrator::reconstruction::Routes;
use orchestrator::registry::{Body, DownloadError, Registry};
use orchestrator::slots::{Form, Role, Shipped, Slot, SlotTable, Tier};
use recon_testkit::compute_backend::cpu::CpuBackend;
use recon_testkit::compute_backend::gpu::portable::{PortableBackend, WGPU};
use recon_testkit::compute_backend::kernel::WeightPrecision;
use recon_testkit::compute_backend::model::StoredModels;
use recon_testkit::compute_backend::weights::{Header, Tensor as Rows, VERSION, write};
use recon_testkit::networks::{TestEngine, graph_runtime, graphs};
use recon_testkit::registering::TILE_BYTES;
use recon_testkit::scene::around;
use serde_json::{Value, json};
use solid_testkit::context::{Memory, finish};
use solid_testkit::counting;

use crate::bench::*;
use crate::report;

/// What the host of the cases has beside its processor.
pub struct Place {
    /// The GPU backends on which the plan has the kernels dispatched here, the portable one among them.
    pub devices: Vec<Rc<dyn ComputeBackend>>,
    /// The portable one, unless the host may lack an adapter and does.
    pub portable: Option<Rc<PortableBackend>>,
    /// The tiers that it may run.
    pub tier: Tier,
}

/// The sides of the part that the mock decoder tells, in millimetres, once its depth is given.
const SIDES: [f64; 3] = [60.0, 60.0, 30.0];

/// The size of the photographs, and their focal length in 35 mm film.
const SMALL: [usize; 2] = [320, 240];
const FILM: u16 = 60;

fn ring(count: usize) -> Vec<Camera> {
    around(count, 13.0, 28.0, 210.0, focal(FILM, SMALL), SMALL)
}

fn round(solid: &Solid, cameras: &[Camera]) -> Vec<Photo> {
    let shots = cameras.iter().enumerate();
    shots
        .map(|(at, camera)| photograph(&format!("photo {at}"), solid, *camera, SMALL, Some(FILM)))
        .collect()
}

/// The bytes of a file of a mock checkpoint, or of a stored one.
fn weight(name: &str) -> Vec<u8> {
    let places = ["tests/fixtures/custom", "target/checkpoints"];
    let found = places.map(|folder| file(&format!("{folder}/{name}.p2sw")));
    let found = found.into_iter().flatten().next();
    found.unwrap_or_else(|| panic!("there is no weight {name}"))
}

fn anchor(name: &str) -> WeightAnchor {
    let size = limit("store_chunk_max", "bytes") as usize;
    let digest = |chunk: &[u8]| {
        ContentAddress::from_digest(pollster::block_on(Sha256.digest(chunk)).unwrap())
    };
    WeightAnchor {
        identifier: name.to_owned(),
        chunks: weight(name).chunks(size).map(digest).collect(),
    }
}

/// The files of the checkpoints, as a registry serves them.
struct Files;

struct Whole(Option<Vec<u8>>);

impl Body for Whole {
    fn media_type(&self) -> Option<String> {
        Some("application/octet-stream".to_owned())
    }

    fn next(&mut self) -> LocalFuture<'_, Result<Option<Vec<u8>>, DownloadError>> {
        Box::pin(std::future::ready(Ok(self.0.take())))
    }
}

impl Registry for Files {
    fn open<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Box<dyn Body + 'a>, DownloadError>> {
        let body: Box<dyn Body> = Box::new(Whole(Some(weight(name))));
        Box::pin(std::future::ready(Ok(body)))
    }
}

// ---- Checkpoints

/// The sizes of the networks of a custom model.
#[derive(Clone, Copy)]
enum Sizes {
    Decoder(DecoderSizes),
    Generator(GeneratorSizes),
}

/// A checkpoint of a custom model.
#[derive(Clone)]
struct Checkpoint {
    name: String,
    /// Its files, in the order in which its component loads them.
    files: Vec<String>,
    sizes: Sizes,
}

/// What is stored about a trained checkpoint.
struct Stored {
    checkpoint: Checkpoint,
    /// Whether the build ships it, as it does only what every gate promoted.
    shipped: bool,
    /// Whether it is a candidate for the mobile tier.
    mobile: bool,
    /// The allocator peak that its report uses, once one was measured.
    peak: Option<u64>,
}

impl Checkpoint {
    fn mock(name: &str) -> Self {
        let told: Value = serde_json::from_str(&text("tests/fixtures/custom/mocks.json")).unwrap();
        let size = |key: &str| told[name][key].as_u64().unwrap() as usize;
        let (parts, sizes): (&[&str], _) = if name.starts_with("decoder") {
            let sizes = DecoderSizes {
                layers: size("depth"),
                width: size("width"),
                longest: size("longest"),
                ..DecoderSizes::MOBILE
            };
            (&["eye", "step"], Sizes::Decoder(sizes))
        } else {
            let sizes = GeneratorSizes {
                width: 16,
                samples: 512,
                steps: Some(32),
                ..GeneratorSizes::MOBILE
            };
            (&["eye", "painter", "field"], Sizes::Generator(sizes))
        };
        Self {
            name: name.to_owned(),
            files: parts.iter().map(|part| format!("{name}-{part}")).collect(),
            sizes,
        }
    }

    fn slot(&self) -> Slot {
        match self.sizes {
            Sizes::Decoder(_) => Slot::Parametric,
            Sizes::Generator(_) => Slot::SparseView,
        }
    }

    /// The checkpoint as a job names it.
    fn choice(&self) -> ComponentChoice {
        ComponentChoice {
            id: self.name.clone(),
            weights: self.files.clone(),
            without_weight: Some(self.slot().weight_free().to_owned()),
        }
    }

    /// The generator with these weights.
    fn generator(&self, runtime: &Rc<GraphRuntime>) -> Option<GeneratorModel> {
        let Sizes::Generator(sizes) = self.sizes else {
            return None;
        };
        Some(GeneratorModel {
            id: self.name.clone(),
            runtime: Rc::clone(runtime) as _,
            sizes,
        })
    }

    /// The decoder with these weights.
    fn decoder(&self, setup: &Setup, runtime: &Rc<GraphRuntime>) -> Option<DecoderModel> {
        let Sizes::Decoder(sizes) = self.sizes else {
            return None;
        };
        Some(DecoderModel {
            id: self.name.clone(),
            runtime: Rc::clone(runtime) as _,
            sizes,
            grammar: Rc::new(Grammar::read().unwrap()),
            limits: CadLimits::read(&setup.limits).unwrap(),
            parts: ContourParts {
                limits: PartLimits::read(&setup.limits).unwrap(),
                compiler: Rc::new(setup.compiler()),
            },
        })
    }

    /// The checkpoint in its slot.
    fn model(&self, setup: &Setup, runtime: &Rc<GraphRuntime>) -> Rc<dyn ReconstructionModel> {
        match self.generator(runtime) {
            Some(model) => Rc::new(model),
            None => Rc::new(self.decoder(setup, runtime).unwrap()),
        }
    }
}

/// The trained checkpoints that `configs/checkpoints.json` lists, whose files `scripts/fetch_checkpoints.py` fetched. There are none before the first training.
fn trained() -> Vec<Stored> {
    let Some(listed) = file("configs/checkpoints.json") else {
        return Vec::new();
    };
    let listed: Value = serde_json::from_slice(&listed).unwrap();
    let manifest: Value = serde_json::from_str(&text("manifests/deps.json")).unwrap();
    let ships = |name: &Value| {
        let mut entries = manifest["entries"].as_array().unwrap().iter();
        entries.any(|entry| entry["name"] == *name && entry["status"] == "shipped")
    };
    let entries = listed["entries"].as_array().unwrap().iter();
    let stored = entries.map(|entry| {
        let name = entry["name"].as_str().unwrap();
        let result: Value =
            serde_json::from_str(&text(&format!("target/checkpoints/{name}.json"))).unwrap();
        let (mobile, generates) = (result["tier"] == "mobile", result["phase"] == "2");
        let paths = entry["files"].as_array().unwrap().iter();
        let paths = paths.filter_map(|own| own["path"].as_str()?.strip_suffix(".p2sw"));
        Stored {
            checkpoint: Checkpoint {
                name: name.to_owned(),
                files: paths.map(str::to_owned).collect(),
                sizes: match (generates, name.contains("-mobile")) {
                    (true, true) => Sizes::Generator(GeneratorSizes::MOBILE),
                    (true, false) => Sizes::Generator(GeneratorSizes::DESKTOP),
                    (false, true) => Sizes::Decoder(DecoderSizes::MOBILE),
                    (false, false) => Sizes::Decoder(DecoderSizes::DESKTOP),
                },
            },
            shipped: ships(&entry["name"]),
            mobile,
            peak: result["peak"].as_u64(),
        }
    });
    stored.collect()
}

/// The inference runtime of the application on one backend alone, with the log of its dispatches.
fn on(backend: &Rc<dyn ComputeBackend>) -> (Rc<TestEngine>, Rc<GraphRuntime>) {
    let engine = TestEngine::new(&[Rc::clone(backend)], TILE_BYTES, None);
    let runtime = GraphRuntime::new(Rc::clone(&engine) as _, Rc::new(StoredModels));
    (engine, Rc::new(runtime))
}

// ---- Jobs

/// Puts models into the slots of a build beside the components of Phase 1: a decoder for parametric parts, which also answers a failed compilation, and a generator for small sets.
fn filled(
    plain: Setup,
    checkpoints: &[Checkpoint],
    runtime: &Rc<GraphRuntime>,
    wrap: fn(DecoderModel) -> Rc<dyn ReconstructionModel>,
) -> Setup {
    let decoder = checkpoints
        .iter()
        .find_map(|own| own.decoder(&plain, runtime));
    let generator = checkpoints.iter().find_map(|own| own.generator(runtime));
    let own = decoder.clone();
    let mut setup = plain.reroute(move |routes: &mut Routes| {
        routes.parametric.extend(own.clone().map(wrap));
        routes.sparse = generator.clone().map(|own| Rc::new(own) as _);
    });
    if let Some(model) = decoder {
        setup.finish = Some(Rc::new(move |stage, compiler| {
            Rc::new(DecodedStage {
                stage,
                compiler,
                model: model.clone(),
            })
        }));
    }
    let names = checkpoints.iter().flat_map(|own| &own.files);
    setup.anchors = names.map(|name| anchor(name)).collect();
    setup
}

const KNOWN: &str = "decoder-known";
const BALL: &str = "generator-ball";

/// A build with a mock decoder and the mock generator on the processor.
fn build(decoder: &str, changes: &[(&str, f64)]) -> Setup {
    let checkpoints = [decoder, BALL].map(Checkpoint::mock);
    let runtime = Rc::new(graph_runtime());
    filled(Setup::with(changes), &checkpoints, &runtime, |own| {
        Rc::new(own)
    })
}

fn mock(name: &str) -> ComponentChoice {
    Checkpoint::mock(name).choice()
}

/// Starts a job with a custom model in the slot of the third stage. A decoder answers the fourth one too.
fn begin(setup: &Setup, mut given: Given, chosen: ComponentChoice) -> Bench {
    let names = chosen.weights.clone();
    given.components = BTreeMap::from([(StageKind::Reconstruction, chosen.clone())]);
    if chosen.without_weight.as_deref() == Some(Slot::Parametric.weight_free()) {
        given.components.insert(StageKind::Solidification, chosen);
    }
    let bench = Bench::new(setup);
    bench.submit(&given);
    for name in names {
        pollster::block_on(async {
            let queue = bench.orchestrator.queue().await.unwrap();
            let own = &bench.orchestrator;
            own.download(&Files, &queue, &bench.job, &name)
                .await
                .unwrap();
        });
    }
    bench
}

/// The solid that the mock decoder tells.
fn told() -> Solid {
    without(cuboid([0.0; 3], SIDES), rod(2, [0.0; 3], 15.0))
}

/// One photograph from above, or from aside.
fn seen(oblique: bool) -> Vec<Photo> {
    let from = if oblique {
        [90.0, -120.0, 170.0]
    } else {
        [0.0, -0.01, 230.0]
    };
    let camera = towards(from, [0.0; 3], FILM, SMALL);
    vec![photograph("part", &told(), camera, SMALL, Some(FILM))]
}

fn part(bench: &Bench) -> ParametricRepresentation {
    let ReconstructedShape::Parametric(part) = bench.reconstructed().shape else {
        panic!("{}", bench.failure());
    };
    bench.read(part)
}

/// Runs a job whose networks may wait for a device.
async fn ran(bench: &Bench) -> JobState {
    bench.host.on_device.set(true);
    bench.orchestrator.run(&bench.job).await.unwrap()
}

// ---- The cases

/// `A-095`: the user's depth is asked for, and the part has it along its third axis. A decoder that misses it ends in a diagnostic.
pub fn decoder_depth() {
    let setup = build(KNOWN, &[]);
    // Without a depth the user is asked, and nothing is exported.
    let bench = begin(&setup, Given::parametric(&seen(true), None), mock(KNOWN));
    bench.run();
    let asked = bench.job.manifest();
    assert_ne!(asked.state, JobState::Completed);
    assert!(
        format!("{:?}", bench.offers()).contains(&format!("{:?}", Question::ExtrusionDepth)),
        "{:?} {}",
        bench.offers(),
        bench.failure()
    );
    assert!(bench.exported().is_none());
    // The third axis of the part is the one of the depth, however the photograph was taken.
    for oblique in [false, true] {
        for depth in [SIDES[2], 12.0] {
            let given = Given::parametric(&seen(oblique), Some(depth));
            let bench = begin(&setup, given, mock(KNOWN));
            bench.run();
            let sides = bench.bounds();
            assert!(near(sides[2], depth, 1e-6), "{sides:?} {depth}");
            assert!(near(sides[0], 2.0 * depth, 1e-6), "{sides:?} {depth}");
        }
    }
    // A decoder that goes by another depth fails, since no further decode is allowed.
    let plain = Setup::with(&[("repair_retries_max", 0.0)]);
    let own = [Checkpoint::mock(KNOWN)];
    let setup = filled(plain, &own, &Rc::new(graph_runtime()), |own| {
        Rc::new(Heedless(own))
    });
    let given = Given::parametric(&seen(true), Some(SIDES[2]));
    let bench = begin(&setup, given, mock(KNOWN));
    assert_eq!(bench.run(), JobState::Failed);
    assert!(bench.exported().is_none());
    let reason = bench.failure();
    assert!(reason.contains("where the user gave 30"), "{reason}");
}

/// A decoder that goes by twice the depth that the user gave.
struct Heedless(DecoderModel);

impl Component for Heedless {
    fn info(&self) -> ComponentInfo {
        self.0.info()
    }
}

impl ReconstructionModel for Heedless {
    fn routes(&self) -> &[Route] {
        self.0.routes()
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            let mut choices = read_artefact(context, views.choices.unwrap()).await?;
            choices.extrusion_depth = choices.extrusion_depth.map(|depth| 2.0 * depth);
            let views = ReconstructionViews {
                choices: Some(write_artefact(context, &choices).await?),
                ..views.clone()
            };
            self.0.reconstruct(context, &views, seed).await
        })
    }
}

/// `A-085`: on the processor and on every device, the first decode and a repair retry hold only tokens that may follow, although the network scores others above them. One that never ends stops at the most features.
pub async fn grammar_masking(place: &Place) {
    let cpu: Rc<dyn ComputeBackend> = Rc::new(CpuBackend::new());
    for backend in std::iter::once(&cpu).chain(&place.devices) {
        let id = backend.info().id;
        let (engine, runtime) = on(backend);
        let given = Given {
            backend: Some(id.clone()),
            ..Given::parametric(&seen(true), Some(SIDES[2]))
        };
        let started = |name: &str, changes: &[(&str, f64)]| {
            let own = [Checkpoint::mock(name)];
            let setup = filled(Setup::with(changes), &own, &runtime, |own| Rc::new(own));
            begin(&setup, given.clone(), mock(name))
        };
        let bench = started(KNOWN, &[]);
        ran(&bench).await;
        // The mock scores another start above every token that may follow, so only the mask lets a part come out.
        let part = part(&bench);
        assert_eq!(part.features.len(), 1, "{id}");
        let FeatureOperation::Extrusion { sketch, .. } = &part.features[0].operation else {
            panic!("{id}: {part:?}");
        };
        let curves = (sketch.outer.curves(), sketch.inner.len());
        assert_eq!(curves, (4, 1), "{id}");
        // The likeliest part has its hole across its edge. Each retry draws other tokens, and the mask still bars every other start.
        let bench = started("decoder-mending", &[]);
        ran(&bench).await;
        let mended = bench.has(StageKind::Solidification);
        assert!(mended, "{id}: {}", bench.failure());
        let sides = bench.bounds();
        assert!(near(sides[2], SIDES[2], 1e-6), "{id}: {sides:?}");
        // Without a retry the first decode stands, and its failure is told.
        let bench = started("decoder-mending", &[("repair_retries_max", 0.0)]);
        assert_eq!(ran(&bench).await, JobState::Failed, "{id}");
        assert!(!bench.has(StageKind::Solidification), "{id}");
        let reason = bench.failure();
        assert!(reason.contains("feature-1"), "{id}: {reason}");
        assert!(engine.ran_only_on(&id), "{id}: {:?}", engine.asked);
    }
    // One that repeats a valid feature stops at the limit, at its default and at another value.
    for most in [limit("features_max", "features"), 40.0] {
        let setup = build("decoder-endless", &[("features_max", most)]);
        let given = Given::parametric(&seen(true), Some(SIDES[2]));
        let own = mock("decoder-endless");
        let bench = begin(&setup, given, own);
        assert_eq!(bench.run(), JobState::Failed);
        let wanted = format!("more than {most} features");
        assert!(bench.failure().contains(&wanted), "{}", bench.failure());
    }
}

/// `A-033`: single-view, multi-view and hybrid jobs reach the decoder, and their reports name it.
pub fn parametric_dispatch() {
    let setup = build(KNOWN, &[]);
    let lineage = |bench: &Bench| bench.route_report().components;
    let bench = begin(
        &setup,
        Given::parametric(&seen(true), Some(SIDES[2])),
        mock(KNOWN),
    );
    bench.run();
    assert_eq!(lineage(&bench), [KNOWN], "{}", bench.failure());
    // Several photographs all condition the decoder.
    let photos = round(&told(), &ring(4));
    let bench = begin(
        &setup,
        Given::parametric(&photos, Some(SIDES[2])),
        mock(KNOWN),
    );
    bench.run();
    let report = bench.route_report();
    assert_eq!(report.components, [KNOWN]);
    assert_eq!(report.views.len(), 4);
    let conditioned =
        |used: &core_contracts::choices::ViewUse| used.status == ViewStatus::Conditioned;
    assert!(report.views.iter().all(conditioned), "{report:?}");
    // The marked part of a hybrid goes to the decoder.
    let organic = ball([0.0, 0.0, 30.0], 18.0);
    let whole = both(Rc::clone(&organic), told());
    let camera = towards([90.0, -120.0, 170.0], [0.0; 3], FILM, SMALL);
    let photo = photograph("hybrid", &whole, camera, SMALL, Some(FILM));
    let (own, other) = (
        depths(&told(), &photo.camera, photo.size),
        depths(&organic, &photo.camera, photo.size),
    );
    let marked = own.iter().zip(&other).map(|(own, other)| {
        if own.is_finite() && own <= other {
            255
        } else {
            0
        }
    });
    let mut given = Given {
        mode: Some(JobMode::Hybrid),
        ..Given::organic(&[photo])
    };
    given.regions = vec![(0, Rc::new(marked.collect()))];
    given.choices.extrusion_depth = Some(SIDES[2]);
    let bench = begin(&build(KNOWN, &[]), given, mock(KNOWN));
    bench.view(StageKind::Reconstruction);
    let report = bench.route_report();
    assert!(
        report.components.iter().any(|own| own == KNOWN),
        "{report:?} {}",
        bench.failure()
    );
    assert_eq!(report.components.len(), 2);
    assert!(bench.reconstructed().part.is_some());
}

/// `A-008`: a small set reaches the generator, and the report names it.
pub fn sparse_dispatch() {
    let setup = build(KNOWN, &[]);
    let photos = round(&ball([0.0; 3], 25.0), &ring(4));
    let own = mock(BALL);
    let bench = begin(&setup, Given::organic(&photos).by(Route::SparseView), own);
    bench.run();
    let report = bench.route_report();
    assert_eq!(report.components, [BALL], "{}", bench.failure());
    let sides = bench.bounds();
    assert!(
        near(sides[0], sides[1], 0.05) && near(sides[1], sides[2], 0.05),
        "{sides:?}"
    );
}

/// `A-040`: what either model makes is tagged as inferred.
pub fn generated_is_inferred() {
    let setup = build(KNOWN, &[]);
    let photos = round(&ball([0.0; 3], 25.0), &ring(4));
    let organic = mock(BALL);
    let jobs = [
        (Given::organic(&photos).by(Route::SparseView), organic),
        (Given::parametric(&seen(true), Some(SIDES[2])), mock(KNOWN)),
    ];
    for (given, chosen) in jobs {
        let bench = begin(&setup, given, chosen);
        bench.run();
        // What no region lists is inferred too.
        let made = bench.read(bench.reconstructed().provenance);
        let solid = bench.read(bench.solidified().provenance);
        for tags in [made, solid] {
            let mut regions = tags.regions.iter();
            assert!(
                regions.all(|region| region.tag == ProvenanceTag::Inferred),
                "{tags:?}"
            );
        }
    }
}

/// The table of a build whose manifest ships a mock checkpoint in each slot of the custom models for each of `tiers`.
fn shipping(tiers: &[&str]) -> SlotTable {
    let mut manifest: Value = serde_json::from_str(&text("manifests/deps.json")).unwrap();
    let entries = manifest["entries"].as_array_mut().unwrap();
    for tier in tiers {
        for (kind, checkpoint) in [("decoder", KNOWN), ("generator", BALL)] {
            let files = Checkpoint::mock(checkpoint).files;
            entries.push(json!({
                "name": format!("mock-{kind}-{tier}"), "kind": "weight", "status": "shipped", "delivery": "on-demand", "files": files,
            }));
        }
    }
    let shipped = entries.iter().filter_map(|entry| {
        let name = entry["name"].as_str()?;
        let (kind, tier) = name.strip_prefix("mock-")?.split_once('-')?;
        let files = entry["files"].as_array()?.iter();
        (entry["status"] == "shipped").then(|| Shipped {
            id: name.to_owned(),
            slot: match kind {
                "decoder" => Slot::Parametric,
                _ => Slot::SparseView,
            },
            role: match tier {
                "larger" => Role::Default,
                _ => Role::Alternative,
            },
            score: 0.0,
            barred: BTreeSet::new(),
            forms: vec![Form {
                precision: Precision::Fp16,
                weights: files
                    .filter_map(|own| Some(own.as_str()?.to_owned()))
                    .collect(),
                peak: 1,
            }],
        })
    });
    SlotTable {
        shipped: shipped.collect(),
    }
}

/// `A-070`: with nothing configured, a host takes the larger checkpoint of a build, or the mobile one where only that is shipped, or the route of Phase 1. A mobile browser never takes the larger one.
pub fn tier_selection(place: &Place) {
    for (slot, kind, phase_1) in [
        (Slot::SparseView, "generator", "silhouette-carving"),
        (Slot::Parametric, "decoder", "contour-extrusion"),
    ] {
        let runs = |shipped: &[&str], tier| {
            let own = shipping(shipped).on(tier);
            own.fill(slot, None, Precision::Fp16, u64::MAX).choice.id
        };
        let [larger, mobile] = ["larger", "mobile"].map(|tier| format!("mock-{kind}-{tier}"));
        assert_eq!(runs(&["larger", "mobile"], Tier::Larger), larger);
        assert_eq!(runs(&["larger", "mobile"], Tier::Mobile), mobile);
        for tier in [Tier::Larger, Tier::Mobile] {
            assert_eq!(runs(&["mobile"], tier), mobile);
            assert_eq!(runs(&[], tier), phase_1);
        }
        assert_eq!(runs(&["larger"], Tier::Mobile), phase_1);
        let own = match place.tier {
            Tier::Larger => larger,
            Tier::Mobile => mobile,
        };
        assert_eq!(runs(&["larger", "mobile"], place.tier), own);
    }
}

/// `A-007`: the same build runs the component of Phase 1 or a custom checkpoint in its slot, as the job names it.
pub fn slot_swap() {
    let setup = build(KNOWN, &[]);
    let photos = seen(true);
    // The same build runs the component of Phase 1 unless the job names the other.
    let given = Given::parametric(&photos, Some(SIDES[2]));
    let plain = Bench::new(&setup);
    plain.submit(&given);
    plain.view(StageKind::Reconstruction);
    assert_eq!(plain.route_report().components, ["contour-extrusion"]);
    let swapped = begin(&setup, given, mock(KNOWN));
    swapped.view(StageKind::Reconstruction);
    assert_eq!(swapped.route_report().components, [KNOWN]);
    // A generator takes small sets wherever the build has one.
    let set = round(&ball([0.0; 3], 25.0), &ring(4));
    let given = Given::organic(&set).by(Route::SparseView);
    let plain = Bench::new(&Setup::new());
    plain.submit(&given);
    plain.view(StageKind::Reconstruction);
    assert_ne!(plain.route_report().components, [BALL]);
    let own = mock(BALL);
    let swapped = begin(&setup, given, own);
    swapped.view(StageKind::Reconstruction);
    assert_eq!(swapped.route_report().components, [BALL]);
    // So does each checkpoint that the build ships.
    let runtime = Rc::new(graph_runtime());
    for own in trained().into_iter().filter(|own| own.shipped) {
        let own = own.checkpoint;
        let given = match own.slot() {
            Slot::SparseView => Given::organic(&set).by(Route::SparseView),
            _ => Given::parametric(&photos, Some(SIDES[2])),
        };
        let build = filled(Setup::new(), std::slice::from_ref(&own), &runtime, |own| {
            Rc::new(own)
        });
        let swapped = begin(&build, given, own.choice());
        swapped.view(StageKind::Reconstruction);
        assert_eq!(swapped.route_report().components, [own.name]);
    }
    // Neither is offered under another major version of its contract.
    let mut catalogue = Catalogue::default();
    for model in [
        Checkpoint::mock(KNOWN).model(&setup, &runtime),
        Checkpoint::mock(BALL).model(&setup, &runtime),
    ] {
        catalogue.reconstruction_model(Rc::clone(&model)).unwrap();
        let refused = catalogue.reconstruction_model(Rc::new(Later(model)));
        assert!(
            matches!(refused, Err(ComponentError::Version(_))),
            "{refused:?}"
        );
    }
}

/// A model that was built against the next major version of its contract.
struct Later(Rc<dyn ReconstructionModel>);

impl Component for Later {
    fn info(&self) -> ComponentInfo {
        let own = self.0.info();
        ComponentInfo {
            contract: ContractVersion::new(own.contract.major + 1, 0),
            ..own
        }
    }
}

impl ReconstructionModel for Later {
    fn routes(&self) -> &[Route] {
        self.0.routes()
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        self.0.reconstruct(context, views, seed)
    }
}

/// `A-026`: `wgpu` runs every kernel of each trained checkpoint, or of a mock one, with no other backend beside it.
pub async fn kernels_on_gpu(place: &Place) {
    let Some(portable) = &place.portable else {
        return;
    };
    let mut checkpoints: Vec<_> = trained().into_iter().map(|own| own.checkpoint).collect();
    if checkpoints.is_empty() {
        checkpoints = [KNOWN, BALL].map(Checkpoint::mock).to_vec();
    }
    // What another test ran before counts for nothing here.
    drop(portable.take_dispatched());
    for name in checkpoints.iter().flat_map(|own| &own.files) {
        let (engine, runtime) = on(&(Rc::clone(portable) as _));
        let bytes = weight(name);
        let networks = graphs(&bytes).unwrap();
        assert!(!networks.is_empty(), "{name} holds no network");
        let context = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, CHUNK).on(WGPU);
        context.give_weight(name, &bytes);
        drop(bytes);
        for network in networks {
            let inputs = network.inputs.iter().map(|port| {
                let count: u64 = port.shape.iter().product();
                let tensor = Tensor {
                    shape: port.shape.clone(),
                    values: vec![0.5; count as usize],
                };
                (port.name.as_str(), tensor)
            });
            let inputs: Vec<_> = inputs.collect();
            let lease = context.model_slot(name).unwrap();
            let model = runtime.load(&context, name, lease).await.unwrap();
            let outputs = model.run(&context, &inputs).await;
            let left = engine.asked.left.borrow().clone();
            let outputs =
                outputs.unwrap_or_else(|error| panic!("{name}: {error:?} after {left:?}"));
            let mut values = outputs.iter().flat_map(|(_, own)| &own.values);
            assert!(values.all(|own| own.is_finite()), "{name}");
        }
        // The device's own log, beside what the runtime asked for.
        let dispatched: BTreeSet<String> = portable.take_dispatched().into_iter().collect();
        let asked = engine.asked.ran.borrow();
        let asked: BTreeSet<String> = asked.keys().map(|(_, kernel)| kernel.clone()).collect();
        assert!(!asked.is_empty() && engine.ran_only_on(WGPU), "{name}");
        assert_eq!(dispatched, asked, "{name}");
        report(&format!("{name} ran {dispatched:?} on {WGPU}"));
    }
}

/// The bytes of a chunk of the store.
const CHUNK: usize = 4 << 20;
/// The sides of the largest photograph of the held-out splits of each phase, by the slot of its models.
const LARGEST: [(Slot, [usize; 2]); 2] = [
    (Slot::SparseView, [256, 256]),
    (Slot::Parametric, [4032, 3024]),
];

/// A mock decoder with one more tensor, which makes it as large as a mobile checkpoint may be.
fn heavy() -> (Checkpoint, Vec<Vec<u8>>) {
    let own = Checkpoint::mock(KNOWN);
    let mut files: Vec<Vec<u8>> = own.files.iter().map(|name| weight(name)).collect();
    let small: usize = files.iter().map(Vec::len).sum();
    // What the header and the alignment of one more tensor take is less than a row.
    const COLUMNS: u32 = 1 << 20;
    let row = WeightPrecision::Fp16.row_bytes(COLUMNS);
    let most = limit("mobile_weight_max", "bytes") as u64;
    let rows = (most - small as u64) / row - 1;
    let filler = vec![0; (rows * row) as usize];
    let step = files.pop().unwrap();
    let header = Header::length(&step).unwrap() as usize;
    let header = Header::read(&step[..header], step.len() as u64).unwrap();
    let held = header.tensors.iter().map(|own| {
        let bytes = own.range(&(0..own.rows));
        (own.clone(), &step[bytes.start as usize..bytes.end as usize])
    });
    let more = Rows {
        name: "filler".to_owned(),
        precision: WeightPrecision::Fp16,
        rows: rows as u32,
        columns: COLUMNS,
        offset: 0,
    };
    let tensors: Vec<_> = held.chain([(more, filler.as_slice())]).collect();
    files.push(write(&tensors, VERSION).unwrap());
    (own, files)
}

/// The most bytes that a checkpoint takes at once with all of its files resident, on as many photographs as it looks at, each as large as the largest one (`A-155`).
fn peak(own: &Checkpoint, files: Vec<Vec<u8>>) -> u64 {
    let context = Memory::new(MemoryTier::Balanced, QualityTier::Balanced, CHUNK);
    let resident: usize = files.iter().map(Vec::len).sum();
    for (name, bytes) in own.files.iter().zip(files) {
        context.give_weight(name, &bytes);
    }
    let size = LARGEST.iter().find(|(slot, _)| *slot == own.slot());
    let [width, height] = size.unwrap().1;
    // A bright square that fills the middle of the photograph.
    let inside = |at: usize| {
        let place = [at % width, at / width];
        let middle = |at: usize, side: usize| at >= side / 4 && at < side * 3 / 4;
        middle(place[0], width) && middle(place[1], height)
    };
    let coverage: Vec<u8> = (0..width * height)
        .map(|at| u8::from(inside(at)) * 255)
        .collect();
    let pixels: Vec<u8> = coverage.iter().flat_map(|own| [*own; 3]).collect();
    let pixels = context.put(&pixels).unwrap();
    let coverage = ArrayRef {
        address: context.put(&coverage).unwrap(),
        element: ElementType::U8,
        shape: vec![height as u64, width as u64],
    };
    let (mut images, mut masks) = (Vec::new(), Vec::new());
    for at in 0..VIEWS {
        let image = context.put(format!("photo {at}").as_bytes()).unwrap();
        context.pixels.borrow_mut().insert(image, pixels);
        let raw = RawInput {
            image,
            display_name: format!("photo {at}"),
            width: width as u32,
            height: height as u32,
            focal_length_px: None,
            subject_distance_m: None,
        };
        images.push(context.store(&raw).unwrap());
        let coverage = coverage.clone();
        masks.push(context.store(&Mask { image, coverage }).unwrap());
    }
    let choices = UserChoices {
        extrusion_depth: Some(SIDES[2]),
        ..UserChoices::default()
    };
    let views = ReconstructionViews {
        images,
        masks,
        poses: None,
        priors: Vec::new(),
        choices: Some(context.store(&choices).unwrap()),
        calibration: None,
    };
    let model = own.model(&Setup::new(), &Rc::new(graph_runtime()));
    let work = || finish(model.reconstruct(&context, &views, 0)).unwrap();
    let (made, most) = counting::most(work);
    // What a trained decoder makes of a square need not be a part.
    assert!(
        matches!(made, Ok(_) | Err(StageError::Diagnosed(_))),
        "{}: {made:?}",
        own.name
    );
    (resident + most) as u64
}

/// How many photographs a custom model looks at.
const VIEWS: usize = DecoderSizes::MOBILE.views;

/// `A-155`: the allocator peak of each mobile candidate is no more than the one that its report uses, which promotes none above the cap. Without a candidate, that of a mock one just below the largest weight stays within the cap.
pub fn mobile_peak() {
    let cap = limit("inflight_cap", "bytes") as u64;
    let mobile: Vec<Stored> = trained().into_iter().filter(|own| own.mobile).collect();
    if !mobile.is_empty() {
        let told: Value = serde_json::from_str(&text("reports/custom_models.json")).unwrap();
        for Stored {
            checkpoint, peak, ..
        } in &mobile
        {
            let name = &checkpoint.name;
            let mut listed = told["checkpoints"].as_object().unwrap().values();
            let own = listed.find(|own| own["name"] == **name).unwrap();
            assert_eq!(own["peak"].as_u64(), *peak, "{name}");
            // One as it was before reinforcement learning is no candidate, and no gate is told of it.
            if own["status"] == "baseline" {
                continue;
            }
            let missed = own["missed"].as_array().unwrap();
            let above = peak.is_none_or(|peak| peak > cap);
            let reason = |reason: &Value| reason.as_str().unwrap().starts_with("inflight_cap");
            assert_eq!(missed.iter().any(reason), above, "{name}: {missed:?}");
            assert!(!above || own["status"] == "not promoted", "{name}");
        }
    }
    for Stored {
        checkpoint,
        peak: stored,
        ..
    } in &mobile
    {
        let files = checkpoint.files.iter().map(|name| weight(name)).collect();
        let found = peak(checkpoint, files);
        report(&format!("{} holds {found} bytes at most", checkpoint.name));
        if let Some(stored) = stored {
            let name = &checkpoint.name;
            assert!(
                found <= *stored,
                "{name}: {found} bytes, of {stored} stored"
            );
        }
    }
    if mobile.is_empty() {
        let (own, files) = heavy();
        let bytes: usize = files.iter().map(Vec::len).sum();
        let most = limit("mobile_weight_max", "bytes");
        let share = bytes as f64 / most;
        assert!(share > 0.98 && share <= 1.0, "the mock has {bytes} bytes");
        let found = peak(&own, files);
        report(&format!("a mock of {bytes} bytes holds {found} at most"));
        assert!(found > bytes as u64 && found <= cap, "{found} bytes");
    }
}
