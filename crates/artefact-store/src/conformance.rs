//! The cases that every storage, digest, and lock adapter must pass.
//!
//! Each case is an ordinary asynchronous function that returns what went wrong, so that a browser or a device can run it as well as `cargo test`.

use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::{StageKind, StepKind};

use crate::digest::{Digest, VECTORS};
use crate::lock::LockProvider;
use crate::manifest::{AttemptMarker, FencingToken, Generation, JobId, JobManifest};
use crate::storage::{BLOBS, Key, Storage, StorageError, WEIGHTS};
use crate::store::{ArtefactStore, LoadedManifest, StoreError, StoredPayload, WeightAnchor};

/// When an injected fault damages a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// While the bytes are staged.
    Staged,
    /// When the staged bytes become the published ones.
    Stored,
}

/// What a host's test harness can do to the storage under test.
pub trait Harness {
    /// Opens the storage as a newly started process, which ends the previous one.
    fn open(&self) -> LocalFuture<'_, Result<Rc<dyn Storage>, String>>;

    /// Lets the current process finish `steps` more write steps, and ends it in the middle of the next one.
    fn kill_after(&self, steps: u64);

    /// Flips one bit of the next write, at `moment`, to a key that starts with `prefix`.
    fn corrupt_next(&self, moment: Moment, prefix: &str);

    /// Flips one bit of a published item.
    fn flip_bit<'a>(&'a self, key: &'a Key, byte: usize) -> LocalFuture<'a, Result<(), String>>;
}

/// What a case returns: nothing, or what went wrong.
pub type Outcome = Result<(), String>;

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err(format!($($message)+));
        }
    };
}

/// A chunk size that keeps the cases small and still holds their manifests.
const CHUNK: usize = 4096;

fn text(error: impl ToString) -> String {
    error.to_string()
}

async fn open(harness: &dyn Harness, digest: &Rc<dyn Digest>) -> Result<ArtefactStore, String> {
    let storage = harness.open().await?;
    ArtefactStore::open(storage, Rc::clone(digest), CHUNK)
        .await
        .map_err(text)
}

/// `length` bytes that no two chunks share.
fn payload(length: usize, seed: u8) -> Vec<u8> {
    let bytes = (0..length).map(|index| (index / CHUNK * 31 + index * 7) as u8 ^ seed);
    bytes.collect()
}

fn job(name: &str) -> Result<JobId, String> {
    name.parse().map_err(text)
}

fn marker(generation: Generation) -> AttemptMarker {
    AttemptMarker {
        token: FencingToken(generation),
        stage: StageKind::Reconstruction,
        step_kind: StepKind::Stage,
        last_step: None,
        memory_tier: MemoryTier::Balanced,
        quality_tier: QualityTier::Balanced,
        backend: "cpu".to_owned(),
        component: None,
    }
}

fn naming(mut manifest: JobManifest, payloads: &[&StoredPayload]) -> JobManifest {
    for payload in payloads {
        let record = payload.record.clone();
        manifest.artefacts.insert(payload.address, record);
    }
    manifest
}

async fn load(store: &ArtefactStore, job: &JobId) -> Result<LoadedManifest, String> {
    let loaded = store.load_manifest(job).await.map_err(text)?;
    loaded.ok_or_else(|| "the job has no manifest".to_owned())
}

/// Every published chunk must match the digest in its key.
async fn no_partial_chunk(storage: &dyn Storage, digest: &dyn Digest) -> Outcome {
    for prefix in [BLOBS, WEIGHTS] {
        for key in storage.list(prefix).await.map_err(text)? {
            let bytes = storage.read(&key).await.map_err(text)?.unwrap_or_default();
            let found = ContentAddress::from_digest(digest.digest(&bytes).await?);
            let expected = &key.as_str()[prefix.len()..];
            ensure!(found.to_string() == expected, "{key} holds partial bytes");
        }
    }
    Ok(())
}

/// The write whose every step [`interrupted_publish`] interrupts: an artefact of several chunks, a weight, an export with its sidecar, and the manifest that names them with a marker.
async fn publish_everything(
    store: &ArtefactStore,
    base: &LoadedManifest,
    anchor: &WeightAnchor,
) -> Result<(), StoreError> {
    let artefact = store.put(&payload(3 * CHUNK + 5, 1)).await?;
    let mut chunks = [payload(CHUNK, 2), payload(CHUNK, 3)].into_iter();
    store.put_weight(anchor, async || chunks.next()).await?;
    let sidecar = store.put(&payload(40, 4)).await?;
    let export = store.put(&payload(CHUNK + 9, 5)).await?;
    let mut manifest = naming(base.manifest.clone(), &[&artefact, &sidecar, &export]);
    manifest.marker = Some(marker(base.next()));
    let outputs = vec![export.address, sidecar.address];
    manifest.outputs.insert(StageKind::Export, outputs);
    store.commit_manifest(Some(base), &manifest).await?;
    Ok(())
}

async fn weight_anchor(store: &ArtefactStore) -> Result<WeightAnchor, String> {
    let mut chunks = Vec::new();
    for seed in [2, 3] {
        let address = store.address(&payload(CHUNK, seed)).await;
        chunks.push(address.map_err(text)?);
    }
    Ok(WeightAnchor {
        identifier: "conformance-weight".to_owned(),
        chunks,
    })
}

/// A-018: a death at every write step leaves the old state or the new one, and nothing partial under a published name.
///
/// `fresh` gives an empty host for each step.
///
/// # Errors
/// Returns what was found partial.
pub async fn interrupted_publish<H: Harness>(
    fresh: impl Fn() -> H,
    digest: Rc<dyn Digest>,
) -> Outcome {
    let job = job("interrupted")?;
    // Without a death the write must succeed, so every failure below comes from the death.
    let host = fresh();
    let store = open(&host, &digest).await?;
    let anchor = weight_anchor(&store).await?;
    let first = JobManifest::new(job.clone());
    let base = store.commit_manifest(None, &first).await.map_err(text)?;
    publish_everything(&store, &base, &anchor)
        .await
        .map_err(text)?;

    for steps in 0.. {
        let host = fresh();
        let store = open(&host, &digest).await?;
        let anchor = weight_anchor(&store).await?;
        let first = JobManifest::new(job.clone());
        let base = store.commit_manifest(None, &first).await.map_err(text)?;
        host.kill_after(steps);
        let finished = publish_everything(&store, &base, &anchor).await.is_ok();

        let storage = host.open().await?;
        no_partial_chunk(storage.as_ref(), digest.as_ref()).await?;
        let store = ArtefactStore::open(storage, Rc::clone(&digest), CHUNK)
            .await
            .map_err(text)?;
        let after = load(&store, &job).await?;
        if after.manifest == first {
            ensure!(!finished, "a finished commit is not visible");
        } else {
            let outputs = after.manifest.outputs.get(&StageKind::Export);
            ensure!(
                outputs.is_some_and(|outputs| outputs.len() == 2)
                    && after.manifest.marker.is_some(),
                "step {steps} exposes part of a manifest"
            );
            for (address, record) in &after.manifest.artefacts {
                let read = store.read(record).await;
                ensure!(
                    read.is_ok(),
                    "step {steps} names {address} without its bytes"
                );
            }
        }
        if store.has_weight(&anchor).await.map_err(text)? {
            for index in 0..anchor.chunks.len() {
                store
                    .read_weight_chunk(&anchor, index)
                    .await
                    .map_err(text)?;
            }
        }
        if finished {
            ensure!(steps > 10, "only {steps} write steps were interrupted");
            return Ok(());
        }
    }
    Ok(())
}

/// A-059: the digest gives the published SHA-256 values, a store refuses any other digest, and a chunked payload's address joins the raw chunk digests.
///
/// # Errors
/// Returns the first difference.
pub async fn sha256_vectors(harness: &dyn Harness, digest: Rc<dyn Digest>) -> Outcome {
    /// SHA-256 with its last bit inverted.
    struct Other(Rc<dyn Digest>);
    impl Digest for Other {
        fn digest<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>> {
            Box::pin(async move {
                let mut digest = self.0.digest(bytes).await?;
                digest[31] ^= 1;
                Ok(digest)
            })
        }
    }

    for (message, expected) in VECTORS {
        let found = ContentAddress::from_digest(digest.digest(message).await?);
        ensure!(found.to_string() == *expected, "wrong digest {found}");
    }
    let other: Rc<dyn Digest> = Rc::new(Other(Rc::clone(&digest)));
    ensure!(
        open(harness, &other).await.is_err(),
        "a store opened with another digest than SHA-256"
    );

    let store = open(harness, &digest).await?;
    let bytes = payload(2 * CHUNK + 1, 6);
    let mut joined = Vec::new();
    for chunk in bytes.chunks(CHUNK) {
        joined.extend(digest.digest(chunk).await?);
    }
    let expected = ContentAddress::from_digest(digest.digest(&joined).await?);
    let stored = store.put(&bytes).await.map_err(text)?;
    ensure!(
        stored.address == expected,
        "a chunked payload has address {} instead of {expected}",
        stored.address
    );
    Ok(())
}

/// A-103: damaged blobs, chunks, weights, manifests, and markers return no bytes, and a damaged manifest gives way to the one before it.
///
/// # Errors
/// Returns what was read although it was damaged.
pub async fn bit_flip_read(harness: &dyn Harness, digest: Rc<dyn Digest>) -> Outcome {
    let store = open(harness, &digest).await?;
    let blob = store.put(&payload(100, 7)).await.map_err(text)?;
    let chunked = store.put(&payload(3 * CHUNK, 8)).await.map_err(text)?;
    for (stored, index) in [(&blob, 0), (&chunked, 1)] {
        let key = Key::blob(stored.record.chunks[index]);
        harness.flip_bit(&key, 9).await?;
        ensure!(
            matches!(
                store.read(&stored.record).await,
                Err(StoreError::Corrupt(_))
            ),
            "a damaged blob or chunk was returned"
        );
        ensure!(
            matches!(
                store.read(&stored.record).await,
                Err(StoreError::Missing(_))
            ),
            "a damaged blob or chunk is still at its address"
        );
    }

    let anchor = weight_anchor(&store).await?;
    let mut chunks = [payload(CHUNK, 2), payload(CHUNK, 3)].into_iter();
    let put = store.put_weight(&anchor, async || chunks.next()).await;
    put.map_err(text)?;
    harness.flip_bit(&Key::weight(anchor.chunks[1]), 0).await?;
    ensure!(
        store.read_weight_chunk(&anchor, 1).await.is_err(),
        "a damaged weight chunk was returned"
    );

    // One flip in the digest that precedes the manifest, one in its body, and one inside the marker.
    for (name, position) in [("digest", 0), ("body", 70), ("marker", usize::MAX)] {
        let store = open(harness, &digest).await?;
        let job = job(name)?;
        let first = JobManifest::new(job.clone());
        let base = store.commit_manifest(None, &first).await.map_err(text)?;
        let mut second = first.clone();
        second.marker = Some(marker(base.next()));
        let commit = store.commit_manifest(Some(&base), &second).await;
        let committed = commit.map_err(text)?;
        let key = Key::manifest(&job, committed.generation);
        let storage = harness.open().await?;
        let bytes = storage.read(&key).await.map_err(text)?.unwrap_or_default();
        let inside = String::from_utf8_lossy(&bytes).find("last_step");
        let position = if position == usize::MAX {
            inside.ok_or("the manifest holds no marker")?
        } else {
            position
        };
        harness.flip_bit(&key, position).await?;
        let store = open(harness, &digest).await?;
        let after = load(&store, &job).await?;
        ensure!(
            after.manifest == first && after.newest == committed.generation,
            "a manifest damaged in its {name} did not give way to the previous generation"
        );
        // A later commit keeps the damaged generation and does not reuse its number.
        let next = store.commit_manifest(Some(&after), &second).await;
        let next = next.map_err(text)?;
        ensure!(
            next.generation > committed.generation,
            "the number of a damaged generation was used again"
        );
        let storage = harness.open().await?;
        let kept = storage.read(&key).await.map_err(text)?;
        ensure!(kept.is_some(), "a damaged generation was removed");

        harness
            .flip_bit(&Key::manifest(&job, next.generation), 70)
            .await?;
        let previous = Key::manifest(&job, base.generation);
        harness.flip_bit(&previous, 70).await?;
        let store = open(harness, &digest).await?;
        ensure!(
            store.load_manifest(&job).await == Err(StoreError::Unreadable(job.clone())),
            "a job without an intact manifest was read"
        );
    }
    Ok(())
}

/// A-104: no write changes the bytes at a committed address, and a vacated address takes its own bytes again.
///
/// # Errors
/// Returns what was overwritten or refused wrongly.
pub async fn no_overwrite(harness: &dyn Harness, digest: Rc<dyn Digest>) -> Outcome {
    let store = open(harness, &digest).await?;
    let bytes = payload(100, 9);
    let stored = store.put(&bytes).await.map_err(text)?;
    let other = payload(100, 10);
    ensure!(
        store.restore(stored.address, &other).await == Err(StoreError::WrongBytes(stored.address)),
        "the store took other bytes for a committed address"
    );

    // The same attempt beneath the store, where only the adapter can refuse it.
    let storage = harness.open().await?;
    let key = Key::blob(stored.address);
    let staged = storage.stage(&key, 100).await.map_err(text)?;
    storage.append(staged, &other).await.map_err(text)?;
    storage.flush(staged).await.map_err(text)?;
    ensure!(
        storage.publish(&[staged]).await == Err(StorageError::Exists),
        "the adapter published over a committed address"
    );
    storage.discard(staged).await.map_err(text)?;
    let store = open(harness, &digest).await?;
    ensure!(
        store.read(&stored.record).await.as_ref() == Ok(&bytes),
        "the bytes at a committed address changed"
    );

    harness.flip_bit(&key, 3).await?;
    ensure!(
        store.read(&stored.record).await.is_err(),
        "damaged bytes were returned"
    );
    store.restore(stored.address, &bytes).await.map_err(text)?;
    ensure!(
        store.read(&stored.record).await == Ok(bytes),
        "a vacated address did not take its bytes again"
    );
    Ok(())
}

/// A-105: a bit flipped in the staged or the stored bytes of an artefact, a chunk, a weight, or a manifest with its marker prevents the commit.
///
/// # Errors
/// Returns what was committed although it was damaged.
pub async fn bit_flip_commit(harness: &dyn Harness, digest: Rc<dyn Digest>) -> Outcome {
    for (index, moment) in [Moment::Staged, Moment::Stored].into_iter().enumerate() {
        let store = open(harness, &digest).await?;
        let job = job(["staged", "stored"][index])?;
        let first = JobManifest::new(job.clone());
        let base = store.commit_manifest(None, &first).await.map_err(text)?;

        for length in [100, 2 * CHUNK] {
            harness.corrupt_next(moment, BLOBS);
            let bytes = payload(length, 11 + index as u8);
            let put = store.put(&bytes).await;
            // Bytes that are wrong before they are published never reach their address.
            ensure!(
                moment == Moment::Stored || put.is_err(),
                "a payload was published although its staged bytes were damaged"
            );
            let committed = match put {
                Ok(stored) => {
                    let manifest = naming(first.clone(), &[&stored]);
                    store.commit_manifest(Some(&base), &manifest).await.is_ok()
                }
                Err(_) => false,
            };
            ensure!(!committed, "{moment:?}: a damaged payload was committed");
        }

        let chunk = payload(CHUNK, 13 + index as u8);
        let anchor = WeightAnchor {
            identifier: "damaged-weight".to_owned(),
            chunks: vec![store.address(&chunk).await.map_err(text)?],
        };
        harness.corrupt_next(moment, WEIGHTS);
        let mut chunks = Some(chunk).into_iter();
        let stored = store.put_weight(&anchor, async || chunks.next()).await;
        ensure!(stored.is_err(), "{moment:?}: a damaged weight was accepted");
        ensure!(
            !store.has_weight(&anchor).await.map_err(text)?,
            "{moment:?}: a damaged weight counts as stored"
        );

        harness.corrupt_next(moment, &Key::manifests(&job));
        let mut manifest = first.clone();
        manifest.marker = Some(marker(base.next()));
        let commit = store.commit_manifest(Some(&base), &manifest).await;
        ensure!(
            commit.is_err(),
            "{moment:?}: a damaged manifest was committed"
        );
        let after = load(&store, &job).await?;
        ensure!(
            after.manifest == first,
            "{moment:?}: a damaged manifest took effect"
        );
        ensure!(
            moment == Moment::Stored || after.newest == base.newest,
            "a manifest was published although its staged bytes were damaged"
        );
    }
    Ok(())
}

/// A-134: a payload above the chunk size is stored only in chunks within it, which the manifest names and which fail alone.
///
/// # Errors
/// Returns the first difference.
pub async fn chunk_bound(harness: &dyn Harness, digest: Rc<dyn Digest>) -> Outcome {
    let store = open(harness, &digest).await?;
    let job = job("chunks")?;
    let bytes = payload(4 * CHUNK + 1, 15);
    let stored = store.put(&bytes).await.map_err(text)?;
    let manifest = naming(JobManifest::new(job.clone()), &[&stored]);
    store.commit_manifest(None, &manifest).await.map_err(text)?;

    let storage = harness.open().await?;
    let keys = storage.list(BLOBS).await.map_err(text)?;
    ensure!(keys.len() == 5, "{} chunks were stored", keys.len());
    for key in &keys {
        let size = storage.read(key).await.map_err(text)?.map(|b| b.len());
        ensure!(size.is_some_and(|size| size <= CHUNK), "{key} is too large");
    }

    let store = open(harness, &digest).await?;
    let named = load(&store, &job).await?.manifest;
    let record = named.artefacts.get(&stored.address);
    let record = record.ok_or("the manifest does not name the payload")?;
    let mut digests = Vec::new();
    for chunk in bytes.chunks(CHUNK) {
        digests.push(ContentAddress::from_digest(digest.digest(chunk).await?));
    }
    ensure!(
        record.chunks == digests,
        "the manifest does not hold each chunk's digest"
    );
    let joined: Vec<u8> = digests.iter().flat_map(|digest| *digest.digest()).collect();
    ensure!(
        stored.address == ContentAddress::from_digest(digest.digest(&joined).await?),
        "the payload's digest is not that of its joined chunk digests"
    );

    harness.flip_bit(&Key::blob(digests[2]), 100).await?;
    for index in 0..digests.len() {
        let read = store.read_chunk(record, index).await;
        ensure!(
            read.is_ok() == (index != 2),
            "chunk {index} does not verify on its own"
        );
    }
    Ok(())
}

/// A lock has one owner, until the owner releases it or is dropped.
///
/// # Errors
/// Returns who held the lock wrongly.
pub async fn lock_trait(locks: &dyn LockProvider) -> Outcome {
    let first = locks.try_acquire("job-a").await?;
    ensure!(first.is_some(), "a free lock was refused");
    ensure!(
        locks.try_acquire("job-a").await?.is_none(),
        "a second owner got a held lock"
    );
    ensure!(
        locks.try_acquire("job-b").await?.is_some(),
        "a held lock blocks another one"
    );
    drop(first);
    ensure!(
        locks.try_acquire("job-a").await?.is_some(),
        "a released lock was refused"
    );
    Ok(())
}
