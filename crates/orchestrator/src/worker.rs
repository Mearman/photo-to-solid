//! The part that runs inside a boundary: it carries out one [`Assignment`] and reports to the orchestrator.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use artefact_store::manifest::{ArtefactRecord, Item, JobId};
use artefact_store::store::{ArtefactStore, PayloadWriter, StoreError, StoredPayload};
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::Configuration;
use core_contracts::model_slot::{ModelLease, ModelSlot};
use core_contracts::names::{MemoryKind, StageKind, StepKind};
use core_contracts::stage::{
    Allocation, ArtefactWriter, Chunk, StageContext, StageDeclaration, StageError, StageInput,
    StageOutput,
};
use core_contracts::version::ContractVersion;
use serde::{Deserialize, Serialize};

use crate::host::{Answer, Assignment, Message, Work};
use crate::pipeline::Stages;

/// One refusal of the store, with the item as the user knows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// The item.
    pub item: Item,
    /// The store's refusal.
    pub error: StoreError,
}

/// The boundary's line to the orchestrator.
pub trait Link {
    /// Sends a message.
    fn send(&self, message: Message);

    /// Sends a message and waits for its answer. A line that is closed answers [`Answer::Stop`].
    fn ask(&self, message: Message) -> LocalFuture<'_, Answer>;

    /// Whether the orchestrator has asked the attempt to stop.
    fn is_cancelled(&self) -> bool;
}

/// Where a boundary's working memory comes from.
pub trait Memory {
    /// Allocates `bytes`, or returns `None` if the host refuses them.
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>>;
}

/// Decodes one image. Each call runs in a boundary of its own.
pub trait ImageDecoder {
    /// Decodes the stored image and publishes its pixels.
    fn decode<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<ContentAddress, StageError>>;
}

/// Everything that a boundary can be asked to run.
#[derive(Clone)]
pub struct Workshop {
    /// The stages.
    pub stages: Stages,
    /// The image decoder.
    pub decoder: Rc<dyn ImageDecoder>,
}

/// Carries out `assignment` and reports its end. Every payload is published before the message that names it.
pub async fn serve(
    workshop: &Workshop,
    assignment: &Assignment,
    store: &ArtefactStore,
    link: &dyn Link,
    memory: &dyn Memory,
) {
    let models = ModelSlot::new();
    let context = AttemptContext::new(assignment, store, link, memory, &models);
    let ended = match &assignment.work {
        Work::Stage(input) => {
            let output = workshop.stages.run(&context, input).await;
            output.map(|output| Message::Finished {
                payloads: context.published(),
                output: Box::new(output),
            })
        }
        Work::Decode(image) => {
            let decoded = workshop.decoder.decode(&context, *image).await;
            decoded.map(|image| Message::Decoded {
                payloads: context.published(),
                image,
            })
        }
    };
    link.send(ended.unwrap_or_else(|error| Message::Failed {
        error,
        faults: context.faults.take(),
    }));
}

/// The context of one attempt. It resolves only what the job's manifest or the attempt itself has stored.
pub(crate) struct AttemptContext<'a> {
    assignment: &'a Assignment,
    store: &'a ArtefactStore,
    link: &'a dyn Link,
    memory: &'a dyn Memory,
    models: &'a ModelSlot,
    known: RefCell<BTreeMap<ContentAddress, ArtefactRecord>>,
    published: RefCell<Vec<StoredPayload>>,
    faults: RefCell<Vec<Fault>>,
    units: Cell<u64>,
    allocated: Rc<Cell<u64>>,
}

/// An allocation that gives its bytes back to the attempt's budget.
struct Budgeted {
    inner: Box<dyn Allocation>,
    bytes: u64,
    allocated: Rc<Cell<u64>>,
}

impl Allocation for Budgeted {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        self.inner.bytes()
    }
}

impl Drop for Budgeted {
    fn drop(&mut self) {
        self.allocated.set(self.allocated.get() - self.bytes);
    }
}

impl<'a> AttemptContext<'a> {
    pub(crate) fn new(
        assignment: &'a Assignment,
        store: &'a ArtefactStore,
        link: &'a dyn Link,
        memory: &'a dyn Memory,
        models: &'a ModelSlot,
    ) -> Self {
        Self {
            assignment,
            store,
            link,
            memory,
            models,
            known: RefCell::new(assignment.artefacts.clone()),
            published: RefCell::default(),
            faults: RefCell::default(),
            units: Cell::new(0),
            allocated: Rc::default(),
        }
    }

    /// Everything that the attempt has published.
    pub(crate) fn published(&self) -> Vec<StoredPayload> {
        self.published.borrow().clone()
    }

    /// Everything that the attempt could resolve.
    pub(crate) fn known(&self) -> BTreeMap<ContentAddress, ArtefactRecord> {
        self.known.borrow().clone()
    }

    fn record(&self, address: ContentAddress) -> Result<ArtefactRecord, StageError> {
        let known = self.known.borrow().get(&address).cloned();
        known
            .ok_or_else(|| StageError::Artefact(format!("{address} is not an artefact of the job")))
    }

    /// Notes a refusal for the orchestrator, which names it to the user, and gives the stage its text.
    fn refused(&self, item: Item, error: StoreError) -> StageError {
        let reason = error.to_string();
        self.faults.borrow_mut().push(Fault { item, error });
        StageError::Store(reason)
    }

    fn refused_write(&self, error: StoreError) -> StageError {
        self.refused(rejected_item(&error, Item::Artefact), error)
    }

    fn adopt(&self, stored: StoredPayload) {
        let mut known = self.known.borrow_mut();
        known.insert(stored.address, stored.record.clone());
        self.published.borrow_mut().push(stored);
    }

    #[allow(clippy::type_complexity)]
    fn writer<'b>(
        &'b self,
        transient: bool,
    ) -> LocalFuture<'b, Result<Box<dyn ArtefactWriter + 'b>, StageError>> {
        let writer: Box<dyn ArtefactWriter + 'b> = Box::new(AttemptWriter {
            context: self,
            payload: self.store.writer(),
            transient,
        });
        Box::pin(std::future::ready(Ok(writer)))
    }

    async fn ask(&self, message: Message) -> Result<Answer, StageError> {
        match self.link.ask(message).await {
            Answer::Stop => Err(StageError::Cancelled),
            answer => Ok(answer),
        }
    }
}

/// The item that a refused write concerns: the chunk that the store names, or the job's record.
pub(crate) fn rejected_item(error: &StoreError, item: impl FnOnce(ContentAddress) -> Item) -> Item {
    let (StoreError::Storage { item: name, .. }
    | StoreError::Missing(name)
    | StoreError::Corrupt(name)) = error
    else {
        return Item::Record;
    };
    let chunk = name
        .rsplit('/')
        .next()
        .and_then(|digest| digest.parse().ok());
    match chunk {
        Some(chunk) if !name.starts_with(artefact_store::storage::JOBS) => item(chunk),
        _ => Item::Record,
    }
}

fn scratch_name(name: &str) -> Result<JobId, StageError> {
    name.parse()
        .map_err(|_| StageError::Artefact(format!("{name:?} is no scratch file name")))
}

impl StageContext for AttemptContext<'_> {
    fn configuration(&self) -> &Configuration {
        &self.assignment.configuration
    }

    fn size<'a>(&'a self, address: ContentAddress) -> LocalFuture<'a, Result<u64, StageError>> {
        let size = self.record(address).map(|record| record.size);
        Box::pin(std::future::ready(size))
    }

    fn chunk_size(&self) -> u64 {
        self.store.chunk_max() as u64
    }

    fn read_chunk<'a>(
        &'a self,
        address: ContentAddress,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>> {
        Box::pin(async move {
            let record = self.record(address)?;
            let Ok(index) = usize::try_from(index) else {
                return Ok(None);
            };
            let chunk = self.store.read_chunk(&record, index).await;
            let item = match record.produced_by {
                None => Item::Input(address),
                Some(_) => Item::Artefact(address),
            };
            chunk.map_err(|error| self.refused(item, error))
        })
    }

    fn read_weight<'a>(
        &'a self,
        weight: &'a str,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Chunk>, StageError>> {
        Box::pin(async move {
            let mut anchors = self.assignment.weights.iter();
            let anchor = anchors.find(|anchor| anchor.identifier == weight);
            let anchor = anchor.ok_or_else(|| {
                StageError::Artefact(format!("{weight} is not a weight of the component"))
            })?;
            let Ok(index) = usize::try_from(index) else {
                return Ok(None);
            };
            let chunk = self.store.read_weight_chunk(anchor, index).await;
            chunk.map_err(|error| self.refused(Item::Weight(weight.to_owned()), error))
        })
    }

    fn weights(&self) -> Vec<String> {
        let weights = self.assignment.weights.iter();
        weights.map(|weight| weight.identifier.clone()).collect()
    }

    fn component(&self) -> Option<&str> {
        self.assignment.component.as_deref()
    }

    fn step<'a>(
        &'a self,
        kind: StepKind,
        name: Option<&'a str>,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let name = name.map(ToOwned::to_owned);
        Box::pin(async move { self.ask(Message::Step { kind, name }).await.map(|_| ()) })
    }

    fn continue_with<'a>(
        &'a self,
        configuration: &'a Configuration,
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let message = Message::Continue(configuration.clone());
        Box::pin(async move { self.ask(message).await.map(|_| ()) })
    }

    fn may_reacquire(&self) -> LocalFuture<'_, Result<bool, StageError>> {
        Box::pin(async move {
            let answer = self.ask(Message::Reacquire).await?;
            Ok(answer == Answer::Proceed)
        })
    }

    fn submitting(&self, active: bool) {
        self.link.send(Message::Submission(active));
    }

    fn decode<'a>(
        &'a self,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<Result<ContentAddress, String>, StageError>> {
        Box::pin(async move {
            match self.ask(Message::Decode(image)).await? {
                Answer::Decoded(Ok((address, payloads))) => {
                    payloads.into_iter().for_each(|payload| self.adopt(payload));
                    Ok(Ok(address))
                }
                Answer::Decoded(Err(reason)) => Ok(Err(reason)),
                Answer::Proceed | Answer::Spent | Answer::Stop => Err(StageError::Cancelled),
            }
        })
    }

    fn write_scratch<'a>(
        &'a self,
        name: &'a str,
        bytes: &'a [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            let name = scratch_name(name)?;
            let written = self.store.storage().write_scratch(&name, bytes).await;
            written.map_err(|error| {
                let item = format!("scratch file {name}");
                self.refused(Item::Record, StoreError::Storage { item, error })
            })
        })
    }

    fn read_scratch<'a>(&'a self, name: &'a str) -> LocalFuture<'a, Result<Vec<u8>, StageError>> {
        Box::pin(async move {
            let name = scratch_name(name)?;
            let read = self.store.storage().read_scratch(&name).await;
            read.map_err(|error| {
                let item = format!("scratch file {name}");
                self.refused(Item::Record, StoreError::Storage { item, error })
            })
        })
    }

    fn admit(&self, bytes: u64) -> Result<(), StageError> {
        let total = self.allocated.get().checked_add(bytes);
        match total.filter(|total| *total <= self.assignment.budget) {
            Some(_) => Ok(()),
            None => Err(StageError::AllocationFailed { requested: bytes }),
        }
    }

    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Result<Box<dyn Allocation>, StageError> {
        self.admit(bytes)?;
        let refused = StageError::AllocationFailed { requested: bytes };
        let inner = self.memory.allocate(kind, bytes).ok_or(refused)?;
        self.allocated.set(self.allocated.get() + bytes);
        Ok(Box::new(Budgeted {
            inner,
            bytes,
            allocated: Rc::clone(&self.allocated),
        }))
    }

    fn create<'a>(&'a self) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>> {
        self.writer(false)
    }

    fn create_transient<'a>(
        &'a self,
    ) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>> {
        self.writer(true)
    }

    fn work_unit_done(&self) {
        self.units.set(self.units.get() + 1);
        self.link.send(Message::Progress(self.units.get()));
    }

    fn is_cancelled(&self) -> bool {
        self.link.is_cancelled()
    }

    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError> {
        self.models.acquire(model).map_err(StageError::from)
    }
}

struct AttemptWriter<'a> {
    context: &'a AttemptContext<'a>,
    payload: PayloadWriter<'a>,
    /// Whether only the attempt itself learns of the payload.
    transient: bool,
}

impl ArtefactWriter for AttemptWriter<'_> {
    fn append<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            let appended = self.payload.append(bytes).await;
            appended.map_err(|error| self.context.refused_write(error))
        })
    }

    fn finish<'a>(self: Box<Self>) -> LocalFuture<'a, Result<ContentAddress, StageError>>
    where
        Self: 'a,
    {
        Box::pin(async move {
            let stored = self.payload.finish().await;
            let stored = stored.map_err(|error| self.context.refused_write(error))?;
            let address = stored.address;
            if self.transient {
                let mut known = self.context.known.borrow_mut();
                known.insert(address, stored.record);
            } else {
                self.context.adopt(stored);
            }
            Ok(address)
        })
    }
}

impl Stages {
    /// The contract version of the implementation of `stage`.
    #[must_use]
    pub fn contract(&self, stage: StageKind) -> ContractVersion {
        match stage {
            StageKind::Ingestion => self.ingestion.contract(),
            StageKind::Calibration => self.calibration.contract(),
            StageKind::Reconstruction => self.reconstruction.contract(),
            StageKind::Solidification => self.solidification.contract(),
            StageKind::Export => self.export.contract(),
        }
    }

    /// What the stage that takes `input` declares about a run with `configuration`.
    #[must_use]
    pub fn declare(&self, input: &StageInput, configuration: &Configuration) -> StageDeclaration {
        match input {
            StageInput::Ingestion(input) => self.ingestion.declare(input, configuration),
            StageInput::Calibration(input) => self.calibration.declare(input, configuration),
            StageInput::Reconstruction(input) => self.reconstruction.declare(input, configuration),
            StageInput::Solidification(input) => self.solidification.declare(input, configuration),
            StageInput::Export(input) => self.export.declare(input, configuration),
        }
    }

    /// Runs the stage that takes `input`.
    ///
    /// # Errors
    /// Returns the stage's own error.
    pub async fn run(
        &self,
        context: &dyn StageContext,
        input: &StageInput,
    ) -> Result<StageOutput, StageError> {
        Ok(match input {
            StageInput::Ingestion(input) => {
                StageOutput::Ingestion(self.ingestion.run(context, input).await?)
            }
            StageInput::Calibration(input) => {
                StageOutput::Calibration(self.calibration.run(context, input).await?)
            }
            StageInput::Reconstruction(input) => {
                StageOutput::Reconstruction(self.reconstruction.run(context, input).await?)
            }
            StageInput::Solidification(input) => {
                StageOutput::Solidification(self.solidification.run(context, input).await?)
            }
            StageInput::Export(input) => {
                StageOutput::Export(self.export.run(context, input).await?)
            }
        })
    }
}
