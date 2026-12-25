//! Writes that a harness interrupts or refuses at every step, and the store's own conformance cases on a host's adapters.

use std::cell::RefCell;
use std::rc::Rc;

use artefact_store::conformance::{self, Harness, Moment, Outcome};
use artefact_store::manifest::{JobId, JobManifest};
use artefact_store::probe::Refusal;
use artefact_store::storage::{AreaId, Publication, StagedId};
use artefact_store::storage::{BLOBS, Key, Storage, StorageFuture, WEIGHTS};
use artefact_store::store::{ArtefactStore, StoredPayload, WeightAnchor};
use core_contracts::LocalFuture;
use core_contracts::names::StageKind;
use core_contracts::stage::Chunk;

use crate::scenario::{Action, Platform, Rule};

const TORN: &str = "torn";

fn text(error: impl ToString) -> String {
    error.to_string()
}

fn job() -> Result<JobId, String> {
    TORN.parse().map_err(text)
}

/// Bytes that fill two chunks and a part of a third.
fn payload(store: &ArtefactStore, seed: u8) -> Vec<u8> {
    let length = 2 * store.chunk_max() + 5;
    (0..length)
        .map(|index| (index / store.chunk_max()) as u8 ^ (index as u8) ^ seed)
        .collect()
}

fn small(seed: u8) -> Vec<u8> {
    vec![seed; 3000]
}

async fn weight(store: &ArtefactStore, seed: u8) -> Result<WeightAnchor, String> {
    let chunk = store.hash_chunk(&small(seed)).await.map_err(text)?;
    Ok(WeightAnchor {
        identifier: format!("weight-{seed}"),
        chunks: vec![chunk],
    })
}

fn name(manifest: &mut JobManifest, payload: &StoredPayload) {
    let record = payload.record.clone();
    manifest.artefacts.insert(payload.address, record);
}

/// Commits a manifest that names an artefact, and stores a weight.
pub(crate) async fn prepare(store: &ArtefactStore) -> Outcome {
    let first = store.put(&payload(store, 1)).await.map_err(text)?;
    let mut manifest = JobManifest::new(job()?);
    name(&mut manifest, &first);
    store.commit_manifest(None, &manifest).await.map_err(text)?;
    let anchor = weight(store, 2).await?;
    let mut chunks = Some(small(2)).into_iter();
    store
        .put_weight(&anchor, async || chunks.next())
        .await
        .map_err(text)
}

/// Writes an artefact, an input, a weight, an export with its sidecar, and the manifest with a marker that names them.
pub(crate) async fn publish(store: &ArtefactStore) -> Outcome {
    let base = store
        .load_manifest(&job()?)
        .await
        .map_err(text)?
        .ok_or("no first manifest")?;
    let mut manifest = base.manifest.clone();
    for bytes in [payload(store, 3), small(4)] {
        name(&mut manifest, &store.put(&bytes).await.map_err(text)?);
    }
    let anchor = weight(store, 5).await?;
    let mut chunks = Some(small(5)).into_iter();
    store
        .put_weight(&anchor, async || chunks.next())
        .await
        .map_err(text)?;
    let sidecar = store.put(&small(6)).await.map_err(text)?;
    let export = store.put(&payload(store, 7)).await.map_err(text)?;
    name(&mut manifest, &sidecar);
    name(&mut manifest, &export);
    manifest
        .outputs
        .insert(StageKind::Export, vec![export.address, sidecar.address]);
    manifest.marker = Some(marker(&base));
    store
        .commit_manifest(Some(&base), &manifest)
        .await
        .map(drop)
        .map_err(text)
}

fn marker(base: &artefact_store::store::LoadedManifest) -> artefact_store::manifest::AttemptMarker {
    artefact_store::manifest::AttemptMarker {
        token: artefact_store::manifest::FencingToken(base.next()),
        stage: StageKind::Reconstruction,
        step_kind: core_contracts::names::StepKind::Stage,
        last_step: None,
        memory_tier: core_contracts::ladder::MemoryTier::Balanced,
        quality_tier: core_contracts::ladder::QualityTier::Balanced,
        backend: "cpu".to_owned(),
        component: None,
    }
}

/// Everything published has the digest that its name says, what was committed first is unchanged, and the second manifest is there whole or not at all.
pub(crate) async fn check(store: &ArtefactStore) -> Outcome {
    for prefix in [BLOBS, WEIGHTS] {
        for key in store.storage().list(prefix).await.map_err(text)? {
            let bytes = store.storage().read(&key).await.map_err(text)?;
            let bytes = bytes.ok_or_else(|| format!("{key} is listed and absent"))?;
            let found = store.hash_chunk(&bytes).await.map_err(text)?;
            if key.chunk() != Some(found) {
                return Err(format!("{key} holds partial bytes"));
            }
        }
    }
    let loaded = store
        .load_manifest(&job()?)
        .await
        .map_err(text)?
        .ok_or("the job is gone")?;
    let first = store.address(&payload(store, 1)).await.map_err(text)?;
    let record = loaded
        .manifest
        .artefacts
        .get(&first)
        .ok_or("the first artefact is not named")?;
    if store.read(record).await.map_err(text)? != payload(store, 1) {
        return Err("the first artefact changed".to_owned());
    }
    let anchor = weight(store, 2).await?;
    let kept = store.read_weight_chunk(&anchor, 0).await.map_err(text)?;
    if kept.as_deref() != Some(&small(2)) {
        return Err("the first weight changed".to_owned());
    }
    let names = loaded.manifest.artefacts.len();
    let whole =
        names == 5 && loaded.manifest.marker.is_some() && loaded.manifest.outputs.len() == 1;
    let old = names == 1 && loaded.manifest.marker.is_none() && loaded.manifest.outputs.is_empty();
    if !whole && !old {
        return Err("part of a manifest is visible".to_owned());
    }
    for (address, record) in &loaded.manifest.artefacts {
        store
            .read(record)
            .await
            .map_err(|error| format!("{address}: {error}"))?;
    }
    Ok(())
}

/// Refuses one call after another of [`publish`] with `refusal`. Each refusal must reach the writer, and [`check`] must hold after it.
pub(crate) async fn rejections(
    platform: &dyn Platform,
    store: &ArtefactStore,
    refusal: Refusal,
) -> Outcome {
    for call in WRITES {
        for step in 0.. {
            let rule = Rule::new(call, "", Action::Refuse(refusal)).once_after(step);
            platform.arm(vec![rule]);
            let written = publish(store).await;
            platform.arm(Vec::new());
            check(store)
                .await
                .map_err(|error| format!("{refusal:?} at {call} {step}: {error}"))?;
            reset(store).await?;
            if written.is_ok() {
                break;
            }
        }
    }
    Ok(())
}

/// The calls of every adapter that write. A host that never makes one of them passes it at once.
const WRITES: [&str; 9] = [
    "create",
    "preallocate",
    "write",
    "F_FULLFSYNC",
    "fsync",
    "FlushFileBuffers",
    "flush",
    "rename",
    "transaction",
];

/// Takes the store back to what [`prepare`] left.
async fn reset(store: &ArtefactStore) -> Outcome {
    let id = job()?;
    let first = store.address(&payload(store, 1)).await.map_err(text)?;
    let loaded = store
        .load_manifest(&id)
        .await
        .map_err(text)?
        .ok_or("the job is gone")?;
    let record = loaded
        .manifest
        .artefacts
        .get(&first)
        .ok_or("the first artefact is not named")?;
    let kept: Vec<_> = record
        .chunks
        .iter()
        .map(|chunk| Key::blob(*chunk))
        .collect();
    let mut manifest = JobManifest::new(id.clone());
    manifest.artefacts.insert(first, record.clone());
    store.delete_job(&id).await.map_err(text)?;
    for key in store.storage().list(BLOBS).await.map_err(text)? {
        if !kept.contains(&key) {
            store.storage().remove(&key).await.map_err(text)?;
        }
    }
    let other = weight(store, 5).await?;
    for chunk in other.chunks {
        store
            .storage()
            .remove(&Key::weight(chunk))
            .await
            .map_err(text)?;
    }
    store
        .commit_manifest(None, &manifest)
        .await
        .map(drop)
        .map_err(text)
}

/// One case of the suite of `T-001` on the host's own storage and digest.
pub(crate) async fn conform(platform: &dyn Platform, case: &str) -> Outcome {
    let host = platform.host();
    let harness = Adapters {
        platform,
        corruption: Rc::default(),
    };
    let digest = host.digest();
    match case {
        "sha256" => conformance::sha256_vectors(&harness, digest).await,
        "no_overwrite" => conformance::no_overwrite(&harness, digest).await,
        "bit_flip_commit" => conformance::bit_flip_commit(&harness, digest).await,
        "chunk_bound" => conformance::chunk_bound(&harness, digest).await,
        "bit_flip_read" => conformance::bit_flip_read(&harness, digest).await,
        case => platform.own_case(case).await,
    }
}

type Corruption = Rc<RefCell<Option<(Moment, String)>>>;

/// The host's adapters as the conformance suite drives them.
struct Adapters<'a> {
    platform: &'a dyn Platform,
    corruption: Corruption,
}

impl Harness for Adapters<'_> {
    fn open(&self) -> LocalFuture<'_, Result<Rc<dyn Storage>, String>> {
        Box::pin(async move {
            let host = self.platform.host();
            let area = AreaId::try_from("conformance".to_owned()).map_err(text)?;
            let inner = host.storage().open(&area).await.map_err(text)?;
            let storage: Rc<dyn Storage> = Rc::new(Corrupting {
                inner,
                corruption: Rc::clone(&self.corruption),
                damaged: RefCell::default(),
                keys: RefCell::default(),
            });
            Ok(storage)
        })
    }

    /// No case that runs here needs it: a harness outside the process does the killing.
    fn kill_after(&self, _: u64) {}

    fn corrupt_next(&self, moment: Moment, prefix: &str) {
        self.corruption.replace(Some((moment, prefix.to_owned())));
    }

    fn flip_bit<'a>(&'a self, key: &'a Key, byte: usize) -> LocalFuture<'a, Result<(), String>> {
        self.platform.flip(key, byte)
    }
}

/// Changes the bytes of one write between the store and the adapter.
struct Corrupting {
    inner: Rc<dyn Storage>,
    corruption: Corruption,
    /// Staged items to replace by a damaged copy when they are published.
    damaged: RefCell<Vec<(StagedId, Vec<u8>)>>,
    keys: RefCell<Vec<(StagedId, Key)>>,
}

impl Corrupting {
    fn strikes(&self, moment: Moment, key: &Key) -> bool {
        let mut planned = self.corruption.borrow_mut();
        let strikes = planned
            .as_ref()
            .is_some_and(|(at, prefix)| *at == moment && key.as_str().starts_with(prefix));
        if strikes {
            planned.take();
        }
        strikes
    }

    fn key(&self, staged: StagedId) -> Option<Key> {
        let keys = self.keys.borrow();
        let mut keys = keys.iter();
        keys.find(|(id, _)| *id == staged)
            .map(|(_, key)| key.clone())
    }
}

fn flipped(bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    let middle = bytes.len() / 2;
    if let Some(byte) = bytes.get_mut(middle) {
        *byte ^= 1;
    }
    bytes
}

impl Storage for Corrupting {
    fn publication(&self) -> Publication {
        self.inner.publication()
    }

    fn stage<'a>(&'a self, key: &'a Key, size: u64) -> StorageFuture<'a, StagedId> {
        Box::pin(async move {
            let staged = self.inner.stage(key, size).await?;
            self.keys.borrow_mut().push((staged, key.clone()));
            Ok(staged)
        })
    }

    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let key = self.key(staged);
            if key
                .as_ref()
                .is_some_and(|key| self.strikes(Moment::Staged, key))
            {
                return self.inner.append(staged, &flipped(bytes)).await;
            }
            if key
                .as_ref()
                .is_some_and(|key| self.strikes(Moment::Stored, key))
            {
                self.damaged.borrow_mut().push((staged, flipped(bytes)));
            }
            self.inner.append(staged, bytes).await
        })
    }

    fn flush(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.inner.flush(staged)
    }

    fn read_staged(&self, staged: StagedId) -> StorageFuture<'_, Vec<u8>> {
        self.inner.read_staged(staged)
    }

    fn publish<'a>(&'a self, staged: &'a [StagedId]) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let mut items = staged.to_vec();
            for item in &mut items {
                let bytes = {
                    let mut damaged = self.damaged.borrow_mut();
                    let index = damaged.iter().position(|(id, _)| id == item);
                    index.map(|index| damaged.remove(index).1)
                };
                // The bytes change on their way from the staged item to the published one.
                if let (Some(bytes), Some(key)) = (bytes, self.key(*item)) {
                    self.inner.discard(*item).await?;
                    *item = self.inner.stage(&key, bytes.len() as u64).await?;
                    self.inner.append(*item, &bytes).await?;
                    self.inner.flush(*item).await?;
                }
            }
            self.inner.publish(&items).await
        })
    }

    fn discard(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.inner.discard(staged)
    }

    fn read<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Vec<u8>>> {
        self.inner.read(key)
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<Key>> {
        self.inner.list(prefix)
    }

    fn remove<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.inner.remove(key)
    }

    fn quarantine<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.inner.quarantine(key)
    }

    fn size<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<u64>> {
        self.inner.size(key)
    }

    fn map<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Chunk>> {
        self.inner.map(key)
    }

    fn claim<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.inner.claim(key)
    }

    fn areas(&self) -> StorageFuture<'_, Vec<AreaId>> {
        self.inner.areas()
    }

    fn claims<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Vec<Key>> {
        self.inner.claims(area)
    }

    fn clear<'a>(&'a self, area: &'a AreaId, claims: bool) -> StorageFuture<'a, ()> {
        self.inner.clear(area, claims)
    }

    fn write_scratch<'a>(&'a self, name: &'a JobId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        self.inner.write_scratch(name, bytes)
    }

    fn read_scratch<'a>(&'a self, name: &'a JobId) -> StorageFuture<'a, Vec<u8>> {
        self.inner.read_scratch(name)
    }

    fn reserve(&self, bytes: u64) -> StorageFuture<'_, ()> {
        self.inner.reserve(bytes)
    }
}
