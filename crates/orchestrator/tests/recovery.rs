//! The recovery state machine on mock stages, the in-memory store, and a mock clock.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::rc::Rc;

use artefact_store::digest::Sha256;
use artefact_store::inventory::StoredWeight;
use artefact_store::manifest::{Item, JobManifest, TimeLimit};
use artefact_store::memory::Call;
use artefact_store::storage::{BLOBS, Key, StorageError};
use artefact_store::store::WeightAnchor;
use core_contracts::LocalFuture;
use core_contracts::artefact::{ContentAddress, decode, encode};
use core_contracts::ladder::MemoryTier::{Minimum, Reduced};
use core_contracts::names::StageKind::{
    Calibration, Export, Ingestion, Reconstruction, Solidification,
};
use core_contracts::names::{ExportFormat, JobState, StageKind, StepKind};
use core_contracts::schema::GateVerdict;
use core_contracts::stage::StageOutput;
use orchestrator::bundle::{BundleError, DiagnosticGeometry, Sink, Source};
use orchestrator::recovery::Goal;
use orchestrator::supervisor::{Deletion, Offer, Orchestrator, OwnedJob};
use runtime_testkit::fixture::{JOB, Order, add_weight, anchor, own, own_named, weight_chunks};
use runtime_testkit::memory_host::{Deed, LIMITS, MockHost, World};
use runtime_testkit::mocks::peak;

const WEIGHT: &str = "mock/weight-1";

fn wait<T>(work: impl Future<Output = T>) -> T {
    pollster::block_on(work)
}

fn trusted() -> WeightAnchor {
    wait(anchor(&Sha256, WEIGHT)).unwrap()
}

/// A process with the mock job open and `order` submitted.
fn begin(world: &World, order: &Order) -> (Rc<MockHost>, Orchestrator, Box<OwnedJob>) {
    let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(order.submit(&orchestrator, &owned)).unwrap();
    (host, orchestrator, owned)
}

/// A new process with the mock job open, which ends the one before.
fn relaunch(world: &World) -> (Rc<MockHost>, Orchestrator, Box<OwnedJob>) {
    let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    (host, orchestrator, owned)
}

fn run(host: &MockHost, orchestrator: &Orchestrator, owned: &OwnedJob) -> Option<JobState> {
    host.drive(orchestrator.run(owned)).map(Result::unwrap)
}

fn resume(host: &MockHost, orchestrator: &Orchestrator, owned: &OwnedJob) -> JobState {
    host.drive(orchestrator.resume(owned, Goal::Export))
        .unwrap()
        .unwrap()
}

fn clear(manifest: &JobManifest) -> bool {
    manifest.marker.is_none() && manifest.active.is_none()
}

/// The address of a stage's first output.
fn output(manifest: &JobManifest, stage: StageKind) -> ContentAddress {
    manifest.outputs[&stage][0]
}

/// The key of the first chunk of a payload.
fn key(manifest: &JobManifest, address: ContentAddress) -> Key {
    Key::blob(manifest.artefacts[&address].chunks[0])
}

fn named(manifest: &JobManifest) -> BTreeSet<Item> {
    manifest
        .troubles
        .iter()
        .map(|(item, _)| item.clone())
        .collect()
}

#[test]
fn marker_cleared() {
    // Row, stage, command, and the state that the row gives.
    let ends = [
        (1, Reconstruction, "", JobState::Completed),
        (2, Reconstruction, "fail", JobState::Failed),
        (4, Reconstruction, "hang", JobState::TimedOut),
        (5, Export, "feature:hole-1,fail", JobState::AwaitingChoice),
        (6, Solidification, "compile:hang", JobState::Failed),
        (6, Solidification, "compile:trap", JobState::Failed),
        (9, Reconstruction, "oom@balanced", JobState::Completed),
        // Here no later stage's marker takes the place of the one that exhausted the ladder.
        (9, Reconstruction, "oom", JobState::Halted),
        (
            9,
            Solidification,
            "compile:oom@balanced",
            JobState::Completed,
        ),
    ];
    for (row, stage, command, state) in ends {
        let mut order = Order::new().told(stage, command);
        if stage == Export {
            order.format = ExportFormat::Step;
        }
        let world = World::new();
        let (host, orchestrator, owned) = begin(&world, &order);
        assert_eq!(run(&host, &orchestrator, &owned), Some(state), "row {row}");
        assert!(clear(&owned.manifest()), "row {row} {command}");
        let stored = wait(orchestrator.store().load_manifest(&JOB.parse().unwrap()));
        assert!(
            clear(&stored.unwrap().unwrap().manifest),
            "row {row} {command}"
        );
    }

    // Row 1 again, with nothing after the stage that could clear its marker.
    let world = World::new();
    let (host, orchestrator, owned) = begin(&world, &Order::new());
    let viewed = host.drive(orchestrator.view(&owned, Reconstruction));
    assert_eq!(viewed.map(Result::unwrap), Some(JobState::Running));
    assert!(owned.manifest().stages.contains_key(&Reconstruction));
    assert!(clear(&owned.manifest()));

    // Row 3.
    let world = World::new();
    let (host, orchestrator, owned) = begin(&world, &Order::new().told(Reconstruction, "hang"));
    host.when("hang", Deed::Cancel);
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Cancelled));
    assert!(clear(&owned.manifest()));

    // Row 7, once for each storage state.
    for (error, state) in [
        (StorageError::Exhausted, JobState::StorageExhausted),
        (
            StorageError::Failed("denied".to_owned()),
            JobState::StorageError,
        ),
    ] {
        let world = World::new();
        let (host, orchestrator, owned) = begin(&world, &Order::new());
        world.disk.refuse(Call::Write, "blobs/", error);
        assert_eq!(run(&host, &orchestrator, &owned), Some(state));
        assert!(clear(&owned.manifest()));
        drop(owned);
        assert!(clear(&relaunch(&world).2.manifest()));
    }

    // Row 8 keeps the marker and writes to it what is in use. The hang that follows lets the test look.
    let world = World::new();
    let order = Order::new().told(Reconstruction, "lose-context,hang");
    let (host, orchestrator, owned) = begin(&world, &order);
    host.when("hang", Deed::KillProcess);
    assert_eq!(run(&host, &orchestrator, &owned), None);
    let marker = owned.manifest().marker.unwrap();
    assert_eq!(
        (marker.stage, marker.step_kind),
        (Reconstruction, StepKind::Stage)
    );
    assert_eq!(
        (marker.memory_tier, marker.backend.as_str()),
        (Minimum, "cpu")
    );
    assert_eq!(marker.quality_tier.name(), "minimum");

    // Row 14 names the image while it is decoded, and then returns to the stage's own step.
    let world = World::new();
    let mut order = Order::new().told(Ingestion, "after-hang");
    order.photos = vec!["trap".to_owned()];
    let (host, orchestrator, owned) = begin(&world, &order);
    host.when("hang", Deed::KillProcess);
    assert_eq!(run(&host, &orchestrator, &owned), None);
    let marker = owned.manifest().marker.unwrap();
    assert_eq!(
        (marker.step_kind, marker.last_step),
        (StepKind::Stage, None)
    );
}

#[test]
fn artefact_evicted() {
    // How an item is lost: its bytes are gone, or changed, or cannot be read once opened.
    let losses = ["removed", "corrupted", "unreadable"];
    let lose = |world: &World, how: &str, key: &Key| match how {
        "removed" => assert!(world.disk.lose(key)),
        "corrupted" => {
            use artefact_store::conformance::Harness as _;
            wait(world.disk.flip_bit(key, 0)).unwrap();
        }
        _ => {
            let error = StorageError::Unreadable("input or output error".to_owned());
            world.disk.refuse(Call::Read, key.as_str(), error);
        }
    };
    for how in losses {
        // The third stage has not run, so it still needs a mask, the photograph's record, and its weight.
        let world = World::new();
        let command = format!("hang@balanced,weight:{WEIGHT}");
        let order = Order::new().weighted(Reconstruction, &command, WEIGHT, None);
        let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
        let owned = wait(own(&orchestrator)).unwrap();
        wait(add_weight(&orchestrator, &owned, WEIGHT)).unwrap();
        wait(order.submit(&orchestrator, &owned)).unwrap();
        host.when("hang", Deed::KillProcess);
        assert_eq!(run(&host, &orchestrator, &owned), None);
        drop(owned);
        let (host, orchestrator, owned) = relaunch(&world);
        let before = owned.manifest();
        assert_eq!(before.state, JobState::Running);
        let ingested = &before.outputs[&Ingestion];
        let (photo, mask) = (ingested[0], ingested[1]);
        let mask_item = Item::Artefact(mask);
        lose(&world, how, &key(&before, mask));
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::ArtefactEvicted),
            "{how}"
        );
        assert_eq!(
            named(&owned.manifest()),
            BTreeSet::from([mask_item.clone()]),
            "{how}"
        );
        assert!(
            host.lines("weight").is_empty(),
            "no stage ran on what was left"
        );

        // Three at once: every item still needed is named, although reading stops at the first.
        world.disk.heal();
        world.disk.set_capacity(None);
        let weight = Key::weight(trusted().chunks[1]);
        assert!(world.disk.lose(&weight));
        assert!(world.disk.lose(&key(&before, photo)));
        if how == "unreadable" {
            // The item was quarantined when it could not be read.
            let stored = wait(orchestrator.store().has_payload(&before.artefacts[&mask]));
            assert_eq!(stored, Ok(false));
        }
        assert_eq!(
            resume(&host, &orchestrator, &owned),
            JobState::ArtefactEvicted
        );
        let all = BTreeSet::from([
            mask_item,
            Item::Input(photo),
            Item::Weight(WEIGHT.to_owned()),
        ]);
        assert_eq!(named(&owned.manifest()), all, "{how}");
    }

    // A weight whose bytes changed is named once its stage reads it, and gives that stage nothing.
    for how in ["corrupted", "unreadable"] {
        let world = World::new();
        let command = format!("weight:{WEIGHT}");
        let order = Order::new().weighted(Reconstruction, &command, WEIGHT, None);
        let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
        let owned = wait(own(&orchestrator)).unwrap();
        wait(add_weight(&orchestrator, &owned, WEIGHT)).unwrap();
        wait(order.submit(&orchestrator, &owned)).unwrap();
        lose(&world, how, &Key::weight(trusted().chunks[0]));
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::ArtefactEvicted)
        );
        let weight = Item::Weight(WEIGHT.to_owned());
        assert_eq!(named(&owned.manifest()), BTreeSet::from([weight]), "{how}");
        assert!(host.lines("weight").is_empty());
        assert!(!owned.manifest().stages.contains_key(&Reconstruction));
    }

    // Nothing needs the weight of a finished stage, nor a completed job's artefacts until someone asks for them.
    let world = World::new();
    let command = format!("weight:{WEIGHT}");
    let order = Order::new().weighted(Reconstruction, &command, WEIGHT, None);
    let order = order.told(Solidification, "hang@balanced");
    let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(add_weight(&orchestrator, &owned, WEIGHT)).unwrap();
    wait(order.submit(&orchestrator, &owned)).unwrap();
    host.when("hang", Deed::KillProcess);
    assert_eq!(run(&host, &orchestrator, &owned), None);
    drop(owned);
    assert!(world.disk.lose(&Key::weight(trusted().chunks[0])));
    let (host, orchestrator, owned) = relaunch(&world);
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    let done = owned.manifest();
    for stage in [Ingestion, Reconstruction] {
        assert!(
            world
                .disk
                .lose(&key(&done, *done.outputs[&stage].last().unwrap()))
        );
    }
    drop(owned);
    let (host, orchestrator, owned) = relaunch(&world);
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    assert_eq!(owned.manifest().state, JobState::Completed);
    // An export that reads none of what was lost changes nothing either.
    let exported = host.drive(orchestrator.export(&owned, ExportFormat::ThreeMf));
    assert_eq!(exported.unwrap(), Ok(JobState::Completed));
    // A view of what was lost does. Making it again would read the mask and the weight, which are gone too.
    let viewed = host.drive(orchestrator.view(&owned, Reconstruction));
    assert_eq!(viewed.unwrap(), Ok(JobState::ArtefactEvicted));
    let last = |stage| Item::Artefact(*done.outputs[&stage].last().unwrap());
    let all = BTreeSet::from([
        last(Reconstruction),
        last(Ingestion),
        Item::Weight(WEIGHT.to_owned()),
    ]);
    assert_eq!(named(&owned.manifest()), all);
    // And so does an export whose own file is gone.
    let world = World::new();
    let (host, orchestrator, owned) = begin(&world, &Order::new());
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    let done = owned.manifest();
    let export = output(&done, Export);
    assert!(world.disk.lose(&key(&done, export)));
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    let exported = host.drive(orchestrator.export(&owned, ExportFormat::ThreeMf));
    assert_eq!(exported.unwrap(), Ok(JobState::ArtefactEvicted));
    assert_eq!(
        named(&owned.manifest()),
        BTreeSet::from([Item::Artefact(export)])
    );
}

#[test]
fn export_worker_isolated() {
    for command in ["feature:fillet-2,hang", "feature:fillet-2,trap"] {
        let world = World::new();
        let mut order = Order::new().told(Export, command);
        order.format = ExportFormat::Step;
        let (host, orchestrator, owned) = begin(&world, &order);
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::AwaitingChoice)
        );
        let manifest = owned.manifest();
        assert_eq!(host.lines("start").last().unwrap(), "start 5 in a worker");
        assert!(host.lines("end 5").contains(&"end 5 Ended".to_owned()));
        assert_eq!(
            manifest.diagnostic.unwrap().subject.as_deref(),
            Some("fillet-2")
        );
        assert!(!manifest.stages.contains_key(&Export));
        for stage in [Ingestion, Calibration, Reconstruction, Solidification] {
            assert!(
                manifest.stages.contains_key(&stage),
                "{stage} is still committed"
            );
        }
        assert!(manifest.configuration.is_none(), "no tier changed");
        let offers = wait(orchestrator.offers(&owned)).unwrap();
        assert!(
            offers.contains(&Offer::Faceted { lost: Vec::new() }),
            "{offers:?}"
        );
        // The choice stays with the user, also after a relaunch.
        drop(owned);
        let (host, orchestrator, owned) = relaunch(&world);
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::AwaitingChoice)
        );
        assert!(host.runs().is_empty());
    }
}

/// The bytes on the disk, measured beneath the store.
fn stored(world: &World) -> u64 {
    world.disk.used()
}

#[test]
fn reclaim() {
    let world = World::new();
    let (host, orchestrator, owned) = begin(&world, &Order::new());
    wait(add_weight(&orchestrator, &owned, WEIGHT)).unwrap();
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    // A second job of the same photograph shares every blob but those that its salt changes.
    let other = wait(own_named(&orchestrator, "other-job")).unwrap();
    let salted = Order::new().told(Reconstruction, "salt:different");
    wait(salted.submit(&orchestrator, &other)).unwrap();
    assert_eq!(run(&host, &orchestrator, &other), Some(JobState::Completed));
    drop((owned, other));

    let orphan = wait(orchestrator.store().put(b"nobody names this")).unwrap();
    let (_, orchestrator_after) = {
        let blobs = stored(&world);
        let list = wait(orchestrator.reclaim_list()).unwrap();
        assert!(
            list.unreferenced.is_empty(),
            "a live writer still claims the blob"
        );
        let weights: u64 = list.weights.iter().map(|weight| weight.size).sum();
        let chunks: usize = weight_chunks(WEIGHT).iter().map(Vec::len).sum();
        assert_eq!(weights, chunks as u64);
        assert_eq!(list.weights[0].identifier, WEIGHT);
        assert_eq!(list.jobs.len(), 2);
        let shared: u64 = list.jobs[0].size - list.jobs[0].freed;
        assert!(shared > 0 && shared == list.jobs[1].size - list.jobs[1].freed);
        let jobs = list.jobs[0].freed + list.jobs[1].freed + shared;
        assert_eq!(
            jobs + weights + orphan.record.size,
            blobs,
            "the sizes add up to the disk"
        );
        (host, orchestrator)
    };

    // Nothing that a retained job references goes without confirmation.
    let first: artefact_store::manifest::JobId = JOB.parse().unwrap();
    let manifest = wait(orchestrator_after.store().load_manifest(&first))
        .unwrap()
        .unwrap()
        .manifest;
    let used = key(&manifest, output(&manifest, Ingestion));
    let refused = wait(orchestrator_after.delete_blob(&used, true)).unwrap();
    assert!(matches!(refused, Deletion::NeedsConfirmation(jobs) if jobs.len() == 2));
    let refused = wait(orchestrator_after.delete_job(&first, false)).unwrap();
    assert_eq!(refused, Deletion::NeedsConfirmation(vec![first.clone()]));

    // Deleting each kind frees what the list said.
    let before = stored(&world);
    let list = wait(orchestrator_after.reclaim_list()).unwrap();
    let freed = list.jobs.iter().find(|job| job.job == first).unwrap().freed;
    assert_eq!(
        wait(orchestrator_after.delete_job(&first, true)),
        Ok(Deletion::Done)
    );
    assert_eq!(before - stored(&world), freed);
    let weight: &StoredWeight = &list.weights[0];
    assert_eq!(
        wait(orchestrator_after.delete_weight(weight, false)),
        Ok(Deletion::Done)
    );
    assert_eq!(before - stored(&world), freed + weight.size);
    drop(orchestrator_after);

    // An unreferenced blob that no writer claims is listed. A job that needs its space then resumes.
    let world = World::new();
    let (host, orchestrator, owned) = begin(&world, &Order::new());
    let second = wait(own_named(&orchestrator, "to-delete")).unwrap();
    wait(orchestrator.add_input(&second, &[9; 40_000])).unwrap();
    drop(second);
    world.disk.set_capacity(Some(stored(&world) + 9_000));
    assert_eq!(
        run(&host, &orchestrator, &owned),
        Some(JobState::StorageExhausted)
    );
    assert_eq!(wait(orchestrator.offers(&owned)).unwrap(), [Offer::Reclaim]);
    assert_eq!(
        resume(&host, &orchestrator, &owned),
        JobState::StorageExhausted
    );
    let tier = owned.manifest().configuration;
    let deleted = wait(orchestrator.delete_job(&"to-delete".parse().unwrap(), true));
    assert_eq!(deleted, Ok(Deletion::Done));
    assert_eq!(resume(&host, &orchestrator, &owned), JobState::Completed);
    assert_eq!(tier, None);
    assert!(
        host.runs()
            .iter()
            .all(|run| run.contains("balanced balanced gpu"))
    );

    // A second instance cannot delete a job that a live one owns.
    let (_, beside) = wait(world.start_beside(&host, vec![])).unwrap();
    let deleted = wait(beside.delete_job(&first, true)).unwrap();
    assert_eq!(deleted, Deletion::OwnedElsewhere);
    assert!(
        wait(beside.store().load_manifest(&first))
            .unwrap()
            .is_some()
    );

    // While a manifest generation is damaged, an unreferenced blob needs confirmation too, since that generation may name it.
    use artefact_store::conformance::Harness as _;
    drop((owned, beside));
    let extra = wait(own_named(&orchestrator, "damaged")).unwrap();
    let photo = wait(orchestrator.add_input(&extra, b"only the newest names this")).unwrap();
    let blob = key(&extra.manifest(), photo);
    let newest = wait(
        orchestrator
            .store()
            .load_manifest(&"damaged".parse().unwrap()),
    );
    let generation = newest.unwrap().unwrap().generation;
    drop(extra);
    let damaged = Key::manifest(&"damaged".parse().unwrap(), generation);
    wait(world.disk.flip_bit(&damaged, 70)).unwrap();
    let list = wait(orchestrator.reclaim_list()).unwrap();
    assert_eq!(list.unreferenced, [(blob.clone(), 26)]);
    let asked = wait(orchestrator.delete_blob(&blob, false)).unwrap();
    assert_eq!(
        asked,
        Deletion::NeedsConfirmation(vec!["damaged".parse().unwrap()])
    );
    let before = stored(&world);
    assert_eq!(
        wait(orchestrator.delete_blob(&blob, true)),
        Ok(Deletion::Done)
    );
    assert_eq!(before - stored(&world), 26);
}

/// The bytes of the newest manifest of the mock job.
fn manifest_size(manifest: &JobManifest) -> usize {
    encode(manifest).unwrap().len()
}

#[test]
fn manifest_within_chunk() {
    // Each tile is a payload of its own, and the names of all of them would fill several chunks.
    const TILES: usize = 2000;
    let world = World::new();
    let chunk = world.chunk.get();
    assert!(TILES * ContentAddress::from_digest([0; 32]).to_string().len() > chunk);
    let tiled = Order::new().told(Reconstruction, &format!("tiles:{TILES}"));
    let (host, orchestrator, owned) = begin(&world, &tiled);
    let submitted = manifest_size(&owned.manifest());
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    let manifest = owned.manifest();
    assert!(manifest_size(&manifest) < chunk);

    // Every output is kept, and no tile, whose blobs go with the job's end.
    for address in manifest.outputs.values().flatten() {
        let record = &manifest.artefacts[address];
        assert!(wait(orchestrator.store().has_payload(record)).unwrap());
    }
    for number in [0, TILES - 1] {
        let bytes = format!("tile {number}");
        let tile = wait(orchestrator.store().address(bytes.as_bytes())).unwrap();
        assert!(!manifest.artefacts.contains_key(&tile));
    }
    let blobs = wait(orchestrator.store().storage().list(BLOBS)).unwrap();
    let chunks = manifest.artefacts.values().flat_map(|kept| &kept.chunks);
    assert_eq!(blobs.len(), chunks.collect::<BTreeSet<_>>().len());

    // A chunk that holds the job's inputs and not its outputs: the job fails, and nothing of it is called missing.
    let finished = manifest_size(&manifest);
    let world = World::new();
    world.chunk.set(usize::midpoint(submitted, finished));
    let (host, orchestrator, owned) = begin(&world, &Order::new());
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Failed));
    let unfit = |manifest: &JobManifest| {
        let reason = manifest.diagnostic.as_ref().map(|found| &found.reason);
        manifest.state == JobState::Failed
            && manifest.troubles.is_empty()
            && clear(manifest)
            && reason.is_some_and(|reason| reason.contains("state record: larger than one chunk"))
    };
    assert!(
        unfit(&owned.manifest()),
        "{:?}",
        owned.manifest().diagnostic
    );
    drop((host, orchestrator, owned));
    let (_, _, owned) = relaunch(&world);
    assert!(
        unfit(&owned.manifest()),
        "{:?}",
        owned.manifest().diagnostic
    );
}

#[test]
fn resume_earliest_stage() {
    // The second run of reconstruction gives the same bytes or, with another salt at the lower tier, different ones.
    for (command, repeated) in [("", false), ("salt:other@reduced", true)] {
        let world = World::new();
        let order = Order::new()
            .told(Reconstruction, command)
            .told(Export, "fail");
        let (host, orchestrator, owned) = begin(&world, &order);
        let state = run(&host, &orchestrator, &owned);
        assert_eq!(
            state,
            Some(JobState::Running),
            "the export attempt ended alone"
        );
        let done = owned.manifest();
        assert_eq!(done.stages.len(), 4);
        drop(owned);
        let photo = output(&done, Ingestion);
        // Items of three stages: the photograph's record, the mask, and what reconstruction and solidifying gave.
        let mask = done.outputs[&Ingestion][1];
        let shape = output(&done, Reconstruction);
        let solid = output(&done, Solidification);
        for lost in [photo, mask, shape, solid] {
            assert!(world.disk.lose(&key(&done, lost)));
        }
        let (host, orchestrator, owned) = relaunch(&world);
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::ArtefactEvicted)
        );
        let all = BTreeSet::from([
            Item::Input(photo),
            Item::Artefact(mask),
            Item::Artefact(shape),
            Item::Artefact(solid),
        ]);
        assert_eq!(named(&owned.manifest()), all);
        // The photograph is requested, and nothing runs without it.
        assert_eq!(
            resume(&host, &orchestrator, &owned),
            JobState::ArtefactEvicted
        );
        assert!(host.runs().is_empty());
        let offers = wait(orchestrator.offers(&owned)).unwrap();
        assert!(
            offers.contains(&Offer::Supply(vec![Item::Input(photo)])),
            "{offers:?}"
        );
        let raw = raw_photo(&done, photo);
        let supplied = wait(orchestrator.add_input(&owned, &raw)).unwrap();
        assert_eq!(supplied, photo);

        // Nothing begins before there is room.
        world.disk.set_capacity(Some(stored(&world)));
        assert_eq!(
            resume(&host, &orchestrator, &owned),
            JobState::StorageExhausted
        );
        assert!(host.runs().is_empty());
        world.disk.set_capacity(None);

        if repeated {
            // A lower tier is what makes the mock give other bytes.
            let command = Order::new()
                .told(Reconstruction, "salt:other")
                .told(Export, "fail");
            let mut request = owned.manifest().request.unwrap();
            request.components = command.components;
            wait(orchestrator.start(&owned, request)).unwrap();
        }
        resume(&host, &orchestrator, &owned);
        let runs: Vec<_> = host
            .runs()
            .iter()
            .map(|run| run.split(' ').next().unwrap().to_owned())
            .collect();
        // Calibration read only what came back unchanged, so it never runs again.
        let expected = [
            "ingestion-and-masking",
            "geometry-reconstruction",
            "solidifying-and-printability",
            "export",
        ];
        assert_eq!(runs, expected, "{command}");
    }

    // With only the shape gone, the same bytes repeat no later stage and other bytes repeat each that read them.
    for salt in ["", "salt:other"] {
        let world = World::new();
        let (host, orchestrator, owned) = begin(&world, &Order::new());
        assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
        let done = owned.manifest();
        assert!(world.disk.lose(&key(&done, output(&done, Reconstruction))));
        let viewed = host
            .drive(orchestrator.view(&owned, Reconstruction))
            .unwrap();
        assert_eq!(viewed, Ok(JobState::ArtefactEvicted));
        let mut request = owned.manifest().request.unwrap();
        request.components = Order::new().told(Reconstruction, salt).components;
        wait(orchestrator.start(&owned, request)).unwrap();
        let first = host.runs().len();
        let goal = Goal::View(Reconstruction);
        host.drive(orchestrator.resume(&owned, goal))
            .unwrap()
            .unwrap();
        host.drive(orchestrator.export(&owned, ExportFormat::ThreeMf))
            .unwrap()
            .unwrap();
        let runs = &host.runs()[first..];
        let later: &[&str] = if salt.is_empty() {
            &[]
        } else {
            &["solidifying", "export"]
        };
        assert!(runs[0].starts_with("geometry-reconstruction"));
        assert_eq!(runs.len() - 1, later.len(), "{runs:?}");
        assert!(
            runs[1..]
                .iter()
                .zip(later)
                .all(|(run, stage)| run.starts_with(stage))
        );
        assert_eq!(owned.manifest().state, JobState::Completed);
    }
}

/// The bytes of a photograph's record, made again as the fixture makes them.
fn raw_photo(manifest: &JobManifest, photo: ContentAddress) -> Vec<u8> {
    let record = &manifest.artefacts[&photo];
    let raw = core_contracts::schema::RawInput {
        image: record.references[0],
        display_name: "photo-0".to_owned(),
        width: 1,
        height: 1,
        focal_length_px: None,
        subject_distance_m: None,
    };
    encode(&raw).unwrap()
}

#[test]
fn cpu_retry_once() {
    let runs = |host: &MockHost| {
        let runs = host.lines("run geometry-reconstruction");
        let tail = |run: &String| run["run geometry-reconstruction ".len()..].to_owned();
        runs.iter().map(tail).collect::<Vec<_>>()
    };
    // Exhaustion reported, and exhaustion by the death of the worker and of the process.
    for act in ["oom", "trap", "hang"] {
        let world = World::new();
        let command = format!("{act}@gpu");
        let order = Order::new()
            .on(Minimum, "gpu")
            .told(Reconstruction, &command);
        let (mut host, mut orchestrator, mut owned) = begin(&world, &order);
        if act == "hang" {
            host.when("hang", Deed::KillProcess);
            assert_eq!(run(&host, &orchestrator, &owned), None);
            assert_eq!(runs(&host).len(), 1);
            drop(owned);
            (host, orchestrator, owned) = relaunch(&world);
        }
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::Completed),
            "{act}"
        );
        assert_eq!(
            runs(&host).last().unwrap(),
            &format!("minimum minimum cpu [{command}]")
        );
        assert_eq!(runs(&host).len(), if act == "hang" { 1 } else { 2 });

        // Exhausted there too, it is not tried again.
        let world = World::new();
        let order = Order::new().on(Minimum, "gpu").told(Reconstruction, act);
        let (mut host, mut orchestrator, mut owned) = begin(&world, &order);
        let mut total = 0;
        if act == "hang" {
            for _ in 0..2 {
                host.when("hang", Deed::KillProcess);
                assert_eq!(run(&host, &orchestrator, &owned), None);
                total += runs(&host).len();
                drop(owned);
                (host, orchestrator, owned) = relaunch(&world);
            }
        }
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::Halted),
            "{act}"
        );
        total += runs(&host).len();
        assert_eq!(total, 2, "{act}");
    }

    // On the CPU with a weight in use, what replaces the weight runs once: the weight-free component, or the route that a custom model replaced.
    for (weight_free, state, count) in [
        (Some("salt:weight-free"), JobState::Completed, 2),
        (Some("salt:replaced-route,oom"), JobState::Halted, 2),
        (None, JobState::Halted, 1),
    ] {
        let world = World::new();
        let order = Order::new().on(Minimum, "cpu");
        let order = order.weighted(Reconstruction, "oom", WEIGHT, weight_free);
        let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
        let owned = wait(own(&orchestrator)).unwrap();
        wait(add_weight(&orchestrator, &owned, WEIGHT)).unwrap();
        wait(order.submit(&orchestrator, &owned)).unwrap();
        assert_eq!(run(&host, &orchestrator, &owned), Some(state));
        assert_eq!(runs(&host).len(), count, "{weight_free:?}");
        if let Some(command) = weight_free {
            assert!(runs(&host)[1].contains(command));
        }
    }

    // From the GPU, both retries follow each other.
    let world = World::new();
    let order = Order::new().on(Minimum, "gpu");
    let order = order.weighted(Reconstruction, "oom", WEIGHT, Some("salt:free"));
    let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    wait(add_weight(&orchestrator, &owned, WEIGHT)).unwrap();
    wait(order.submit(&orchestrator, &owned)).unwrap();
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    let expected = [
        "minimum balanced gpu [oom]",
        "minimum minimum cpu [oom]",
        "minimum minimum cpu [salt:free]",
    ];
    assert_eq!(runs(&host), expected);
}

/// A stream in memory.
#[derive(Default)]
struct Bytes {
    bytes: Vec<u8>,
    read: usize,
    largest: usize,
}

impl Sink for Bytes {
    fn write<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), String>> {
        self.largest = self.largest.max(bytes.len());
        self.bytes.extend_from_slice(bytes);
        Box::pin(std::future::ready(Ok(())))
    }
}

impl Source for Bytes {
    fn read(&mut self, length: usize) -> LocalFuture<'_, Result<Vec<u8>, String>> {
        let piece = self
            .bytes
            .get(self.read..self.read + length)
            .map(<[u8]>::to_vec);
        self.read += length;
        let piece = piece.ok_or_else(|| "the stream ends too early".to_owned());
        Box::pin(std::future::ready(piece))
    }

    fn at_end(&mut self) -> LocalFuture<'_, Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.read == self.bytes.len())))
    }
}

/// The piece of a stream that follows its eight magic bytes.
fn head(bytes: &[u8]) -> &[u8] {
    let length = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
    &bytes[16..16 + length]
}

#[test]
fn clean_halt() {
    for (act, calibrated) in [("oom", false), ("hang", true)] {
        let world = World::new();
        let mut order = Order::new().on(Reduced, "gpu").told(Solidification, act);
        order.calibrated = calibrated;
        let (mut host, mut orchestrator, mut owned) = begin(&world, &order);
        if act == "hang" {
            // Reduced, minimum, and the CPU: the last retry ends in the death of the process.
            for _ in 0..3 {
                host.when("hang", Deed::KillProcess);
                assert_eq!(run(&host, &orchestrator, &owned), None);
                drop(owned);
                (host, orchestrator, owned) = relaunch(&world);
            }
        }
        assert_eq!(
            run(&host, &orchestrator, &owned),
            Some(JobState::Halted),
            "{act}"
        );
        let ran = host.runs().len();
        assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Halted));
        assert_eq!(host.runs().len(), ran, "a halted job launches nothing");
        let report = owned.manifest().halt.unwrap();
        assert_eq!(
            (report.stage, report.peak.bytes),
            (Solidification, peak(Minimum))
        );
        assert!(report.peak.derivation.contains("minimum tier"));
        assert_eq!(
            (report.backend.as_str(), report.component.as_deref()),
            ("cpu", Some(act))
        );
        for stage in [Ingestion, Calibration, Reconstruction] {
            assert!(owned.manifest().stages.contains_key(&stage), "{stage}");
        }
        drop(owned);
        let (host, orchestrator, owned) = relaunch(&world);
        assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Halted));
        assert!(host.runs().is_empty(), "it stays halted after a relaunch");

        let offers = wait(orchestrator.offers(&owned)).unwrap();
        let unitless = !calibrated;
        assert_eq!(
            offers,
            [Offer::DiagnosticGeometry { unitless }, Offer::Bundle]
        );
        let mut diagnostic = Bytes::default();
        wait(orchestrator.export_diagnostic(&owned, &mut diagnostic)).unwrap();
        let header: DiagnosticGeometry = decode(head(&diagnostic.bytes)).unwrap();
        assert!(header.label.contains("diagnostic") && header.label.contains("not printable"));
        assert_eq!(header.units == "unitless", unitless);
        assert_eq!(header.stage, Reconstruction);

        let mut bundle = Bytes::default();
        wait(orchestrator.export_bundle(&owned, &mut bundle)).unwrap();
        // A host with more memory, whose fourth stage has room: the mock's command there does its work.
        let larger = World::new();
        larger.budget.set(8 * world.budget.get());
        let (host, orchestrator) = wait(larger.start(vec![trusted()])).unwrap();
        wait(orchestrator.import_bundle(JOB.parse().unwrap(), &mut bundle)).unwrap();
        let owned = wait(own(&orchestrator)).unwrap();
        let mut request = owned.manifest().request.unwrap();
        request.components.clear();
        wait(orchestrator.start(&owned, request)).unwrap();
        let state = run(&host, &orchestrator, &owned);
        let runs = host.runs();
        if calibrated {
            assert_eq!(
                (state, runs.len()),
                (Some(JobState::Completed), 2),
                "{runs:?}"
            );
        } else {
            // Without a scale the solid is made and nothing is exported (`A-050`).
            assert_eq!(
                (state, runs.len()),
                (Some(JobState::Running), 1),
                "{runs:?}"
            );
            assert!(owned.last_failure().unwrap().reason.contains("scale"));
        }
        assert!(runs[0].starts_with("solidifying") && runs[0].contains("reduced balanced gpu"));
    }
}

/// Imports `bundle` into an empty store and returns what the store then holds.
fn import(bundle: Vec<u8>) -> (Result<(), BundleError>, u64, bool) {
    let world = World::new();
    let (_, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
    let mut source = Bytes {
        bytes: bundle,
        ..Bytes::default()
    };
    let imported = wait(orchestrator.import_bundle(JOB.parse().unwrap(), &mut source));
    let jobs = wait(orchestrator.store().jobs()).unwrap();
    (imported, world.disk.used(), jobs.is_empty())
}

#[test]
fn hostile_bundle() {
    let world = World::new();
    let (host, orchestrator, owned) = begin(&world, &Order::new());
    wait(add_weight(&orchestrator, &owned, WEIGHT)).unwrap();
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    let mut good = Bytes::default();
    wait(orchestrator.export_bundle(&owned, &mut good)).unwrap();
    let good = good.bytes;
    assert_eq!(import(good.clone()).0, Ok(()));

    let text = String::from_utf8(head(&good).to_vec()).unwrap();
    let with = |changed: &str| {
        let mut bundle = good[..8].to_vec();
        bundle.extend((changed.len() as u64).to_le_bytes());
        bundle.extend(changed.as_bytes());
        bundle.extend(&good[16 + text.len()..]);
        bundle
    };
    let photo = output(&owned.manifest(), Ingestion).to_string();
    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    let refused = [
        ("a path as job", with(&text.replace(JOB, "../../etc"))),
        (
            "a path as address",
            with(&text.replacen(&photo, "../../../outside", 1)),
        ),
        ("no manifest", with("{\"schema\":\"job-manifest\"}")),
        (
            "another schema",
            with(&text.replacen("job-manifest", "mesh", 1)),
        ),
        (
            "a later version",
            with(&text.replacen("\"major\":1", "\"major\":2", 1)),
        ),
        ("a blob that differs", flipped),
        ("a blob too few", good[..good.len() - 4].to_vec()),
        ("bytes too many", [good.clone(), vec![0]].concat()),
        (
            "a piece without end",
            [&good[..8], &u64::MAX.to_le_bytes()].concat(),
        ),
        ("no bundle", b"not a bundle at all".to_vec()),
    ];
    for (what, bundle) in refused {
        assert_ne!(bundle, good, "{what} changes nothing");
        let (imported, used, empty) = import(bundle);
        assert!(
            matches!(imported, Err(BundleError::Refused(_))),
            "{what}: {imported:?}"
        );
        assert!(empty && used == 0, "{what} left {used} bytes");
    }
    // The manifest is consistent with itself, and only the application's own trust anchor can tell.
    let unknown = with(&text.replace(WEIGHT, "evil/weight-1"));
    let (imported, used, empty) = import(unknown);
    assert_eq!(
        imported,
        Err(BundleError::UnknownWeight("evil/weight-1".to_owned()))
    );
    assert!(empty && used == 0);

    // The bundle holds a passing verdict and a finished export. Neither is offered, and the solid that fails here is never exported.
    let world = World::new();
    let (host, orchestrator) = wait(world.start(vec![trusted()])).unwrap();
    let mut source = Bytes {
        bytes: good,
        ..Bytes::default()
    };
    wait(orchestrator.import_bundle(JOB.parse().unwrap(), &mut source)).unwrap();
    let owned = wait(own(&orchestrator)).unwrap();
    let manifest = owned.manifest();
    assert!(
        !manifest.stages.contains_key(&Solidification) && !manifest.stages.contains_key(&Export)
    );
    assert_eq!(manifest.state, JobState::Running);
    assert!(
        !wait(orchestrator.offers(&owned))
            .unwrap()
            .contains(&Offer::PrintableExport)
    );
    let mut request = manifest.request.unwrap();
    request.components = Order::new().told(Solidification, "salt:open").components;
    wait(orchestrator.start(&owned, request)).unwrap();
    run(&host, &orchestrator, &owned);
    let manifest = owned.manifest();
    let Some(StageOutput::Solidification(solid)) = manifest
        .stages
        .get(&Solidification)
        .map(|r| r.output.clone())
    else {
        panic!("the fourth stage did not run");
    };
    let verdict: GateVerdict = {
        let record = &manifest.artefacts[&solid.verdict.address()];
        decode(&wait(orchestrator.store().read(record)).unwrap()).unwrap()
    };
    assert!(!verdict.passed());
    assert!(
        !wait(orchestrator.offers(&owned))
            .unwrap()
            .contains(&Offer::PrintableExport)
    );
    let _ = host.drive(orchestrator.export(&owned, ExportFormat::Stl));
    assert!(host.lines("run export").is_empty());
    assert!(!owned.manifest().stages.contains_key(&Export));
}

#[test]
fn watchdog() {
    let minutes = |count: u64| count * 60_000;
    // Default limits, and each of them changed.
    for changed in [None, Some(minutes(3))] {
        for command in ["hang", "stall"] {
            let world = World::new();
            let (host, orchestrator, owned) =
                begin(&world, &Order::new().told(Reconstruction, command));
            if let Some(limit) = changed {
                orchestrator.set_limit(TimeLimit::Heartbeat, limit);
            }
            assert_eq!(
                run(&host, &orchestrator, &owned),
                Some(JobState::TimedOut),
                "{command}"
            );
            let limit = changed.unwrap_or(LIMITS.heartbeat);
            let waited = host.waited();
            assert!(
                waited > limit && waited <= limit + 2 * LIMITS.tick,
                "{command} {waited}"
            );
            assert_eq!(owned.manifest().exceeded, Some(TimeLimit::Heartbeat));
            let offers = wait(orchestrator.offers(&owned)).unwrap();
            assert!(offers.contains(&Offer::LongerLimit(TimeLimit::Heartbeat)));
        }
        // An export reports no work unit, so it has a deadline: `brep_timeout` for an exact one.
        for (format, limit, state) in [
            (
                ExportFormat::Stl,
                TimeLimit::StageDeadline,
                JobState::TimedOut,
            ),
            (
                ExportFormat::Step,
                TimeLimit::ExactExport,
                JobState::AwaitingChoice,
            ),
        ] {
            let world = World::new();
            let mut order = Order::new().told(Export, "units:1000000");
            order.format = format;
            let (host, orchestrator, owned) = begin(&world, &order);
            if let Some(changed) = changed {
                orchestrator.set_limit(limit, changed);
            }
            assert_eq!(run(&host, &orchestrator, &owned), Some(state));
            let allowed = changed.unwrap_or(LIMITS.get(limit));
            let waited = host.waited();
            assert!(
                waited > allowed && waited <= allowed + 2 * LIMITS.tick,
                "{format} {waited}"
            );
            let offers = wait(orchestrator.offers(&owned)).unwrap();
            assert!(offers.contains(&Offer::LongerLimit(limit)), "{offers:?}");
        }
    }

    // A stage that keeps finishing work units may take as long as it needs.
    let world = World::new();
    let units = 2 * LIMITS.stage_deadline / LIMITS.tick;
    let command = format!("units:{units}");
    let (host, orchestrator, owned) = begin(&world, &Order::new().told(Reconstruction, &command));
    assert_eq!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
    assert!(host.waited() > LIMITS.stage_deadline);

    // Each limit, exceeded and then raised, lets the rerun complete.
    for (stage, format, limit, value) in [
        (
            Reconstruction,
            ExportFormat::Stl,
            TimeLimit::Heartbeat,
            LIMITS.heartbeat,
        ),
        (
            Export,
            ExportFormat::Stl,
            TimeLimit::StageDeadline,
            LIMITS.stage_deadline,
        ),
        (
            Export,
            ExportFormat::Step,
            TimeLimit::ExactExport,
            LIMITS.exact_export,
        ),
    ] {
        let world = World::new();
        let mut order = Order::new().told(stage, &format!("wait:{}", 2 * value));
        order.format = format;
        let (host, orchestrator, owned) = begin(&world, &order);
        assert_ne!(run(&host, &orchestrator, &owned), Some(JobState::Completed));
        assert_eq!(owned.manifest().exceeded, Some(limit));
        orchestrator.set_limit(limit, 3 * value);
        assert_eq!(
            resume(&host, &orchestrator, &owned),
            JobState::Completed,
            "{limit:?}"
        );
    }
}
