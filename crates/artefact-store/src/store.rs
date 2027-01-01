//! The content-addressed store: what is staged, checked, published, and read back.

use std::collections::BTreeSet;
use std::fmt;
use std::rc::Rc;

use core_contracts::artefact::{CodecError, ContentAddress, decode, encode};
use core_contracts::stage::Chunk;
use serde::{Deserialize, Serialize};

use crate::digest::{Digest, VECTORS};
use crate::manifest::{ArtefactRecord, Generation, JobId, JobManifest};
use crate::storage::{Key, StagedId, Storage, StorageError};

/// Why the store refused an operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreError {
    /// The host refused a call on the named item.
    Storage {
        /// The item.
        item: String,
        /// The host's reason.
        error: StorageError,
    },
    /// The named item is not stored.
    Missing(String),
    /// The named item failed its reference digest. A stored one is no longer at its address.
    Corrupt(String),
    /// The bytes offered for an address are not the ones it stands for.
    WrongBytes(ContentAddress),
    /// The digest that the store was opened with is not SHA-256, or gave none.
    Digest(String),
    /// A newer manifest generation exists than the one that the commit was based on.
    Superseded,
    /// Manifest generations exist, and none of them is readable.
    Unreadable(JobId),
    /// The manifest cannot be encoded, or is larger than one chunk.
    Manifest(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage { item, error } => write!(f, "{item}: {error}"),
            Self::Missing(item) => write!(f, "{item} is not stored"),
            Self::Corrupt(item) => write!(f, "{item} fails its digest"),
            Self::WrongBytes(address) => write!(f, "the bytes offered for {address} differ"),
            Self::Digest(reason) => write!(f, "digest: {reason}"),
            Self::Superseded => f.write_str("a newer manifest generation exists"),
            Self::Unreadable(job) => write!(f, "no manifest of job {job} is readable"),
            Self::Manifest(reason) => write!(f, "manifest: {reason}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<CodecError> for StoreError {
    fn from(error: CodecError) -> Self {
        Self::Manifest(error.to_string())
    }
}

fn on(item: &impl ToString) -> impl FnOnce(StorageError) -> StoreError {
    let item = item.to_string();
    move |error| StoreError::Storage { item, error }
}

/// A published payload that no manifest names yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPayload {
    /// The payload's address.
    pub address: ContentAddress,
    /// How it is stored.
    pub record: ArtefactRecord,
}

/// The digests that the trust anchor gives for one weight (`A-105`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightAnchor {
    /// The weight's exact identifier.
    pub identifier: String,
    /// The digest of each chunk, in order.
    pub chunks: Vec<ContentAddress>,
}

/// The newest readable manifest of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedManifest {
    /// The generation that was read.
    pub generation: Generation,
    /// The newest generation that exists, readable or not.
    pub newest: Generation,
    /// Its content.
    pub manifest: JobManifest,
}

impl LoadedManifest {
    /// The generation that the next commit creates.
    #[must_use]
    pub const fn next(&self) -> Generation {
        Generation(self.newest.0 + 1)
    }
}

/// The store on one host's storage and digest.
#[derive(Clone)]
pub struct ArtefactStore {
    storage: Rc<dyn Storage>,
    digest: Rc<dyn Digest>,
    chunk_max: usize,
}

impl ArtefactStore {
    /// Opens the store. `chunk_max` is the threshold `store_chunk_max` in bytes.
    ///
    /// # Errors
    /// Returns [`StoreError::Digest`] if `digest` does not reproduce the published SHA-256 vectors, or `chunk_max` is zero.
    pub async fn open(
        storage: Rc<dyn Storage>,
        digest: Rc<dyn Digest>,
        chunk_max: usize,
    ) -> Result<Self, StoreError> {
        if chunk_max == 0 {
            return Err(StoreError::Digest("the chunk size is zero".to_owned()));
        }
        let store = Self {
            storage,
            digest,
            chunk_max,
        };
        for (message, expected) in VECTORS {
            if store.hash(message).await?.to_string() != *expected {
                return Err(StoreError::Digest("not SHA-256".to_owned()));
            }
        }
        Ok(store)
    }

    /// The storage beneath the store.
    #[must_use]
    pub fn storage(&self) -> &dyn Storage {
        self.storage.as_ref()
    }

    /// The largest chunk that the store writes, in bytes.
    #[must_use]
    pub const fn chunk_max(&self) -> usize {
        self.chunk_max
    }

    /// The digest of `bytes` as one chunk.
    ///
    /// # Errors
    /// Returns [`StoreError::Digest`] if the host gives none.
    pub async fn hash_chunk(&self, bytes: &[u8]) -> Result<ContentAddress, StoreError> {
        self.hash(bytes).await
    }

    /// Whether every chunk of a payload is stored. The chunks are not read.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub async fn has_payload(&self, record: &ArtefactRecord) -> Result<bool, StoreError> {
        for chunk in &record.chunks {
            let key = Key::blob(*chunk);
            if self.storage.size(&key).await.map_err(on(&key))?.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn hash(&self, bytes: &[u8]) -> Result<ContentAddress, StoreError> {
        let digest = self.digest.digest(bytes).await;
        digest
            .map(ContentAddress::from_digest)
            .map_err(StoreError::Digest)
    }

    /// The address of a payload with these chunks: the only chunk's digest, or the digest of all of them joined as raw values (`A-059`).
    async fn join(&self, chunks: &[ContentAddress]) -> Result<ContentAddress, StoreError> {
        if let [only] = chunks {
            return Ok(*only);
        }
        let joined: Vec<u8> = chunks.iter().flat_map(|chunk| *chunk.digest()).collect();
        self.hash(&joined).await
    }

    /// The address that `bytes` have, or would have, in this store.
    ///
    /// # Errors
    /// Returns [`StoreError::Digest`] if the host gives no digest.
    pub async fn address(&self, bytes: &[u8]) -> Result<ContentAddress, StoreError> {
        let mut chunks = Vec::new();
        for chunk in self.split(bytes) {
            chunks.push(self.hash(chunk).await?);
        }
        self.join(&chunks).await
    }

    /// Splits a payload into its chunks. An empty payload has one empty chunk.
    fn split<'a>(&self, bytes: &'a [u8]) -> Vec<&'a [u8]> {
        if bytes.is_empty() {
            return vec![bytes];
        }
        bytes.chunks(self.chunk_max).collect()
    }

    /// Stages `bytes` for `key` and returns only once the staged copy reads back right.
    async fn stage(&self, key: &Key, bytes: &[u8]) -> Result<StagedId, StoreError> {
        let size = bytes.len() as u64;
        let staged = self.storage.stage(key, size).await.map_err(on(key))?;
        let written = self.write_staged(staged, bytes).await;
        let copy = match written {
            Ok(copy) => copy,
            Err(error) => {
                // The write's own error is the one to report. What cannot be discarded now stays in the area for a collection.
                drop(self.storage.discard(staged).await);
                return Err(on(key)(error));
            }
        };
        if self.hash(&copy).await? != self.hash(bytes).await? {
            self.storage.discard(staged).await.map_err(on(key))?;
            return Err(StoreError::Corrupt(key.to_string()));
        }
        Ok(staged)
    }

    async fn write_staged(&self, staged: StagedId, bytes: &[u8]) -> Result<Vec<u8>, StorageError> {
        self.storage.append(staged, bytes).await?;
        self.storage.flush(staged).await?;
        self.storage.read_staged(staged).await
    }

    /// A stored item's bytes, mapped where the host maps it. `None` means that there is no such item.
    async fn bytes(&self, key: &Key) -> Result<Option<Chunk>, StorageError> {
        if let Some(mapped) = self.storage.map(key).await? {
            return Ok(Some(mapped));
        }
        Ok(self.storage.read(key).await?.map(Chunk::new))
    }

    /// Reads one chunk that must have the digest `expected`. A chunk that has not, or whose bytes cannot be read, is quarantined.
    async fn chunk(&self, key: &Key, expected: ContentAddress) -> Result<Chunk, StoreError> {
        let stored = match self.bytes(key).await {
            Err(StorageError::Unreadable(_)) => {
                self.storage.quarantine(key).await.map_err(on(key))?;
                return Err(StoreError::Corrupt(key.to_string()));
            }
            stored => stored.map_err(on(key))?,
        };
        let bytes = stored.ok_or_else(|| StoreError::Missing(key.to_string()))?;
        if self.hash(&bytes).await? == expected {
            return Ok(bytes);
        }
        self.storage.quarantine(key).await.map_err(on(key))?;
        Err(StoreError::Corrupt(key.to_string()))
    }

    /// Whether the right chunk is stored. A damaged one counts as absent, since reading it vacates its address.
    async fn holds(&self, key: &Key, expected: ContentAddress) -> Result<bool, StoreError> {
        match self.chunk(key, expected).await {
            Ok(_) => Ok(true),
            Err(StoreError::Missing(_) | StoreError::Corrupt(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn put_chunk(&self, bytes: &[u8]) -> Result<ContentAddress, StoreError> {
        let address = self.hash(bytes).await?;
        let key = Key::blob(address);
        self.storage.claim(&key).await.map_err(on(&key))?;
        if self.holds(&key, address).await? {
            return Ok(address);
        }
        let staged = self.stage(&key, bytes).await?;
        match self.storage.publish(&[staged]).await {
            // Another writer published the same content first.
            Err(StorageError::Exists) => {
                self.storage.discard(staged).await.map_err(on(&key))?;
                self.chunk(&key, address).await?;
            }
            published => published.map_err(on(&key))?,
        }
        Ok(address)
    }

    /// Starts a payload that is written piece by piece, holding at most one chunk.
    #[must_use]
    pub const fn writer(&self) -> PayloadWriter<'_> {
        PayloadWriter {
            store: self,
            pending: Vec::new(),
            chunks: Vec::new(),
            size: 0,
        }
    }

    /// Stores a whole payload. It stays unreferenced until a manifest names it.
    ///
    /// # Errors
    /// Returns the host's refusal, or [`StoreError::Corrupt`] if a staged chunk does not read back right.
    pub async fn put(&self, bytes: &[u8]) -> Result<StoredPayload, StoreError> {
        let mut writer = self.writer();
        writer.append(bytes).await?;
        writer.finish().await
    }

    /// Writes `bytes` to an address that quarantine or eviction vacated. An address that is still occupied keeps its bytes.
    ///
    /// # Errors
    /// Returns [`StoreError::WrongBytes`], and writes nothing, if `bytes` are not what `address` stands for.
    pub async fn restore(
        &self,
        address: ContentAddress,
        bytes: &[u8],
    ) -> Result<StoredPayload, StoreError> {
        if self.address(bytes).await? != address {
            return Err(StoreError::WrongBytes(address));
        }
        self.put(bytes).await
    }

    /// Reads one verified chunk of a payload, or `None` past its end.
    ///
    /// # Errors
    /// Returns [`StoreError::Missing`] or [`StoreError::Corrupt`], and no bytes, if the chunk is not intact.
    pub async fn read_chunk(
        &self,
        record: &ArtefactRecord,
        index: usize,
    ) -> Result<Option<Chunk>, StoreError> {
        match record.chunks.get(index) {
            Some(chunk) => self.chunk(&Key::blob(*chunk), *chunk).await.map(Some),
            None => Ok(None),
        }
    }

    /// Reads a whole payload.
    ///
    /// # Errors
    /// As for [`ArtefactStore::read_chunk`].
    pub async fn read(&self, record: &ArtefactRecord) -> Result<Vec<u8>, StoreError> {
        let mut bytes = Vec::new();
        for chunk in &record.chunks {
            bytes.extend_from_slice(&self.chunk(&Key::blob(*chunk), *chunk).await?);
        }
        Ok(bytes)
    }

    /// Checks every stored chunk of a payload, and that the chunks are the ones that `address` stands for.
    async fn verify(
        &self,
        address: ContentAddress,
        record: &ArtefactRecord,
    ) -> Result<(), StoreError> {
        if self.join(&record.chunks).await? != address {
            return Err(StoreError::Corrupt(address.to_string()));
        }
        let mut size = 0;
        for chunk in &record.chunks {
            size += self.chunk(&Key::blob(*chunk), *chunk).await?.len() as u64;
        }
        if size != record.size {
            return Err(StoreError::Corrupt(address.to_string()));
        }
        Ok(())
    }

    /// Whether every chunk of a weight is stored. The chunks are not read.
    ///
    /// # Errors
    /// Returns the host's refusal.
    pub async fn has_weight(&self, anchor: &WeightAnchor) -> Result<bool, StoreError> {
        let stored = self.storage.list(crate::storage::WEIGHTS).await;
        let stored = stored.map_err(on(&anchor.identifier))?;
        Ok(anchor
            .chunks
            .iter()
            .all(|chunk| stored.contains(&Key::weight(*chunk))))
    }

    /// Stores a weight. `next` gives its chunks in order. Nothing is published before every chunk has matched the trust anchor.
    ///
    /// # Errors
    /// Returns [`StoreError::Corrupt`] with the weight's identifier for a wrong, missing, or extra chunk, or the host's refusal.
    pub async fn put_weight(
        &self,
        anchor: &WeightAnchor,
        mut next: impl AsyncFnMut() -> Option<Vec<u8>>,
    ) -> Result<(), StoreError> {
        let stored = self.put_weight_chunks(anchor, &mut next).await;
        // Whichever chunk the host refused, the item that the user knows is the weight.
        stored.map_err(|error| match error {
            StoreError::Storage { error, .. } => on(&anchor.identifier)(error),
            error => error,
        })
    }

    async fn put_weight_chunks(
        &self,
        anchor: &WeightAnchor,
        next: &mut impl AsyncFnMut() -> Option<Vec<u8>>,
    ) -> Result<(), StoreError> {
        let mut staged = Vec::new();
        let result = self.stage_weight(anchor, next, &mut staged).await;
        if let Err(error) = result {
            for item in staged {
                let discarded = self.storage.discard(item).await;
                discarded.map_err(on(&anchor.identifier))?;
            }
            return Err(error);
        }
        let published = self.storage.publish(&staged).await;
        published.map_err(on(&anchor.identifier))?;
        for chunk in &anchor.chunks {
            self.chunk(&Key::weight(*chunk), *chunk).await?;
        }
        Ok(())
    }

    async fn stage_weight(
        &self,
        anchor: &WeightAnchor,
        next: &mut impl AsyncFnMut() -> Option<Vec<u8>>,
        staged: &mut Vec<StagedId>,
    ) -> Result<(), StoreError> {
        let wrong = || StoreError::Corrupt(anchor.identifier.clone());
        let mut done = Vec::new();
        for expected in &anchor.chunks {
            let bytes = next().await.ok_or_else(wrong)?;
            if bytes.len() > self.chunk_max || self.hash(&bytes).await? != *expected {
                return Err(wrong());
            }
            let key = Key::weight(*expected);
            if done.contains(expected) || self.holds(&key, *expected).await? {
                continue;
            }
            done.push(*expected);
            staged.push(self.stage(&key, &bytes).await?);
        }
        if next().await.is_some() {
            return Err(wrong());
        }
        Ok(())
    }

    /// Reads one verified chunk of a cached weight, or `None` past its end.
    ///
    /// # Errors
    /// As for [`ArtefactStore::read_chunk`].
    pub async fn read_weight_chunk(
        &self,
        anchor: &WeightAnchor,
        index: usize,
    ) -> Result<Option<Chunk>, StoreError> {
        match anchor.chunks.get(index) {
            Some(chunk) => self.chunk(&Key::weight(*chunk), *chunk).await.map(Some),
            None => Ok(None),
        }
    }

    /// The generations of a job, newest first.
    pub(crate) async fn generations(
        &self,
        job: &JobId,
    ) -> Result<Vec<(Generation, Key)>, StoreError> {
        let keys = self.storage.list(&Key::manifests(job)).await;
        let mut generations: Vec<_> = keys
            .map_err(on(job))?
            .into_iter()
            .filter_map(|key| key.generation().map(|generation| (generation, key)))
            .collect();
        generations.sort_by(|left, right| right.cmp(left));
        Ok(generations)
    }

    /// Reads one generation, or `None` if its bytes fail the digest that they carry. The bytes stay where they are.
    pub(crate) async fn generation(&self, key: &Key) -> Result<Option<JobManifest>, StoreError> {
        let stored = match self.storage.read(key).await {
            // Bytes that cannot be read are as damaged as those that fail their digest.
            Err(StorageError::Unreadable(_)) => None,
            stored => stored.map_err(on(key))?,
        };
        let Some(bytes) = stored else {
            return Ok(None);
        };
        let Some((digest, body)) = bytes.split_at_checked(DIGEST_TEXT) else {
            return Ok(None);
        };
        if self.hash(body).await?.to_string().as_bytes() != digest {
            return Ok(None);
        }
        decode(body).map(Some).map_err(StoreError::from)
    }

    /// Reads the newest intact manifest of `job`, or `None` if the job has none at all.
    ///
    /// # Errors
    /// Returns [`StoreError::Unreadable`] if every generation is damaged.
    pub async fn load_manifest(&self, job: &JobId) -> Result<Option<LoadedManifest>, StoreError> {
        let generations = self.generations(job).await?;
        let Some((newest, _)) = generations.first() else {
            return Ok(None);
        };
        for (generation, key) in &generations {
            if let Some(manifest) = self.generation(key).await? {
                return Ok(Some(LoadedManifest {
                    generation: *generation,
                    newest: *newest,
                    manifest,
                }));
            }
        }
        Err(StoreError::Unreadable(job.clone()))
    }

    /// Commits `manifest` as the generation after `base`, or as the first one. Only the orchestrator calls this (`A-162`).
    ///
    /// Every payload that `base` did not name is checked in storage first. The generation that the commit replaces is kept, and so is every damaged one, so no generation number is ever used twice.
    ///
    /// # Errors
    /// Returns [`StoreError::Superseded`] if another commit came first, [`StoreError::Corrupt`] if a payload or the manifest itself is not stored right, or the host's refusal. The previous manifest then stays in force.
    pub async fn commit_manifest(
        &self,
        base: Option<&LoadedManifest>,
        manifest: &JobManifest,
    ) -> Result<LoadedManifest, StoreError> {
        for (address, record) in &manifest.artefacts {
            let known = base.is_some_and(|base| base.manifest.artefacts.contains_key(address));
            if !known {
                self.verify(*address, record).await?;
            }
        }
        let generation = base.map_or(Generation(1), LoadedManifest::next);
        let body = encode(manifest)?;
        let mut bytes = self.hash(&body).await?.to_string().into_bytes();
        bytes.extend(body);
        if bytes.len() > self.chunk_max {
            eprintln!(
                "DIAG manifest {} bytes, {} artefacts, {} chunk digests, {} references, {} outputs, sizes {:?}",
                bytes.len(),
                manifest.artefacts.len(),
                manifest
                    .artefacts
                    .values()
                    .map(|r| r.chunks.len())
                    .sum::<usize>(),
                manifest
                    .artefacts
                    .values()
                    .map(|r| r.references.len())
                    .sum::<usize>(),
                manifest.outputs.values().map(Vec::len).sum::<usize>(),
                manifest
                    .stages
                    .iter()
                    .map(|(k, v)| (*k, serde_json::to_vec(v).map_or(0, |b| b.len())))
                    .collect::<Vec<_>>()
            );
            let mut by = std::collections::BTreeMap::new();
            for record in manifest.artefacts.values() {
                let entry = by.entry((format!("{:?}", record.produced_by), record.size)).or_insert(0_u64);
                *entry += 1;
            }
            let mut common: Vec<_> = by.into_iter().collect();
            common.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            eprintln!("DIAG producers {:?}", &common[..common.len().min(15)]);
            return Err(StoreError::Manifest("larger than one chunk".to_owned()));
        }
        let existing = self.generations(&manifest.job).await?;
        if existing.first().map(|(newest, _)| *newest) != base.map(|base| base.newest) {
            return Err(StoreError::Superseded);
        }
        let key = Key::manifest(&manifest.job, generation);
        let staged = self.stage(&key, &bytes).await?;
        match self.storage.publish(&[staged]).await {
            Err(StorageError::Exists) => {
                self.storage.discard(staged).await.map_err(on(&key))?;
                return Err(StoreError::Superseded);
            }
            published => published.map_err(on(&key))?,
        }
        if self.generation(&key).await?.as_ref() != Some(manifest) {
            return Err(StoreError::Corrupt(key.to_string()));
        }
        for (older, key) in existing {
            let replaced = base.is_some_and(|base| base.generation == older);
            if !replaced && self.generation(&key).await?.is_some() {
                self.storage.remove(&key).await.map_err(on(&key))?;
            }
        }
        Ok(LoadedManifest {
            generation,
            newest: generation,
            manifest: manifest.clone(),
        })
    }
}

/// The addresses that an envelope names, in ascending order. Bytes that are no JSON name none.
fn references(bytes: &[u8]) -> Vec<ContentAddress> {
    fn visit(value: &serde_json::Value, found: &mut BTreeSet<ContentAddress>) {
        match value {
            serde_json::Value::String(text) => found.extend(text.parse::<ContentAddress>().ok()),
            serde_json::Value::Array(items) => items.iter().for_each(|item| visit(item, found)),
            serde_json::Value::Object(items) => items.values().for_each(|item| visit(item, found)),
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    if let Ok(value) = serde_json::from_slice(bytes) {
        visit(&value, &mut found);
    }
    found.into_iter().collect()
}

/// The length of a digest as hexadecimal text, which precedes the body of a stored manifest.
const DIGEST_TEXT: usize = 64;

/// A payload that is being written. Dropping it leaves only unreferenced chunks.
pub struct PayloadWriter<'a> {
    store: &'a ArtefactStore,
    pending: Vec<u8>,
    chunks: Vec<ContentAddress>,
    size: u64,
}

impl PayloadWriter<'_> {
    /// Appends `bytes` and stores each chunk that they fill.
    ///
    /// # Errors
    /// As for [`ArtefactStore::put`].
    pub async fn append(&mut self, mut bytes: &[u8]) -> Result<(), StoreError> {
        self.size += bytes.len() as u64;
        while !bytes.is_empty() {
            if self.pending.len() == self.store.chunk_max {
                self.store_pending().await?;
            }
            let room = self.store.chunk_max - self.pending.len();
            let (now, later) = bytes.split_at(room.min(bytes.len()));
            self.pending.extend_from_slice(now);
            bytes = later;
        }
        Ok(())
    }

    async fn store_pending(&mut self) -> Result<(), StoreError> {
        let chunk = self.store.put_chunk(&self.pending).await?;
        self.chunks.push(chunk);
        self.pending.clear();
        Ok(())
    }

    /// Stores the last chunk and returns the payload's address and record.
    ///
    /// # Errors
    /// As for [`ArtefactStore::put`].
    pub async fn finish(mut self) -> Result<StoredPayload, StoreError> {
        let whole = self.chunks.is_empty();
        let references = if whole {
            references(&self.pending)
        } else {
            Vec::new()
        };
        self.store_pending().await?;
        Ok(StoredPayload {
            address: self.store.join(&self.chunks).await?,
            record: ArtefactRecord {
                size: self.size,
                chunk_size: self.store.chunk_max as u64,
                chunks: self.chunks,
                produced_by: None,
                references,
            },
        })
    }
}
