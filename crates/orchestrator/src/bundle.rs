//! The two exports of a halted job: its geometry as diagnostic data, and the bundle that another host can go on with (`A-108`, `A-168`).
//!
//! Both are streams that name nothing: a header, then chunks, each after its length. A reader therefore never meets a name that could become a path.

use std::collections::{BTreeMap, BTreeSet};

use artefact_store::manifest::{ArtefactRecord, Item, JobId, JobManifest};
use artefact_store::store::{ArtefactStore, StoreError};
use core_contracts::LocalFuture;
use core_contracts::artefact::{ContentAddress, Schema, decode, encode};
use core_contracts::names::StageKind;
use core_contracts::stage::{Exchange, StageOutput};
use core_contracts::version::ContractVersion;
use serde::{Deserialize, Serialize};

use crate::job::JobError;
use crate::supervisor::{Orchestrator, OwnedJob};

const BUNDLE: &[u8; 8] = b"P2SBNDL1";
const DIAGNOSTIC: &[u8; 8] = b"P2SDIAG1";

/// Takes a stream.
pub trait Sink {
    /// Takes the next bytes.
    fn write<'a>(&'a mut self, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), String>>;
}

/// Gives a stream.
pub trait Source {
    /// Gives exactly `length` bytes, or an error if the stream ends before.
    fn read(&mut self, length: usize) -> LocalFuture<'_, Result<Vec<u8>, String>>;

    /// Whether the stream has no byte left.
    fn at_end(&mut self) -> LocalFuture<'_, Result<bool, String>>;
}

/// Why a bundle or a diagnostic export failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleError {
    /// The stream refused a call.
    Stream(String),
    /// The bundle is refused for this reason, and nothing of it is kept.
    Refused(String),
    /// A weight that the bundle names is not in the application's trust anchor.
    UnknownWeight(String),
    /// The job or the store refused.
    Job(JobError),
}

impl From<JobError> for BundleError {
    fn from(error: JobError) -> Self {
        Self::Job(error)
    }
}

impl From<StoreError> for BundleError {
    fn from(error: StoreError) -> Self {
        Self::Job(JobError::Store(error))
    }
}

/// The header of a diagnostic export. It says what the data is, wherever it is opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticGeometry {
    /// Always [`DiagnosticGeometry::LABEL`].
    pub label: String,
    /// `millimetre` with a scale, or `unitless` without one.
    pub units: String,
    /// The stage that gave the geometry.
    pub stage: StageKind,
    /// What it gave.
    pub output: StageOutput,
    /// The files that follow, in this order.
    pub files: Vec<(ContentAddress, ArtefactRecord)>,
}

impl DiagnosticGeometry {
    /// The text that marks the data.
    pub const LABEL: &str = "diagnostic data, not printable";
}

impl Schema for DiagnosticGeometry {
    const NAME: &'static str = "diagnostic-geometry";
    const VERSION: ContractVersion = ContractVersion::new(1, 0);
}

fn length(bytes: &[u8]) -> [u8; 8] {
    (bytes.len() as u64).to_le_bytes()
}

async fn put(sink: &mut dyn Sink, bytes: &[u8]) -> Result<(), BundleError> {
    let head = length(bytes);
    sink.write(&head).await.map_err(BundleError::Stream)?;
    sink.write(bytes).await.map_err(BundleError::Stream)
}

/// Reads one piece, which may hold at most `most` bytes.
async fn take(source: &mut dyn Source, most: usize) -> Result<Vec<u8>, BundleError> {
    let head = source.read(8).await.map_err(BundleError::Refused)?;
    let head = head
        .try_into()
        .map_err(|_| BundleError::Refused("a length is cut short".to_owned()))?;
    let length = usize::try_from(u64::from_le_bytes(head)).unwrap_or(usize::MAX);
    if length > most {
        return Err(BundleError::Refused(format!("a piece of {length} bytes")));
    }
    source.read(length).await.map_err(BundleError::Refused)
}

impl Orchestrator {
    /// Writes the bundle of a job: its manifest, and every input and artefact that the manifest names. It holds one chunk at a time.
    ///
    /// # Errors
    /// Returns the refusal of the stream or the store.
    pub async fn export_bundle(
        &self,
        owned: &OwnedJob,
        sink: &mut dyn Sink,
    ) -> Result<(), BundleError> {
        let manifest = owned.manifest();
        sink.write(BUNDLE).await.map_err(BundleError::Stream)?;
        put(sink, &encode(&manifest).map_err(StoreError::from)?).await?;
        self.write_chunks(manifest.artefacts.values(), sink).await
    }

    async fn write_chunks(
        &self,
        records: impl Iterator<Item = &ArtefactRecord>,
        sink: &mut dyn Sink,
    ) -> Result<(), BundleError> {
        let mut written = BTreeSet::new();
        for record in records {
            for (index, chunk) in record.chunks.iter().enumerate() {
                if !written.insert(*chunk) {
                    continue;
                }
                if let Some(bytes) = self.store().read_chunk(record, index).await? {
                    put(sink, &bytes).await?;
                }
            }
        }
        Ok(())
    }

    /// Writes the geometry of the latest finished stage that has any as diagnostic data.
    ///
    /// # Errors
    /// Returns [`BundleError::Refused`] if no stage gave geometry, or the refusal of the stream or the store.
    pub async fn export_diagnostic(
        &self,
        owned: &OwnedJob,
        sink: &mut dyn Sink,
    ) -> Result<(), BundleError> {
        let manifest = owned.manifest();
        let stages = [StageKind::Solidification, StageKind::Reconstruction];
        let latest = stages.iter().find_map(|stage| manifest.stages.get(stage));
        let latest =
            latest.ok_or_else(|| BundleError::Refused("no stage gave geometry".to_owned()))?;
        let mut files = BTreeMap::new();
        let mut open: Vec<_> = latest
            .output
            .artefacts()
            .iter()
            .map(|item| item.address)
            .collect();
        while let Some(address) = open.pop() {
            if let Some(record) = manifest.artefacts.get(&address)
                && files.insert(address, record.clone()).is_none()
            {
                open.extend(&record.references);
            }
        }
        let unitless = self.is_uncalibrated(&manifest).await?;
        let header = DiagnosticGeometry {
            label: DiagnosticGeometry::LABEL.to_owned(),
            units: if unitless { "unitless" } else { "millimetre" }.to_owned(),
            stage: latest.output.kind(),
            output: latest.output.clone(),
            files: files.into_iter().collect(),
        };
        sink.write(DIAGNOSTIC).await.map_err(BundleError::Stream)?;
        put(sink, &encode(&header).map_err(StoreError::from)?).await?;
        self.write_chunks(header.files.iter().map(|(_, record)| record), sink)
            .await
    }

    /// Reads a bundle as a new job called `job`. Finished exports, all that the fourth stage committed, and every mark of a past attempt are left out, so that stage and its gate run again.
    ///
    /// # Errors
    /// Returns [`BundleError`]. The store then holds no new job, and what the import wrote is collected.
    pub async fn import_bundle(
        &self,
        job: JobId,
        source: &mut dyn Source,
    ) -> Result<(), BundleError> {
        let area = self.new_area("import")?;
        let lock = self.lock_area(&area).await?;
        let imported = async {
            let store = self.open_area(&area).await?;
            self.import_into(&store, job, source).await
        }
        .await;
        self.leave_area(&area).await?;
        drop(lock);
        // What the job leaves out, or all of a refused bundle, goes now. If that fails, the next opening of the store collects again.
        drop(self.collect().await);
        imported
    }

    async fn import_into(
        &self,
        store: &ArtefactStore,
        job: JobId,
        source: &mut dyn Source,
    ) -> Result<(), BundleError> {
        let most = store.chunk_max();
        let magic = source
            .read(BUNDLE.len())
            .await
            .map_err(BundleError::Refused)?;
        if magic != BUNDLE {
            return Err(BundleError::Refused("this is no job bundle".to_owned()));
        }
        let text = take(source, most).await?;
        let theirs: JobManifest =
            decode(&text).map_err(|error| BundleError::Refused(error.to_string()))?;
        if store.load_manifest(&job).await?.is_some() {
            return Err(BundleError::Refused(format!("a job {job} exists")));
        }
        let mut chunks = BTreeSet::new();
        for (address, record) in &theirs.artefacts {
            for chunk in &record.chunks {
                if !chunks.insert(*chunk) {
                    continue;
                }
                let bytes = take(source, most).await?;
                if store.hash_chunk(&bytes).await? != *chunk {
                    return Err(BundleError::Refused(format!("{address} fails its digest")));
                }
                store.put(&bytes).await?;
            }
        }
        if !source.at_end().await.map_err(BundleError::Refused)? {
            return Err(BundleError::Refused(
                "bytes follow the last chunk".to_owned(),
            ));
        }
        let manifest = self.trusted(job, theirs)?;
        store
            .commit_manifest(None, &manifest)
            .await
            .map_err(|error| match error {
                StoreError::Corrupt(item) | StoreError::Missing(item) => {
                    BundleError::Refused(format!("{item} is not what its record says"))
                }
                error => error.into(),
            })?;
        Ok(())
    }

    /// Keeps of a foreign manifest what can be checked: the request, and the work of the first three stages.
    fn trusted(&self, job: JobId, theirs: JobManifest) -> Result<JobManifest, BundleError> {
        let request = theirs.request;
        let request =
            request.ok_or_else(|| BundleError::Refused("it asks for nothing".to_owned()))?;
        let used = request
            .components
            .values()
            .flat_map(|choice| &choice.weights);
        for weight in used.chain(&theirs.weights) {
            if !self
                .anchors()
                .iter()
                .any(|anchor| anchor.identifier == *weight)
            {
                return Err(BundleError::UnknownWeight(weight.clone()));
            }
        }
        let is_kept = |stage: &StageKind| *stage < StageKind::Solidification;
        let mut manifest = JobManifest::new(job);
        manifest.request = Some(request);
        manifest.weights = theirs.weights;
        manifest.artefacts = theirs.artefacts;
        manifest
            .artefacts
            .retain(|_, record| record.produced_by.as_ref().is_none_or(is_kept));
        manifest.stages = theirs.stages;
        manifest.stages.retain(|stage, _| is_kept(stage));
        manifest.outputs = theirs.outputs;
        manifest.outputs.retain(|stage, _| is_kept(stage));
        manifest.images = theirs.images;
        for record in manifest.stages.values() {
            for named in record.output.artefacts() {
                if !manifest.artefacts.contains_key(&named.address) {
                    let item = Item::Artefact(named.address);
                    return Err(BundleError::Refused(format!("{item} is not in it")));
                }
            }
        }
        Ok(manifest)
    }
}
