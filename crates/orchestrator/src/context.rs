//! What the runner offers a stage while it runs.

use std::cell::RefCell;
use std::collections::BTreeMap;

use artefact_store::manifest::ArtefactRecord;
use artefact_store::store::{PayloadWriter, StoreError, StoredPayload};
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::Configuration;
use core_contracts::model_slot::ModelLease;
use core_contracts::stage::{ArtefactWriter, StageContext, StageError};

use crate::job::Job;

/// The context of one attempt. It resolves only what the job's manifest or the attempt itself has stored.
pub(crate) struct AttemptContext<'a> {
    job: &'a Job,
    configuration: &'a Configuration,
    known: RefCell<BTreeMap<ContentAddress, ArtefactRecord>>,
    published: RefCell<Vec<StoredPayload>>,
}

fn refused(error: &StoreError) -> StageError {
    StageError::Store(error.to_string())
}

impl<'a> AttemptContext<'a> {
    pub(crate) fn new(job: &'a Job, configuration: &'a Configuration) -> Self {
        Self {
            job,
            configuration,
            known: RefCell::new(job.manifest().artefacts),
            published: RefCell::new(Vec::new()),
        }
    }

    /// Everything that the attempt has published, and all that it could resolve.
    pub(crate) fn finish(self) -> (Vec<StoredPayload>, BTreeMap<ContentAddress, ArtefactRecord>) {
        (self.published.into_inner(), self.known.into_inner())
    }

    fn record(&self, address: ContentAddress) -> Result<ArtefactRecord, StageError> {
        let known = self.known.borrow().get(&address).cloned();
        known
            .ok_or_else(|| StageError::Artefact(format!("{address} is not an artefact of the job")))
    }
}

impl StageContext for AttemptContext<'_> {
    fn configuration(&self) -> &Configuration {
        self.configuration
    }

    fn size<'a>(&'a self, address: ContentAddress) -> LocalFuture<'a, Result<u64, StageError>> {
        let size = self.record(address).map(|record| record.size);
        Box::pin(std::future::ready(size))
    }

    fn read_chunk<'a>(
        &'a self,
        address: ContentAddress,
        index: u64,
    ) -> LocalFuture<'a, Result<Option<Vec<u8>>, StageError>> {
        Box::pin(async move {
            let record = self.record(address)?;
            let Ok(index) = usize::try_from(index) else {
                return Ok(None);
            };
            let chunk = self.job.store().read_chunk(&record, index).await;
            chunk.map_err(|error| refused(&error))
        })
    }

    fn create<'a>(&'a self) -> LocalFuture<'a, Result<Box<dyn ArtefactWriter + 'a>, StageError>> {
        let writer: Box<dyn ArtefactWriter + 'a> = Box::new(AttemptWriter {
            context: self,
            payload: self.job.store().writer(),
        });
        Box::pin(std::future::ready(Ok(writer)))
    }

    fn work_unit_done(&self) {
        self.job.work_units.set(self.job.work_units.get() + 1);
    }

    fn is_cancelled(&self) -> bool {
        self.job.cancelled.get()
    }

    fn model_slot(&self, model: &str) -> Result<ModelLease, StageError> {
        self.job
            .model_slot()
            .acquire(model)
            .map_err(StageError::from)
    }
}

struct AttemptWriter<'a> {
    context: &'a AttemptContext<'a>,
    payload: PayloadWriter<'a>,
}

impl ArtefactWriter for AttemptWriter<'_> {
    fn append<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), StageError>> {
        Box::pin(async move {
            let appended = self.payload.append(bytes).await;
            appended.map_err(|error| refused(&error))
        })
    }

    fn finish<'a>(self: Box<Self>) -> LocalFuture<'a, Result<ContentAddress, StageError>>
    where
        Self: 'a,
    {
        Box::pin(async move {
            let stored = self.payload.finish().await;
            let stored = stored.map_err(|error| refused(&error))?;
            let address = stored.address;
            let mut known = self.context.known.borrow_mut();
            known.insert(address, stored.record.clone());
            self.context.published.borrow_mut().push(stored);
            Ok(address)
        })
    }
}
