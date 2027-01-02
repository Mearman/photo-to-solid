//! A stage context in memory, for running the engine's stages and components without an orchestrator.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use artefact_store::digest::{Digest, Sha256};
use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, decode, encode};
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::model_slot::{ModelLease, ModelSlot, SlotEvent};
use core_contracts::names::{MemoryKind, StepKind};
use core_contracts::stage::{Allocation, ArtefactWriter, Chunk, StageContext, StageError};

use crate::Checked;

/// Runs a future that never has to wait, as everything on a [`Memory`] does.
///
/// # Errors
/// Fails if it waits all the same.
pub fn finish<T>(work: impl Future<Output = T>) -> Checked<T> {
    let mut work = pin!(work);
    match work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Ok(value),
        Poll::Pending => Err("the work waits for something".to_owned()),
    }
}

/// Bytes that count as held for as long as they live.
struct Held {
    bytes: Rc<[u8]>,
    gauge: Rc<Gauge>,
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.gauge.give_back(self.bytes.len());
    }
}

/// How many bytes the host holds for the stage, now and at most.
#[derive(Default)]
struct Gauge {
    now: Cell<usize>,
    most: Cell<usize>,
}

impl Gauge {
    fn take(&self, bytes: usize) {
        self.now.set(self.now.get() + bytes);
        self.most.set(self.most.get().max(self.now.get()));
    }

    fn give_back(&self, bytes: usize) {
        self.now.set(self.now.get() - bytes);
    }
}

/// Where the payloads go that a stage writes in more than one chunk. Smaller ones are always stored.
pub enum Sink {
    /// Into the store.
    Store,
    /// Nowhere: each chunk is gone once it is taken, as on a destination that cannot seek.
    Gone,
    /// Into room that the test holds ready, at the position given, as on a destination that can seek.
    Room(Vec<u8>, usize),
}

/// A weight by its name, with its chunks.
type Weight = (String, Vec<Rc<[u8]>>);

/// A store and a stage's surroundings in memory.
pub struct Memory {
    configuration: Configuration,
    chunk_size: usize,
    digest: Rc<dyn Digest>,
    payloads: RefCell<BTreeMap<ContentAddress, Vec<Rc<[u8]>>>>,
    gauge: Rc<Gauge>,
    models: ModelSlot,
    /// The work units so far.
    pub units: Cell<u64>,
    /// The number of units after which the stage is told to stop.
    pub stop_after: Cell<u64>,
    /// The steps that the stage has named.
    pub steps: RefCell<Vec<String>>,
    /// The pixels of each image that the host can decode.
    pub pixels: RefCell<BTreeMap<ContentAddress, ContentAddress>>,
    /// Where large payloads go.
    pub sink: RefCell<Sink>,
    /// The weights that the component may read, each with its chunks.
    weights: RefCell<Vec<Weight>>,
    /// The working memory in bytes that the stage may allocate, or `None` for any.
    pub budget: Cell<Option<u64>>,
    /// The working memory that it has allocated.
    taken: Rc<Cell<u64>>,
}

impl Memory {
    /// Surroundings with these tiers and this chunk size.
    #[must_use]
    pub fn new(memory_tier: MemoryTier, quality_tier: QualityTier, chunk_size: usize) -> Self {
        Self::with_digest(memory_tier, quality_tier, chunk_size, Rc::new(Sha256))
    }

    /// Surroundings that address payloads by the given digest.
    #[must_use]
    pub fn with_digest(
        memory_tier: MemoryTier,
        quality_tier: QualityTier,
        chunk_size: usize,
        digest: Rc<dyn Digest>,
    ) -> Self {
        Self {
            configuration: Configuration {
                memory_tier,
                quality_tier,
                backend: "cpu".to_owned(),
            },
            chunk_size,
            digest,
            payloads: RefCell::default(),
            gauge: Rc::default(),
            models: ModelSlot::new(),
            units: Cell::new(0),
            stop_after: Cell::new(u64::MAX),
            steps: RefCell::default(),
            pixels: RefCell::default(),
            sink: RefCell::new(Sink::Store),
            weights: RefCell::default(),
            budget: Cell::new(None),
            taken: Rc::default(),
        }
    }

    /// Lets the component read a weight.
    pub fn give_weight(&self, name: &str, bytes: &[u8]) {
        let chunks = bytes.chunks(self.chunk_size).map(Rc::from).collect();
        self.weights.borrow_mut().push((name.to_owned(), chunks));
    }

    /// Every load and release of a model so far.
    #[must_use]
    pub fn loads(&self) -> Vec<SlotEvent> {
        self.models.log()
    }

    /// The same surroundings with another backend in their configuration.
    #[must_use]
    pub fn on(mut self, backend: &str) -> Self {
        backend.clone_into(&mut self.configuration.backend);
        self
    }

    /// The same surroundings at another quality tier.
    #[must_use]
    pub const fn at(mut self, quality: QualityTier) -> Self {
        self.configuration.quality_tier = quality;
        self
    }

    /// The most bytes that the host has held for the stage at once since the last call: chunks that were read, and those on their way to the store with what their digests need.
    pub fn most_held(&self) -> usize {
        self.gauge.most.replace(self.gauge.now.get())
    }

    /// Stores bytes.
    ///
    /// # Errors
    /// Returns the digest's refusal.
    pub fn put(&self, bytes: &[u8]) -> Checked<ContentAddress> {
        let chunks: Vec<Rc<[u8]>> = bytes.chunks(self.chunk_size).map(Rc::from).collect();
        self.adopt(chunks)
    }

    fn adopt(&self, chunks: Vec<Rc<[u8]>>) -> Checked<ContentAddress> {
        let mut digests = Vec::new();
        for chunk in &chunks {
            digests.push(finish(self.digest.digest(chunk))??);
        }
        // The address of a payload of several chunks is the digest of their digests (`A-059`).
        let whole = match digests.as_slice() {
            [] => finish(self.digest.digest(&[]))??,
            [only] => *only,
            several => finish(self.digest.digest(several.as_flattened()))??,
        };
        let address = ContentAddress::from_digest(whole);
        self.payloads.borrow_mut().insert(address, chunks);
        Ok(address)
    }

    /// Stores a structured artefact.
    ///
    /// # Errors
    /// Returns the reason why it cannot be encoded.
    pub fn store<T: Schema>(&self, value: &T) -> Checked<ArtefactRef<T>> {
        let bytes = encode(value).map_err(|error| error.to_string())?;
        self.put(&bytes).map(ArtefactRef::new)
    }

    /// Reads a structured artefact.
    ///
    /// # Errors
    /// Fails if there is none.
    pub fn load<T: Schema>(&self, reference: ArtefactRef<T>) -> Checked<T> {
        decode(&self.bytes(reference.address())?).map_err(|error| error.to_string())
    }

    /// Reads a whole payload.
    ///
    /// # Errors
    /// Fails if there is none.
    pub fn bytes(&self, address: ContentAddress) -> Checked<Vec<u8>> {
        let payloads = self.payloads.borrow();
        let chunks = payloads.get(&address).ok_or("nothing is stored there")?;
        Ok(chunks
            .iter()
            .flat_map(|chunk| chunk.iter().copied())
            .collect())
    }

    /// Whether a payload is stored.
    #[must_use]
    pub fn holds(&self, address: ContentAddress) -> bool {
        self.payloads.borrow().contains_key(&address)
    }

    /// The number of stored payloads.
    #[must_use]
    pub fn count(&self) -> usize {
        self.payloads.borrow().len()
    }

    fn size_of(&self, address: ContentAddress) -> Result<u64, StageError> {
        let payloads = self.payloads.borrow();
        let chunks = payloads.get(&address);
        let chunks =
            chunks.ok_or_else(|| StageError::Artefact("nothing is stored there".to_owned()))?;
        Ok(chunks.iter().map(|chunk| chunk.len() as u64).sum())
    }
}

struct Bytes {
    bytes: Vec<u8>,
    taken: Rc<Cell<u64>>,
}

impl Allocation for Bytes {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        Some(&mut self.bytes)
    }
}

impl Drop for Bytes {
    fn drop(&mut self) {
        self.taken.set(self.taken.get() - self.bytes.len() as u64);
    }
}

impl StageContext for Memory {
    fn configuration(&self) -> &Configuration {
        &self.configuration
    }

    fn size<'a>(&'a self, address: ContentAddress) -> LocalFuture<'a, Result<u64, StageError>> {
        Box::pin(std::future::ready(self.size_of(address)))
    }

    fn chunk_size(&self) -> u64 {
        self.chunk_size as u64
    }

    fn read_chunk<'a>(
        &'a self,
        address: ContentAddress,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>> {
        let payloads = self.payloads.borrow();
        let chunk = match payloads.get(&address) {
            None => Err(StageError::Artefact("nothing is stored there".to_owned())),
            Some(chunks) => Ok(chunks.get(index as usize).map(|bytes| {
                self.gauge.take(bytes.len());
                // A browser host needs the bytes a second time for their digest, before it hands them on.
                self.gauge.take(bytes.len());
                self.gauge.give_back(bytes.len());
                Chunk::new(Held {
                    bytes: Rc::clone(bytes),
                    gauge: Rc::clone(&self.gauge),
                })
            })),
        };
        Box::pin(std::future::ready(chunk))
    }

    fn read_weight<'a>(
        &'a self,
        weight: &'a str,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>> {
        let weights = self.weights.borrow();
        let own = weights.iter().find(|(name, _)| name == weight);
        let chunk = own.and_then(|(_, chunks)| chunks.get(index as usize).cloned());
        Box::pin(std::future::ready(Ok(chunk.map(Chunk::new))))
    }

    fn weights(&self) -> Vec<String> {
        self.weights
            .borrow()
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn component(&self) -> Option<&str> {
        None
    }

    fn step<'a>(
        &'a self,
        _: StepKind,
        name: Option<&'a str>,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        self.steps.borrow_mut().extend(name.map(ToOwned::to_owned));
        Box::pin(std::future::ready(Ok(())))
    }

    fn continue_with<'a>(
        &'a self,
        _: &'a Configuration,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn may_reacquire(&self) -> LocalFuture<'_, Result<bool, StageError>> {
        Box::pin(std::future::ready(Ok(false)))
    }

    fn submitting(&self, _: bool) {}

    fn decode<'a>(
        &'a self,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<Result<ContentAddress, String>, StageError>> {
        let pixels = self.pixels.borrow().get(&image).copied();
        let pixels = pixels.ok_or_else(|| "there is no decoder".to_owned());
        Box::pin(std::future::ready(Ok(pixels)))
    }

    fn write_scratch<'a>(
        &'a self,
        _: &'a str,
        _: &'a [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(std::future::ready(Err(StageError::Store(
            "there is no scratch space".to_owned(),
        ))))
    }

    fn read_scratch<'a>(&'a self, _: &'a str) -> LocalFuture<'a, Result<Vec<u8>, StageError>> {
        Box::pin(std::future::ready(Err(StageError::Store(
            "there is no scratch space".to_owned(),
        ))))
    }

    fn admit(&self, bytes: u64) -> Result<(), StageError> {
        let total = self.taken.get() + bytes;
        if self.budget.get().is_some_and(|budget| total > budget) {
            return Err(StageError::AllocationFailed { requested: bytes });
        }
        Ok(())
    }

    fn allocate(&self, _: MemoryKind, bytes: u64) -> Result<Box<dyn Allocation>, StageError> {
        self.admit(bytes)?;
        self.taken.set(self.taken.get() + bytes);
        Ok(Box::new(Bytes {
            bytes: vec![0; bytes as usize],
            taken: Rc::clone(&self.taken),
        }))
    }

    fn create<'a>(&'a self) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>> {
        let writer: Box<dyn ArtefactWriter + 'a> = Box::new(Writer {
            memory: self,
            chunks: Vec::new(),
            digests: Vec::new(),
            pending: Vec::new(),
        });
        Box::pin(std::future::ready(Ok(writer)))
    }

    fn create_transient<'a>(
        &'a self,
    ) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>> {
        self.create()
    }

    fn work_unit_done(&self) {
        self.units.set(self.units.get() + 1);
    }

    fn is_cancelled(&self) -> bool {
        self.units.get() >= self.stop_after.get()
    }

    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError> {
        self.models.acquire(model).map_err(StageError::from)
    }
}

struct Writer<'a> {
    memory: &'a Memory,
    chunks: Vec<Rc<[u8]>>,
    digests: Vec<[u8; 32]>,
    pending: Vec<u8>,
}

impl Writer<'_> {
    /// Takes the pending bytes as a chunk.
    fn take(&mut self) -> Checked {
        let size = self.pending.len();
        // The host holds a chunk again while it writes it, and once more for its digest.
        self.memory.gauge.take(2 * size);
        self.digests
            .push(finish(self.memory.digest.digest(&self.pending))??);
        match &mut *self.memory.sink.borrow_mut() {
            Sink::Store => self.chunks.push(Rc::from(self.pending.as_slice())),
            Sink::Gone => {}
            Sink::Room(room, at) => {
                let place = room
                    .get_mut(*at..*at + size)
                    .ok_or("the room is too small")?;
                place.copy_from_slice(&self.pending);
                *at += size;
            }
        }
        self.memory.gauge.give_back(2 * size);
        self.pending.clear();
        Ok(())
    }
}

impl ArtefactWriter for Writer<'_> {
    fn append<'a>(&'a mut self, mut bytes: &'a [u8]) -> LocalFuture<'a, Result<(), StageError>> {
        let mut taken = Ok(());
        while !bytes.is_empty() && taken.is_ok() {
            if self.pending.len() == self.memory.chunk_size {
                taken = self.take();
            }
            let left = self.memory.chunk_size - self.pending.len();
            let (now, later) = bytes.split_at(left.min(bytes.len()));
            self.pending.extend_from_slice(now);
            bytes = later;
        }
        Box::pin(std::future::ready(taken.map_err(StageError::Store)))
    }

    fn finish<'a>(mut self: Box<Self>) -> LocalFuture<'a, Result<ContentAddress, StageError>>
    where
        Self: 'a,
    {
        let address = if self.digests.is_empty() {
            self.memory.put(&self.pending)
        } else {
            self.take()
                .and_then(|()| match &*self.memory.sink.borrow() {
                    Sink::Store => self.memory.adopt(std::mem::take(&mut self.chunks)),
                    _ => {
                        let joined = finish(self.memory.digest.digest(self.digests.as_flattened()));
                        joined?.map(ContentAddress::from_digest)
                    }
                })
        };
        Box::pin(std::future::ready(address.map_err(StageError::Store)))
    }
}
