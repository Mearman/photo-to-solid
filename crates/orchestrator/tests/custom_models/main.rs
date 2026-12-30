//! The custom models in the application's own pipeline, with the mock checkpoints that `training/make_mocks.py` writes: the suite `runtime` of T-009 on native hosts.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

// The Phase 1 suite shares its bench, of which this one uses parts.
#[allow(dead_code)]
#[path = "../phase1_e2e/bench.rs"]
mod bench;

use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::digest::{Digest, Sha256};
use artefact_store::store::WeightAnchor;
use cad_ir::decoder::{DecodedStage, DecoderModel, DecoderSizes};
use cad_ir::grammar::Grammar;
use cad_ir::parts::{ContourParts, PartLimits};
use cad_ir::settings::CadLimits;
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::choices::Question;
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ReconstructionModel, ReconstructionViews,
};
use core_contracts::names::{JobMode, JobState, ProvenanceTag, Route, StageKind, ViewStatus};
use core_contracts::schema::{FeatureOperation, ParametricRepresentation};
use core_contracts::stage::{
    ComponentChoice, ReconstructedShape, ReconstructionOutput, StageContext,
};
use core_contracts::version::ContractVersion;
use measured_recon::camera::Camera;
use orchestrator::components::{Catalogue, ComponentError};
use orchestrator::generator::{GeneratorModel, GeneratorSizes};
use orchestrator::governor::Precision;
use orchestrator::reconstruction::Routes;
use orchestrator::registry::{Body, DownloadError, Registry};
use orchestrator::slots::{Form, Role, Shipped, Slot, SlotTable, Tier};
use recon_testkit::networks::graph_runtime;
use recon_testkit::scene::around;

use bench::*;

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

fn file(name: &str) -> Vec<u8> {
    std::fs::read(root().join(format!("tests/fixtures/custom/{name}.p2sw"))).unwrap()
}

fn anchor(name: &str) -> WeightAnchor {
    let size = limit("store_chunk_max", "bytes") as usize;
    let digest = |chunk: &[u8]| {
        ContentAddress::from_digest(pollster::block_on(Sha256.digest(chunk)).unwrap())
    };
    WeightAnchor {
        identifier: name.to_owned(),
        chunks: file(name).chunks(size).map(digest).collect(),
    }
}

/// The mock files, as a registry serves them.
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
        let body: Box<dyn Body> = Box::new(Whole(Some(file(name))));
        Box::pin(std::future::ready(Ok(body)))
    }
}

/// The files of a mock checkpoint, in the order in which its component loads them.
fn files(checkpoint: &str) -> Vec<String> {
    let parts: &[&str] = if checkpoint.starts_with("decoder") {
        &["eye", "step"]
    } else {
        &["eye", "painter", "field"]
    };
    parts
        .iter()
        .map(|part| format!("{checkpoint}-{part}"))
        .collect()
}

fn choice(id: &str, checkpoint: &str, slot: Slot) -> ComponentChoice {
    ComponentChoice {
        id: id.to_owned(),
        weights: files(checkpoint),
        without_weight: Some(slot.weight_free().to_owned()),
    }
}

/// The sizes of the network of a mock decoder.
fn sizes(checkpoint: &str) -> DecoderSizes {
    let told: serde_json::Value =
        serde_json::from_str(&text("tests/fixtures/custom/mocks.json")).unwrap();
    let size = |key: &str| told[checkpoint][key].as_u64().unwrap() as usize;
    DecoderSizes {
        layers: size("depth"),
        width: size("width"),
        longest: size("longest"),
        ..DecoderSizes::MOBILE
    }
}

fn decoder(setup: &Setup, checkpoint: &str) -> DecoderModel {
    DecoderModel {
        id: "mock-decoder".to_owned(),
        runtime: Rc::new(graph_runtime()),
        sizes: sizes(checkpoint),
        grammar: Rc::new(Grammar::read().unwrap()),
        limits: CadLimits::read(&setup.limits).unwrap(),
        parts: ContourParts {
            limits: PartLimits::read(&setup.limits).unwrap(),
            compiler: Rc::new(setup.compiler()),
        },
    }
}

fn generator() -> GeneratorModel {
    GeneratorModel {
        id: "mock-generator".to_owned(),
        runtime: Rc::new(graph_runtime()),
        sizes: GeneratorSizes {
            width: 16,
            samples: 512,
            steps: Some(32),
            ..GeneratorSizes::MOBILE
        },
    }
}

/// A build whose parametric slot holds a mock decoder beside the component of Phase 1, and whose slot for small sets holds the mock generator.
fn build(checkpoint: &'static str, changes: &[(&str, f64)]) -> Setup {
    let plain = Setup::with(changes);
    let own = plain.clone();
    let mut setup = plain.reroute(move |routes: &mut Routes| {
        routes.parametric.push(Rc::new(decoder(&own, checkpoint)));
        routes.sparse = Some(Rc::new(generator()));
    });
    let own = setup.clone();
    setup.finish = Some(Rc::new(move |stage, compiler| {
        Rc::new(DecodedStage {
            stage,
            compiler,
            model: decoder(&own, checkpoint),
        })
    }));
    let names = files(checkpoint).into_iter().chain(files("generator-ball"));
    setup.anchors = names.map(|name| anchor(&name)).collect();
    setup
}

/// Starts a job with a custom model in the slot of the third stage. A decoder answers the fourth one too.
fn begin(setup: &Setup, mut given: Given, chosen: ComponentChoice) -> Bench {
    let names = chosen.weights.clone();
    given.components = BTreeMap::from([(StageKind::Reconstruction, chosen.clone())]);
    if chosen.id == "mock-decoder" {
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

const KNOWN: &str = "decoder-known";

fn decoded() -> ComponentChoice {
    choice("mock-decoder", KNOWN, Slot::Parametric)
}

#[test]
fn decoder_depth() {
    let setup = build(KNOWN, &[]);
    // Without a depth the user is asked, and nothing is exported.
    let bench = begin(&setup, Given::parametric(&seen(true), None), decoded());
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
            let bench = begin(&setup, given, decoded());
            bench.run();
            let sides = bench.bounds();
            assert!(near(sides[2], depth, 1e-6), "{sides:?} {depth}");
            assert!(near(sides[0], 2.0 * depth, 1e-6), "{sides:?} {depth}");
        }
    }
}

#[test]
fn grammar_masking() {
    let setup = build(KNOWN, &[]);
    let given = Given::parametric(&seen(true), Some(SIDES[2]));
    let bench = begin(&setup, given, decoded());
    bench.run();
    // The mock scores another start above every token that may follow, so only the mask lets a part come out.
    let part = part(&bench);
    assert_eq!(part.features.len(), 1);
    let FeatureOperation::Extrusion { sketch, .. } = &part.features[0].operation else {
        panic!("{part:?}");
    };
    assert_eq!((sketch.outer.curves(), sketch.inner.len()), (4, 1));
}

#[test]
fn endless_decoder() {
    // One that repeats a valid feature stops at the limit, at its default and at another value.
    for most in [limit("features_max", "features"), 40.0] {
        let setup = build("decoder-endless", &[("features_max", most)]);
        let given = Given::parametric(&seen(true), Some(SIDES[2]));
        let own = choice("mock-decoder", "decoder-endless", Slot::Parametric);
        let bench = begin(&setup, given, own);
        assert_eq!(bench.run(), JobState::Failed);
        let wanted = format!("more than {most} features");
        assert!(bench.failure().contains(&wanted), "{}", bench.failure());
    }
}

#[test]
fn parametric_dispatch() {
    let setup = build(KNOWN, &[]);
    let lineage = |bench: &Bench| bench.route_report().components;
    let bench = begin(
        &setup,
        Given::parametric(&seen(true), Some(SIDES[2])),
        decoded(),
    );
    bench.run();
    assert_eq!(lineage(&bench), ["mock-decoder"], "{}", bench.failure());
    // Several photographs all condition the decoder.
    let photos = round(&told(), &ring(4));
    let bench = begin(
        &setup,
        Given::parametric(&photos, Some(SIDES[2])),
        decoded(),
    );
    bench.run();
    let report = bench.route_report();
    assert_eq!(report.components, ["mock-decoder"]);
    assert_eq!(report.views.len(), 4);
    let conditioned =
        |used: &core_contracts::choices::ViewUse| used.status == ViewStatus::Conditioned;
    assert!(report.views.iter().all(conditioned), "{report:?}");
}

#[test]
fn sparse_dispatch() {
    let setup = build(KNOWN, &[]);
    let photos = round(&ball([0.0; 3], 25.0), &ring(4));
    let own = choice("mock-generator", "generator-ball", Slot::SparseView);
    let bench = begin(&setup, Given::organic(&photos).by(Route::SparseView), own);
    bench.run();
    let report = bench.route_report();
    assert_eq!(report.components, ["mock-generator"], "{}", bench.failure());
    let sides = bench.bounds();
    assert!(
        near(sides[0], sides[1], 0.05) && near(sides[1], sides[2], 0.05),
        "{sides:?}"
    );
}

#[test]
fn generated_is_inferred() {
    let setup = build(KNOWN, &[]);
    let photos = round(&ball([0.0; 3], 25.0), &ring(4));
    let organic = choice("mock-generator", "generator-ball", Slot::SparseView);
    let jobs = [
        (Given::organic(&photos).by(Route::SparseView), organic),
        (Given::parametric(&seen(true), Some(SIDES[2])), decoded()),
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

/// A build that ships the given tiers of both custom models.
fn shipping(tiers: &[(&str, Role)]) -> SlotTable {
    let slots = [Slot::SparseView, Slot::Parametric];
    let entry = |slot, (name, role): &(&str, Role)| Shipped {
        id: (*name).to_owned(),
        slot,
        role: *role,
        score: 0.0,
        forms: vec![Form {
            precision: Precision::Fp16,
            weights: vec![format!("{name}@fp16")],
            peak: 1,
        }],
    };
    let shipped = slots
        .iter()
        .flat_map(|slot| tiers.iter().map(|tier| entry(*slot, tier)));
    SlotTable {
        shipped: shipped.collect(),
    }
}

#[test]
fn tier_selection() {
    let (larger, mobile) = (("larger", Role::Default), ("mobile", Role::Alternative));
    let runs = |table: &SlotTable, tier, slot| {
        let own = table.on(tier);
        own.fill(slot, None, Precision::Fp16, u64::MAX).choice.id
    };
    for slot in [Slot::SparseView, Slot::Parametric] {
        let both = shipping(&[larger, mobile]);
        assert_eq!(runs(&both, Tier::Larger, slot), "larger");
        assert_eq!(runs(&both, Tier::Mobile, slot), "mobile");
        let only = shipping(&[mobile]);
        assert_eq!(runs(&only, Tier::Larger, slot), "mobile");
        assert_eq!(runs(&only, Tier::Mobile, slot), "mobile");
        let alone = shipping(&[larger]);
        assert_eq!(runs(&alone, Tier::Mobile, slot), slot.weight_free());
        let none = shipping(&[]);
        assert_eq!(runs(&none, Tier::Larger, slot), slot.weight_free());
    }
}

#[test]
fn repair_retry() {
    // The likeliest part has its hole across its edge. Each retry draws other tokens, and the mask still bars every other start.
    let own = choice("mock-decoder", "decoder-mending", Slot::Parametric);
    let given = Given::parametric(&seen(true), Some(SIDES[2]));
    let bench = begin(&build("decoder-mending", &[]), given.clone(), own.clone());
    bench.run();
    assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
    let sides = bench.bounds();
    assert!(near(sides[2], SIDES[2], 1e-6), "{sides:?}");
    // Without a retry the first decode stands, and its failure is told.
    let bench = begin(
        &build("decoder-mending", &[("repair_retries_max", 0.0)]),
        given,
        own,
    );
    assert_eq!(bench.run(), JobState::Failed);
    assert!(!bench.has(StageKind::Solidification));
    assert!(bench.failure().contains("feature-1"), "{}", bench.failure());
}

#[test]
fn slot_swap() {
    let setup = build(KNOWN, &[]);
    let photos = seen(true);
    // The same build runs the component of Phase 1 unless the job names the other.
    let given = Given::parametric(&photos, Some(SIDES[2]));
    let plain = Bench::new(&setup);
    plain.submit(&given);
    plain.view(StageKind::Reconstruction);
    assert_eq!(plain.route_report().components, ["contour-extrusion"]);
    let swapped = begin(&setup, given, decoded());
    swapped.view(StageKind::Reconstruction);
    assert_eq!(swapped.route_report().components, ["mock-decoder"]);
    // A generator takes small sets wherever the build has one.
    let set = round(&ball([0.0; 3], 25.0), &ring(4));
    let given = Given::organic(&set).by(Route::SparseView);
    let plain = Bench::new(&Setup::new());
    plain.submit(&given);
    plain.view(StageKind::Reconstruction);
    assert_ne!(plain.route_report().components, ["mock-generator"]);
    let own = choice("mock-generator", "generator-ball", Slot::SparseView);
    let swapped = begin(&setup, given, own);
    swapped.view(StageKind::Reconstruction);
    assert_eq!(swapped.route_report().components, ["mock-generator"]);
    // Neither is offered under another major version of its contract.
    let mut catalogue = Catalogue::default();
    for model in [
        Rc::new(decoder(&setup, KNOWN)) as Rc<dyn ReconstructionModel>,
        Rc::new(generator()),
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

#[test]
fn hybrid_dispatch() {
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
    let bench = begin(&build(KNOWN, &[]), given, decoded());
    bench.view(StageKind::Reconstruction);
    let report = bench.route_report();
    assert!(
        report.components.iter().any(|own| own == "mock-decoder"),
        "{report:?} {}",
        bench.failure()
    );
    assert_eq!(report.components.len(), 2);
    assert!(bench.reconstructed().part.is_some());
}
