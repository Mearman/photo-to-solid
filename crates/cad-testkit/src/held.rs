//! A stage context whose write of one step waits until the test lets it through, or that is cancelled when the test says so.

use std::cell::Cell;
use std::future::poll_fn;
use std::task::Poll;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::Configuration;
use core_contracts::model_slot::ModelLease;
use core_contracts::names::{MemoryKind, StepKind};
use core_contracts::stage::{Allocation, ArtefactWriter, Chunk, StageContext, StageError};

/// The context.
pub struct Held<'a> {
    inner: &'a dyn StageContext,
    step: &'a str,
    open: Cell<bool>,
    reached: Cell<bool>,
    cancelled: Box<dyn Fn() -> bool + 'a>,
}

impl<'a> Held<'a> {
    /// Holds back the write that names `step`.
    #[must_use]
    pub fn new(inner: &'a dyn StageContext, step: &'a str) -> Self {
        Self {
            inner,
            step,
            open: Cell::new(false),
            reached: Cell::new(false),
            cancelled: Box::new(|| false),
        }
    }

    /// Holds nothing back, and is cancelled from the moment at which `cancelled` holds.
    #[must_use]
    pub fn cancelled_once(
        inner: &'a dyn StageContext,
        cancelled: Box<dyn Fn() -> bool + 'a>,
    ) -> Self {
        Self {
            cancelled,
            ..Self::new(inner, "")
        }
    }

    /// Whether the write has been asked for.
    #[must_use]
    pub const fn reached(&self) -> bool {
        self.reached.get()
    }

    /// Lets the write through.
    pub fn release(&self) {
        self.open.set(true);
    }
}

impl StageContext for Held<'_> {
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
        Box::pin(async move {
            if name == Some(self.step) {
                self.reached.set(true);
                poll_fn(|_| match self.open.get() {
                    true => Poll::Ready(()),
                    false => Poll::Pending,
                })
                .await;
            }
            self.inner.step(kind, name).await
        })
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
        self.inner.work_unit_done();
    }

    fn is_cancelled(&self) -> bool {
        (self.cancelled)() || self.inner.is_cancelled()
    }

    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError> {
        self.inner.model_slot(model)
    }
}
