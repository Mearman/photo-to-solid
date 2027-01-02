//! Weights, their queue, and what the store does to them, with mock models that read theirs as a neural one does.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::conformance::Harness;
use artefact_store::digest::{Digest, Sha256};
use artefact_store::manifest::Item;
use artefact_store::memory::Call;
use artefact_store::storage::{Key, StorageError};
use artefact_store::store::WeightAnchor;
use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::component::{
    Component, ComponentFuture, ComponentInfo, ReconstructionModel, ReconstructionViews, Segmenter,
    SegmenterImage, contract_version,
};
use core_contracts::names::{ComponentKind, JobState, Route, StageKind};
use core_contracts::schema::{Click, Mask};
use core_contracts::stage::{
    ComponentChoice, ReconstructionOutput, StageContext, StageError, StageInput,
};
use orchestrator::gate::{Comparison, HostKey, Journal, StageComparer, StageGate, StageUse};
use orchestrator::governor::Precision;
use orchestrator::host::Host as _;
use orchestrator::recovery::Goal;
use orchestrator::registry::{Body, DownloadError, Registry, is_accepted};
use orchestrator::slots::{Form, Role, Segmenters, Shipped, Slot, SlotTable};
use orchestrator::supervisor::Offer;

use crate::bench::*;
use crate::jobs::*;

/// The bytes of a weight, which take two chunks of the store.
fn weight(name: &str) -> Vec<Vec<u8>> {
    let size = limit("store_chunk_max", "bytes") as usize;
    let seed = name.bytes().fold(7_u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    });
    let byte = |at: usize| (seed.wrapping_add(at as u32).wrapping_mul(2_654_435_761) >> 24) as u8;
    vec![
        (0..size).map(byte).collect(),
        (size..size + 1000).map(byte).collect(),
    ]
}

fn digest(bytes: &[u8]) -> ContentAddress {
    ContentAddress::from_digest(pollster::block_on(Sha256.digest(bytes)).unwrap())
}

fn anchor(name: &str) -> WeightAnchor {
    WeightAnchor {
        identifier: name.to_owned(),
        chunks: weight(name).iter().map(|chunk| digest(chunk)).collect(),
    }
}

const MASKING: &str = "mock/masking@fp16";
const SHAPING: &str = "mock/shaping@fp16";

/// Reads a whole weight while it holds the model slot, as a loaded model does.
async fn load(context: &dyn StageContext, name: &str) -> Result<(), StageError> {
    let lease = context.model_slot(name)?;
    let mut index = 0;
    while let Some(chunk) = context.read_weight(name, index).await? {
        let expected = weight(name);
        if expected[index as usize] != *chunk {
            return Err(StageError::Artefact(
                "a wrong byte reached the model".to_owned(),
            ));
        }
        index += 1;
        context.work_unit_done();
    }
    drop(lease);
    if index == 2 {
        Ok(())
    } else {
        Err(StageError::Artefact("the weight is short".to_owned()))
    }
}

struct Masking;

impl Component for Masking {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "mock-masking".to_owned(),
            contract: contract_version(ComponentKind::Segmenter),
        }
    }
}

impl Segmenter for Masking {
    fn segment<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: &'a SegmenterImage,
        clicks: &'a [Click],
    ) -> ComponentFuture<'a, ArtefactRef<Mask>> {
        Box::pin(async move {
            load(context, MASKING).await?;
            NotBlack.segment(context, image, clicks).await
        })
    }
}

struct Shaping(Rc<dyn ReconstructionModel>);

impl Component for Shaping {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "mock-shaping".to_owned(),
            contract: contract_version(ComponentKind::ReconstructionModel),
        }
    }
}

impl ReconstructionModel for Shaping {
    fn routes(&self) -> &[Route] {
        &[Route::SingleImage]
    }

    fn reconstruct<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        seed: u64,
    ) -> ComponentFuture<'a, ReconstructionOutput> {
        Box::pin(async move {
            load(context, SHAPING).await?;
            self.0.reconstruct(context, views, seed).await
        })
    }
}

/// A build with a mock model in both slots that a job of one photograph uses.
fn build() -> Setup {
    let mut setup = Setup::new().reroute(|routes| {
        let inner = Rc::clone(&routes.single[0]);
        routes.single.push(Rc::new(Shaping(inner)));
    });
    setup.segmenter = Rc::new(Segmenters(vec![Rc::new(NotBlack), Rc::new(Masking)]));
    setup.anchors = vec![anchor(MASKING), anchor(SHAPING)];
    setup
}

fn neural(id: &str, weight: &str, slot: Slot) -> ComponentChoice {
    ComponentChoice {
        id: id.to_owned(),
        weights: vec![weight.to_owned()],
        without_weight: Some(slot.weight_free().to_owned()),
    }
}

/// A job of one photograph that uses both weights.
fn job() -> Given {
    let mut given = Given::organic(&lone());
    given.components = BTreeMap::from([
        (
            StageKind::Ingestion,
            neural("mock-masking", MASKING, Slot::AutomaticMasking),
        ),
        (
            StageKind::Reconstruction,
            neural("mock-shaping", SHAPING, Slot::SingleImage),
        ),
    ]);
    given
}

/// How a mock registry answers.
#[derive(Clone)]
enum Answer {
    Whole,
    Status(u16),
    Typed(Option<&'static str>),
    Changed(usize),
    Cut,
    Breaks,
}

/// A registry in memory that counts its requests.
struct Mock {
    answer: RefCell<Answer>,
    asked: RefCell<Vec<String>>,
}

impl Mock {
    fn new() -> Self {
        Self {
            answer: RefCell::new(Answer::Whole),
            asked: RefCell::default(),
        }
    }
}

struct Pieces {
    stated: Option<String>,
    pieces: Vec<Vec<u8>>,
    breaks: bool,
}

impl Body for Pieces {
    fn media_type(&self) -> Option<String> {
        self.stated.clone()
    }

    fn next(&mut self) -> LocalFuture<'_, Result<Option<Vec<u8>>, DownloadError>> {
        let next = if self.pieces.is_empty() {
            if self.breaks {
                Err(DownloadError::Stalled)
            } else {
                Ok(None)
            }
        } else {
            Ok(Some(self.pieces.remove(0)))
        };
        Box::pin(std::future::ready(next))
    }
}

impl Registry for Mock {
    fn open<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Box<dyn Body + 'a>, DownloadError>> {
        self.asked.borrow_mut().push(name.to_owned());
        let mut bytes = weight(name).concat();
        let mut stated = Some("application/octet-stream; charset=binary".to_owned());
        let mut breaks = false;
        match &*self.answer.borrow() {
            Answer::Whole => {}
            Answer::Status(status) => {
                return Box::pin(std::future::ready(Err(DownloadError::Status(*status))));
            }
            Answer::Typed(own) => stated = own.map(str::to_owned),
            Answer::Changed(at) => {
                let at = if *at == 0 { 0 } else { bytes.len() - 1 };
                bytes[at] ^= 1;
            }
            Answer::Cut => bytes.truncate(bytes.len() / 2),
            Answer::Breaks => {
                bytes.truncate(bytes.len() / 2);
                breaks = true;
            }
        }
        // Pieces whose ends do not fall on the store's chunks.
        let body = Pieces {
            stated,
            pieces: bytes.chunks(700_001).map(<[u8]>::to_vec).collect(),
            breaks,
        };
        Box::pin(std::future::ready(Ok(Box::new(body) as Box<dyn Body>)))
    }
}

fn download(bench: &Bench, mock: &Mock, name: &str) -> Result<(), DownloadError> {
    pollster::block_on(async {
        let queue = bench.orchestrator.queue().await.unwrap();
        bench
            .orchestrator
            .download(mock, &queue, &bench.job, name)
            .await
    })
}

fn queued(bench: &Bench) -> Vec<String> {
    pollster::block_on(bench.orchestrator.queue())
        .unwrap()
        .weights()
}

fn provision(bench: &Bench, names: &[&str]) {
    for name in names {
        download(bench, &Mock::new(), name).unwrap();
    }
}

fn troubled(bench: &Bench) -> Vec<Item> {
    let manifest = bench.job.manifest();
    manifest
        .troubles
        .into_iter()
        .map(|(item, _)| item)
        .collect()
}

fn resume(bench: &Bench) -> JobState {
    let resumed = bench.orchestrator.resume(&bench.job, Goal::Export);
    bench.host.drive(resumed).unwrap().unwrap()
}

/// The published items whose keys start with `prefix`.
fn listed(bench: &Bench, prefix: &str) -> Vec<Key> {
    let area = bench.host.instance().clone();
    let storage = pollster::block_on(bench.host.storage().open(&area)).unwrap();
    pollster::block_on(storage.list(prefix))
        .unwrap()
        .into_iter()
        .collect()
}

fn weights(bench: &Bench) -> usize {
    listed(bench, artefact_store::storage::WEIGHTS).len()
}

pub fn missing_weights() {
    // Every filling of the store: the job runs only with both of its own weights, the one of masking included.
    for stored in [vec![], vec![MASKING], vec![SHAPING], vec![MASKING, SHAPING]] {
        let bench = Bench::new(&build());
        bench.submit(&job());
        provision(&bench, &stored);
        let state = bench.run();
        if stored.len() == 2 {
            assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
            continue;
        }
        assert_eq!(state, JobState::MissingWeights);
        let wanted: Vec<_> = [MASKING, SHAPING]
            .iter()
            .filter(|name| !stored.contains(name))
            .map(|name| Item::Weight((*name).to_owned()))
            .collect();
        assert_eq!(troubled(&bench), wanted);
        // The state outlives the process, and what was committed is not run again.
        let ran = bench.has(StageKind::Ingestion);
        let bench = bench.relaunch();
        assert_eq!(bench.job.manifest().state, JobState::MissingWeights);
        provision(&bench, &[MASKING, SHAPING]);
        resume(&bench);
        assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
        assert_eq!(
            bench.host.lines("launch ingestion").len(),
            usize::from(!ran)
        );
    }
}

pub fn offline_routes() {
    // No registry is asked for anything, whatever the route, once its own weights are stored.
    let bench = Bench::new(&build());
    let mock = Mock::new();
    bench.submit(&job());
    for name in [MASKING, SHAPING] {
        download(&bench, &mock, name).unwrap();
    }
    let asked = mock.asked.borrow().len();
    bench.run();
    let (ends, length) = Job {
        changes: Vec::new(),
        name: "one photo",
        given: job(),
        setup: build(),
        route: Some(Route::SingleImage),
        mode: core_contracts::names::JobMode::Organic,
    }
    .measure(&bench);
    assert_eq!(
        bench.pick(&[picked(ends, length)]),
        JobState::Completed,
        "{}",
        bench.failure()
    );
    assert_eq!(mock.asked.borrow().len(), asked);
    // A route without neural components needs none at all.
    let bench = Bench::new(&build());
    bench.submit(&Given::organic(&lone()));
    bench.run();
    assert!(bench.has(StageKind::Solidification) && bench.job.manifest().weights.is_empty());
}

pub fn weight_identifiers() {
    let bench = Bench::new(&build());
    bench.submit(&job());
    bench.run();
    let both = [MASKING, SHAPING].map(|name| Item::Weight(name.to_owned()));
    assert_eq!(troubled(&bench), both);
    let offers = bench.offers();
    assert!(offers.contains(&Offer::Supply(both.to_vec())), "{offers:?}");
    // Rejected downloads of both stand in the queue by the same names.
    let mock = Mock::new();
    mock.answer.replace(Answer::Changed(0));
    for name in [MASKING, SHAPING] {
        assert_eq!(
            download(&bench, &mock, name),
            Err(DownloadError::WrongBytes)
        );
    }
    assert_eq!(queued(&bench), [MASKING, SHAPING]);
}

pub fn quota_while_caching() {
    let bench = Bench::new(&build());
    bench.submit(&job());
    provision(&bench, &[MASKING]);
    let tier = |bench: &Bench| bench.job.manifest().configuration;
    let before = tier(&bench);
    let disk = Rc::clone(&bench.world.disk);
    disk.refuse(
        Call::Write,
        artefact_store::storage::WEIGHTS,
        StorageError::Exhausted,
    );
    let refused = download(&bench, &Mock::new(), SHAPING);
    assert!(
        matches!(refused, Err(DownloadError::Store(_))),
        "{refused:?}"
    );
    assert_eq!(bench.job.manifest().state, JobState::StorageExhausted);
    assert_eq!(troubled(&bench), [Item::Weight(SHAPING.to_owned())]);
    disk.heal();
    provision(&bench, &[SHAPING]);
    resume(&bench);
    assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
    assert_eq!(tier(&bench), before);
    // Then an artefact of the pipeline itself.
    let bench = Bench::new(&build());
    bench.submit(&job());
    provision(&bench, &[MASKING, SHAPING]);
    let disk = Rc::clone(&bench.world.disk);
    disk.refuse(
        Call::Write,
        artefact_store::storage::BLOBS,
        StorageError::Exhausted,
    );
    assert_eq!(bench.run(), JobState::StorageExhausted);
    assert!(
        matches!(troubled(&bench)[..], [Item::Artefact(_), ..]),
        "{:?}",
        troubled(&bench)
    );
    disk.heal();
    resume(&bench);
    assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
    assert_eq!(tier(&bench), before);
}

pub fn kill_while_caching() {
    // However far a weight's write came, nothing of it is visible until all of it is.
    let mut finished = false;
    for steps in 0..64 {
        let bench = Bench::new(&build());
        bench.submit(&job());
        bench.world.disk.kill_after(steps);
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            download(&bench, &Mock::new(), SHAPING).is_ok()
        }));
        // The next launch shows what the dead one left.
        let bench = bench.relaunch();
        let held = weights(&bench);
        assert!(held == 0 || held == 2, "{held} chunks after {steps} steps");
        if ended.unwrap_or(false) {
            assert_eq!(held, 2);
            finished = true;
            break;
        }
    }
    assert!(finished);
}

pub fn corrupt_cached_weight() {
    let bench = Bench::new(&build());
    bench.submit(&job());
    provision(&bench, &[MASKING, SHAPING]);
    let key = Key::weight(anchor(SHAPING).chunks[1]);
    pollster::block_on(bench.world.disk.flip_bit(&key, 5)).unwrap();
    bench.run();
    // The mock model fails the job if a changed byte reaches it.
    assert_eq!(
        bench.job.manifest().state,
        JobState::ArtefactEvicted,
        "{}",
        bench.failure()
    );
    assert_eq!(troubled(&bench), [Item::Weight(SHAPING.to_owned())]);
    provision(&bench, &[SHAPING]);
    resume(&bench);
    assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
}

pub fn evicted_weight() {
    let bench = Bench::new(&build());
    bench.submit(&job());
    provision(&bench, &[MASKING, SHAPING]);
    bench.view(StageKind::Ingestion);
    // One is lost before its stage starts, and one whose stage is over is not needed any more.
    for name in [MASKING, SHAPING] {
        for chunk in anchor(name).chunks {
            assert!(bench.world.disk.lose(&Key::weight(chunk)));
        }
    }
    assert_eq!(bench.run(), JobState::ArtefactEvicted);
    assert_eq!(troubled(&bench), [Item::Weight(SHAPING.to_owned())]);
    assert!(!bench.has(StageKind::Reconstruction));
    // Offline it stays so. Online the weight comes back, and masking is not run again.
    assert_eq!(resume(&bench), JobState::ArtefactEvicted);
    provision(&bench, &[SHAPING]);
    resume(&bench);
    assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
    assert_eq!(bench.host.lines("launch ingestion").len(), 1);
}

pub fn resume_after_eviction() {
    let bench = Bench::new(&build());
    bench.submit(&job());
    provision(&bench, &[MASKING, SHAPING]);
    bench.run();
    let manifest = bench.job.manifest();
    let StageInput::Solidification(input) = &manifest.stages[&StageKind::Solidification].input
    else {
        panic!("no fourth stage");
    };
    // The shape is lost, and only the stage that made it and those after it run again.
    let shape = bench.reconstructed();
    assert_eq!(shape.shape, input.shape);
    let core_contracts::stage::ReconstructedShape::SignedDistance(field) = shape.shape else {
        panic!("no field");
    };
    let record = &manifest.artefacts[&field.address()];
    let lost = artefact_store::manifest::ArtefactRecord::clone(record);
    let first = lost.chunks.first().copied().unwrap_or(field.address());
    assert!(bench.world.disk.lose(&Key::blob(first)));
    let before = bench.host.log().len();
    let (ends, length) = ([[0.0; 3], [0.0, 1.0, 0.0]], 1.0);
    bench.pick(&[picked(ends, length)]);
    assert_eq!(bench.job.manifest().state, JobState::ArtefactEvicted);
    assert_eq!(troubled(&bench), [Item::Artefact(field.address())]);
    resume(&bench);
    let log = bench.host.log()[before..].to_vec();
    let launched: Vec<_> = log
        .iter()
        .filter(|line| line.starts_with("launch"))
        .collect();
    assert!(launched[0].contains("geometry"), "{launched:?}");
    assert!(launched[1].contains("solidifying"), "{launched:?}");
    // A lost photograph is asked for by its own address.
    let image = bench.images.borrow()[0];
    let photo = bench.job.manifest().artefacts[&image].clone();
    let first = photo.chunks.first().copied().unwrap_or(image);
    assert!(bench.world.disk.lose(&Key::blob(first)));
    let name = field.address();
    let record = bench.job.manifest().artefacts[&name].clone();
    let first = record.chunks.first().copied().unwrap_or(name);
    let _ = bench.world.disk.lose(&Key::blob(first));
    bench.pick(&[picked([[0.0; 3], [0.0, 2.0, 0.0]], 1.0)]);
    assert!(
        troubled(&bench).contains(&Item::Input(image)),
        "{:?}",
        troubled(&bench)
    );
}

pub fn queue_writes() {
    let bench = Bench::new(&build());
    bench.submit(&job());
    bench.run();
    let mock = Mock::new();
    mock.answer.replace(Answer::Status(503));
    assert_eq!(
        download(&bench, &mock, MASKING),
        Err(DownloadError::Status(503))
    );
    assert_eq!(queued(&bench), [MASKING]);
    let bench = bench.relaunch();
    assert_eq!(queued(&bench), [MASKING]);
    // A refused write of the queue leaves the previous one, and says what became of it.
    let disk = Rc::clone(&bench.world.disk);
    for (error, state) in [
        (StorageError::Exhausted, JobState::StorageExhausted),
        (
            StorageError::Failed("the disk is gone".to_owned()),
            JobState::StorageError,
        ),
    ] {
        let queue = pollster::block_on(bench.orchestrator.queue()).unwrap();
        disk.refuse(Call::Write, "jobs/weight-downloads", error);
        let failed = bench
            .orchestrator
            .download(&mock, &queue, &bench.job, SHAPING);
        assert_eq!(pollster::block_on(failed), Err(DownloadError::Status(503)));
        let manifest = queue.manifest();
        assert_eq!(manifest.state, state);
        assert!(
            matches!(manifest.troubles[..], [(Item::Record, _)]),
            "{:?}",
            manifest.troubles
        );
        disk.heal();
        drop(queue);
        assert_eq!(queued(&bench), [MASKING]);
    }
    // A damaged queue reads as empty, and the job still names what it lacks.
    for key in listed(&bench, "jobs/weight-downloads/") {
        pollster::block_on(disk.flip_bit(&key, 40)).unwrap();
    }
    assert_eq!(queued(&bench), Vec::<String>::new());
    let both = [MASKING, SHAPING].map(|name| Item::Weight(name.to_owned()));
    assert_eq!(troubled(&bench), both);
}

/// What the core does with each answer of a registry, whatever carries it.
pub fn answers() {
    for own in [
        "application/octet-stream",
        "Application/WASM",
        "application/wasm; a=b",
    ] {
        assert!(is_accepted(Some(own)), "{own}");
    }
    assert!(!is_accepted(None) && !is_accepted(Some("text/html")) && !is_accepted(Some("")));
    let bench = Bench::new(&build());
    bench.submit(&job());
    let mock = Mock::new();
    let cases = [
        (Answer::Status(404), DownloadError::Status(404)),
        (Answer::Typed(None), DownloadError::MediaType(None)),
        (
            Answer::Typed(Some("text/html")),
            DownloadError::MediaType(Some("text/html".to_owned())),
        ),
        (Answer::Changed(0), DownloadError::WrongBytes),
        (Answer::Changed(1), DownloadError::WrongBytes),
        (Answer::Cut, DownloadError::WrongBytes),
        (Answer::Breaks, DownloadError::Stalled),
    ];
    for (answer, expected) in cases {
        mock.answer.replace(answer);
        assert_eq!(download(&bench, &mock, SHAPING), Err(expected));
        assert_eq!(weights(&bench), 0);
    }
    let asked = mock.asked.borrow().len();
    assert_eq!(
        download(&bench, &mock, "mock/unknown"),
        Err(DownloadError::Untrusted)
    );
    assert_eq!(mock.asked.borrow().len(), asked);
    mock.answer.replace(Answer::Whole);
    assert_eq!(download(&bench, &mock, SHAPING), Ok(()));
    assert_eq!(queued(&bench), ["mock/unknown"]);
}

fn entry(id: &str, slot: Slot, role: Role, score: f64, peak: u64) -> Shipped {
    let form = |precision, share| Form {
        precision,
        weights: vec![format!("{id}@{precision:?}")],
        peak: peak / share,
    };
    Shipped {
        id: id.to_owned(),
        slot,
        role,
        score,
        barred: Default::default(),
        forms: vec![form(Precision::Fp16, 1), form(Precision::Int8, 2)],
    }
}

/// The rules by which a slot is filled.
pub fn filling() {
    const GIB: u64 = 1 << 30;
    let table = SlotTable {
        shipped: vec![
            entry("ormbg", Slot::AutomaticMasking, Role::Default, 0.90, GIB),
            entry(
                "birefnet",
                Slot::AutomaticMasking,
                Role::Alternative,
                0.95,
                2 * GIB,
            ),
            entry("trellis", Slot::SingleImage, Role::Default, 0.8, 6 * GIB),
            entry(
                "triposr",
                Slot::SingleImage,
                Role::Alternative,
                0.7,
                2 * GIB,
            ),
            entry("mdt", Slot::SingleImage, Role::Selected, 0.99, GIB),
        ],
    };
    let fill =
        |table: &SlotTable, slot, chosen, budget| table.fill(slot, chosen, Precision::Fp16, budget);
    let id = |slot, chosen, budget| fill(&table, slot, chosen, budget).choice.id;
    assert_eq!(id(Slot::AutomaticMasking, None, 8 * GIB), "ormbg");
    assert_eq!(
        id(Slot::AutomaticMasking, Some("birefnet"), 8 * GIB),
        "birefnet"
    );
    assert_eq!(id(Slot::SingleImage, None, 8 * GIB), "trellis");
    assert_eq!(id(Slot::SingleImage, None, 2 * GIB), "triposr");
    assert_eq!(id(Slot::SingleImage, Some("mdt"), 8 * GIB), "mdt");
    let none = fill(&table, Slot::SingleImage, None, GIB / 4);
    assert_eq!(none.choice.id, "silhouette-inflation");
    assert!(none.notice.unwrap().contains("trellis"));
    // With the default withheld, the best alternative that fits takes its place.
    let mut withheld = table.clone();
    withheld
        .shipped
        .retain(|own| own.id != "ormbg" && own.id != "trellis");
    assert_eq!(
        fill(&withheld, Slot::AutomaticMasking, None, 8 * GIB)
            .choice
            .id,
        "birefnet"
    );
    assert_eq!(
        fill(&withheld, Slot::SingleImage, None, 8 * GIB).choice.id,
        "triposr"
    );
    // A smaller form is taken where the wanted one does not fit.
    let smaller = fill(&table, Slot::AutomaticMasking, None, GIB / 2);
    assert_eq!(smaller.choice.weights, ["ormbg@Int8"]);
    // Nothing shipped, nothing told: the weight-free component is the slot's own.
    let empty = fill(&SlotTable::default(), Slot::Relief, None, GIB);
    assert_eq!(
        (empty.choice.id.as_str(), empty.notice),
        ("photometric-stereo", None)
    );
}

pub fn uncleared_slot() {
    // The table of a build without a cleared weight names no component, and every capability finishes all the same.
    let table = SlotTable::default();
    std::thread::scope(|scope| {
        for at in 0..all().len() {
            let table = table.clone();
            scope.spawn(move || {
                let mut job = all().remove(at);
                job.setup.segmenter = Rc::new(Segmenters(vec![
                    Rc::new(NotBlack),
                    Rc::new(measured_recon::components::GraphCutSegmenter),
                ]));
                for (stage, slot) in [
                    (StageKind::Ingestion, Slot::AutomaticMasking),
                    (
                        StageKind::Reconstruction,
                        if job.route == Some(Route::Relief) {
                            Slot::Relief
                        } else {
                            Slot::SingleImage
                        },
                    ),
                ] {
                    // The relief's stack fills its photographs, so it has no background to learn.
                    if stage == StageKind::Reconstruction || job.route != Some(Route::Relief) {
                        let filled = table.fill(slot, None, Precision::Fp16, u64::MAX);
                        assert!(filled.choice.weights.is_empty() && filled.notice.is_none());
                        job.given.components.insert(stage, filled.choice);
                    }
                }
                let bench = job.finished();
                assert!(bench.job.manifest().weights.is_empty());
            });
        }
    });
}

/// Short texts that outlive a launch.
#[derive(Default)]
struct Notes(RefCell<BTreeMap<String, String>>);

impl Journal for Notes {
    fn load<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Option<String>> {
        Box::pin(std::future::ready(self.0.borrow().get(name).cloned()))
    }

    fn store<'a>(&'a self, name: &'a str, text: &'a str) -> LocalFuture<'a, Result<(), String>> {
        let _ = self.0.borrow_mut().insert(name.to_owned(), text.to_owned());
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Finds one use of a backend far from the references, and cannot finish the comparison of another.
struct Comparer {
    compared: Rc<RefCell<Vec<StageUse>>>,
}

fn shaped_on(backend: &str, weight: &str) -> StageUse {
    StageUse {
        backend: backend.to_owned(),
        stage: StageKind::Reconstruction,
        component: Some("mock-shaping".to_owned()),
        weights: vec![weight.to_owned()],
    }
}

impl StageComparer for Comparer {
    fn compare<'a>(
        &'a self,
        compared: &'a StageUse,
    ) -> LocalFuture<'a, Result<Option<Comparison>, String>> {
        self.compared.borrow_mut().push(compared.clone());
        let found = if *compared == shaped_on("fast", SHAPING) {
            Ok(Some(Comparison::new(0.5, Some(1.5))))
        } else if *compared == shaped_on("steady", "mock/hanging@fp16") {
            Err("the comparison hangs".to_owned())
        } else if compared.stage == StageKind::Calibration {
            Ok(None)
        } else {
            Ok(Some(Comparison::new(0.5, Some(0.5))))
        };
        Box::pin(std::future::ready(found))
    }
}

pub fn stage_gate() {
    let compared = Rc::new(RefCell::new(Vec::new()));
    let notes = Rc::new(Notes::default());
    let key = |version: Option<&str>| HostKey {
        build: "1".to_owned(),
        operating_system: "os 1".to_owned(),
        device: "device".to_owned(),
        version: version.map(str::to_owned),
    };
    let own = (Rc::clone(&notes), Rc::clone(&compared));
    let gate = move |version: Option<&str>| StageGate {
        journal: Rc::clone(&own.0) as Rc<dyn Journal>,
        comparer: Rc::new(Comparer {
            compared: Rc::clone(&own.1),
        }),
        backends: ["fast", "steady"]
            .map(|backend| (backend.to_owned(), key(version)))
            .to_vec(),
    };
    let gate = Rc::new(gate);
    let mut setup = build();
    let launched = Rc::clone(&gate);
    setup.gate = Some(Rc::new(move || launched(Some("driver 1"))));
    let bench = Bench::new(&setup);
    let mut given = job();
    given.backend = Some("fast".to_owned());
    bench.submit(&given);
    provision(&bench, &[MASKING, SHAPING]);
    bench.run();
    assert!(bench.has(StageKind::Solidification), "{}", bench.failure());
    let backends = |bench: &Bench| {
        let launches = bench.host.lines("launch ");
        let named = |line: &String| {
            let words: Vec<_> = line.split(' ').collect();
            (words[1].to_owned(), words[words.len() - 1].to_owned())
        };
        launches.iter().map(named).collect::<Vec<_>>()
    };
    let on = |stage: StageKind, backend: &str| (stage.to_string(), backend.to_owned());
    assert_eq!(
        backends(&bench),
        [
            on(StageKind::Ingestion, "fast"),
            on(StageKind::Calibration, "fast"),
            on(StageKind::Reconstruction, "steady"),
            on(StageKind::Solidification, "fast"),
        ]
    );
    assert_eq!(compared.borrow().len(), 5, "{:?}", compared.borrow());

    // What is stored holds after a relaunch, and nothing is compared again.
    let bench = bench.relaunch();
    let mut choices = bench.choices();
    choices.target_is_level = true;
    bench.choose(&choices);
    let again = backends(&bench);
    assert!(again.contains(&on(StageKind::Reconstruction, "steady")));
    assert!(again.contains(&on(StageKind::Calibration, "fast")));
    assert_eq!(compared.borrow().len(), 5, "{:?}", compared.borrow());

    // Another weight, another precision, and another component are compared by themselves.
    let shape = StageKind::Reconstruction;
    let chosen = |gate: &StageGate, component: &str, weight: &str| {
        let weights = [weight.to_owned()];
        pollster::block_on(gate.choose("fast", shape, Some(component), &weights))
    };
    let now = gate(Some("driver 1"));
    assert_eq!(chosen(&now, "mock-shaping", SHAPING), "steady");
    assert_eq!(chosen(&now, "mock-shaping", "mock/shaping@fp32"), "fast");
    assert_eq!(chosen(&now, "other-shaping", SHAPING), "fast");
    // One that does not finish is not tried again, and the CPU backend needs no comparison.
    let steady = StageGate {
        backends: now.backends[1..].to_vec(),
        ..gate(Some("driver 1"))
    };
    let hanging = |gate: &StageGate| {
        let weights = ["mock/hanging@fp16".to_owned()];
        pollster::block_on(gate.choose("steady", shape, Some("mock-shaping"), &weights))
    };
    assert_eq!(hanging(&steady), "cpu");
    let tried = compared.borrow().len();
    assert_eq!(hanging(&steady), "cpu");
    assert_eq!(compared.borrow().len(), tried);
    // Another driver makes each comparison due again, and one without a version is never used.
    assert_eq!(
        chosen(&gate(Some("driver 2")), "mock-shaping", SHAPING),
        "steady"
    );
    assert_eq!(compared.borrow().len(), tried + 2);
    assert_eq!(chosen(&gate(None), "mock-shaping", SHAPING), "cpu");
}
