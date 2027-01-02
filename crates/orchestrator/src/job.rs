//! One job's manifest: which attempt may commit, and what is committed.

use std::cell::{Cell, RefCell};
use std::fmt;

use artefact_store::manifest::{AttemptMarker, FencingToken, JobId, JobManifest, StageRecord};
use artefact_store::store::{ArtefactStore, LoadedManifest, StoreError, StoredPayload};
use core_contracts::artefact::{ArtefactRef, ContentAddress, Schema, decode};
use core_contracts::ladder::Configuration;
use core_contracts::model_slot::ModelSlot;
use core_contracts::names::{JobState, StageKind, StepKind};
use core_contracts::stage::{InvalidDeclaration, SolidExport, StageError};
use core_contracts::version::VersionMismatch;

use crate::recovery;

/// Why a job could not go on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    /// The store refused an operation.
    Store(StoreError),
    /// A reply or commit came from an attempt that is no longer the active one (`A-035`).
    StaleToken(FencingToken),
    /// A stage was given, or gave, an artefact that the job's store does not hold as claimed (`A-039`).
    NotAnArtefact {
        /// The address.
        address: ContentAddress,
        /// What is wrong with it.
        reason: String,
    },
    /// The stage's declaration is incomplete.
    Declaration(InvalidDeclaration),
    /// The stage was built against another major contract version.
    Version(VersionMismatch),
    /// The stage ended without its output.
    Stage(StageError),
    /// The solid may not be exported, for this reason (`A-012`, `A-013`).
    NotExportable(String),
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::StaleToken(token) => {
                write!(f, "attempt {} is no longer active", token.0.0)
            }
            Self::NotAnArtefact { address, reason } => write!(f, "{address}: {reason}"),
            Self::Declaration(error) => error.fmt(f),
            Self::Version(error) => error.fmt(f),
            Self::Stage(error) => error.fmt(f),
            Self::NotExportable(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for JobError {}

impl From<StoreError> for JobError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// What a worker reports when its stage has published its whole output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The token of the attempt that did the work.
    pub token: FencingToken,
    /// The stage that ran.
    pub stage: StageKind,
    /// Every payload that the attempt published.
    pub payloads: Vec<StoredPayload>,
    /// The stage's output, in the order of its contract.
    pub outputs: Vec<ContentAddress>,
    /// What the stage read and gave, for a job that can be resumed.
    pub record: Option<StageRecord>,
}

/// Gives an unfinished attempt a token that no attempt ever had, where a newer generation than the one that was read exists and is damaged. That generation may have superseded the attempt, so a late reply of it must be rejected (`A-035`), while recovery still finds the attempt and can end it (`A-019`).
fn without_superseded(mut loaded: LoadedManifest) -> LoadedManifest {
    if loaded.generation != loaded.newest && loaded.manifest.active.is_some() {
        let token = FencingToken(loaded.next());
        loaded.manifest.active = Some(token);
        if let Some(marker) = &mut loaded.manifest.marker {
            marker.token = token;
        }
    }
    loaded
}

/// The orchestrator's hold on one job.
pub struct Job {
    store: ArtefactStore,
    committed: RefCell<LoadedManifest>,
    models: ModelSlot,
    pub(crate) cancelled: Cell<bool>,
    pub(crate) work_units: Cell<u64>,
}

impl Job {
    /// Opens `job`, and creates it if the store does not know it.
    ///
    /// # Errors
    /// Returns [`JobError::Store`] if the manifest cannot be read or created.
    pub async fn open(store: ArtefactStore, job: JobId) -> Result<Self, JobError> {
        let committed = match store.load_manifest(&job).await? {
            Some(loaded) => without_superseded(loaded),
            None => store.commit_manifest(None, &JobManifest::new(job)).await?,
        };
        Ok(Self {
            store,
            committed: RefCell::new(committed),
            models: ModelSlot::new(),
            cancelled: Cell::new(false),
            work_units: Cell::new(0),
        })
    }

    /// The store that holds the job.
    #[must_use]
    pub const fn store(&self) -> &ArtefactStore {
        &self.store
    }

    /// The committed manifest.
    #[must_use]
    pub fn manifest(&self) -> JobManifest {
        self.committed.borrow().manifest.clone()
    }

    /// The model slot that every stage of the job shares (`A-081`).
    #[must_use]
    pub const fn model_slot(&self) -> &ModelSlot {
        &self.models
    }

    /// Asks the running job to stop. Its attempt sees the request at its next checkpoint, and one that finishes regardless, or has not started its work, ends as cancelled too. A later run starts without the request.
    pub fn request_cancel(&self) {
        self.cancelled.set(true);
    }

    /// The number of work units that the latest attempt has finished.
    #[must_use]
    pub const fn work_units(&self) -> u64 {
        self.work_units.get()
    }

    /// Commits a change, or keeps it in memory if storage refuses it or the manifest has no room for it, so that this instance shows the right state although a relaunch must find it again (`A-017`). Only for changes of state, never for a token or an output.
    ///
    /// # Errors
    /// Returns [`JobError::Store`] for anything but a refusal of the host or a manifest that is too large.
    pub(crate) async fn note(&self, change: impl Fn(&mut JobManifest)) -> Result<(), JobError> {
        match self.commit(&change).await {
            Err(JobError::Store(StoreError::Storage { .. } | StoreError::Manifest(_))) => {
                change(&mut self.committed.borrow_mut().manifest);
                Ok(())
            }
            ended => ended,
        }
    }

    /// Updates the step in the marker of the active attempt, if it keeps one.
    pub(crate) async fn mark(&self, kind: StepKind, name: Option<&str>) -> Result<(), JobError> {
        if self.committed.borrow().manifest.marker.is_none() {
            return Ok(());
        }
        self.commit(|manifest| {
            if let Some(marker) = &mut manifest.marker {
                marker.step_kind = kind;
                marker.last_step = name.map(ToOwned::to_owned);
            }
        })
        .await
    }

    /// Writes the backend and tiers with which the active attempt goes on to its marker (row 8).
    pub(crate) async fn mark_configuration(
        &self,
        configuration: &Configuration,
    ) -> Result<(), JobError> {
        self.commit(|manifest| {
            if let Some(marker) = &mut manifest.marker {
                marker.memory_tier = configuration.memory_tier;
                marker.quality_tier = configuration.quality_tier;
                marker.backend.clone_from(&configuration.backend);
            }
        })
        .await
    }

    /// Notes that the active stage makes its single attempt to get a lost device back, and returns whether it still had one (`A-020`).
    pub(crate) async fn spend_reacquisition(&self) -> Result<bool, JobError> {
        let stage = match &self.committed.borrow().manifest.marker {
            Some(marker) => marker.stage,
            None => return Ok(false),
        };
        let mut spent = recovery::spent_by(&self.committed.borrow().manifest, stage);
        if spent.reacquired {
            return Ok(false);
        }
        spent.reacquired = true;
        self.commit(|manifest| manifest.spent = Some(spent)).await?;
        Ok(true)
    }

    pub(crate) async fn commit(
        &self,
        change: impl FnOnce(&mut JobManifest),
    ) -> Result<(), JobError> {
        let base = self.committed.borrow().clone();
        let mut manifest = base.manifest.clone();
        change(&mut manifest);
        let committed = self.store.commit_manifest(Some(&base), &manifest).await?;
        self.committed.replace(committed);
        Ok(())
    }

    async fn read<T: Schema>(&self, reference: ArtefactRef<T>) -> Result<T, JobError> {
        read_artefact(&self.store, &self.manifest(), reference).await
    }

    /// Checks that the solid passed the gate (`A-012`), and that its verdict, report, and tags describe this solid and no other (`A-013`). Every export passes here before its exporter sees anything.
    ///
    /// # Errors
    /// Returns [`JobError::NotExportable`] with the reason, or the store's refusal.
    pub(crate) async fn check_exportable(&self, input: &SolidExport) -> Result<(), JobError> {
        let refuse = |reason: String| Err(JobError::NotExportable(reason));
        let verdict = self.read(input.verdict).await?;
        if !verdict.passed() {
            let defects = verdict.defects.iter().map(|defect| defect.detail.as_str());
            let defects: Vec<_> = defects.collect();
            return refuse(format!(
                "the solid did not pass its gate: {}",
                defects.join("; ")
            ));
        }
        let report = self.read(input.report).await?;
        let provenance = self.read(input.provenance).await?;
        let others = [
            ("gate verdict", verdict.solid.address()),
            ("printability report", report.solid.address()),
            ("provenance", provenance.solid),
        ];
        for (name, solid) in others {
            if solid != input.solid.address() {
                return refuse(format!("the {name} describes another solid"));
            }
        }
        Ok(())
    }

    /// Stores an input of the job, such as a photograph, and returns its address.
    ///
    /// # Errors
    /// Returns [`JobError::Store`] if it cannot be stored or committed.
    pub async fn add_input(&self, bytes: &[u8]) -> Result<ContentAddress, JobError> {
        let stored = self.store.put(bytes).await?;
        let address = stored.address;
        self.commit(|manifest| {
            manifest.artefacts.entry(address).or_insert(stored.record);
        })
        .await?;
        Ok(address)
    }

    /// Starts an attempt. Its token, and the marker of a heavy stage or an exact export, are stored when this returns, and every earlier token is superseded.
    ///
    /// # Errors
    /// Returns [`JobError::Store`] if the token cannot be stored, in which case the attempt must not start.
    pub async fn begin(
        &self,
        stage: StageKind,
        step_kind: StepKind,
        configuration: &Configuration,
    ) -> Result<FencingToken, JobError> {
        self.begin_with(stage, step_kind, configuration, None).await
    }

    /// As [`Job::begin`], and names the component in the marker.
    pub(crate) async fn begin_with(
        &self,
        stage: StageKind,
        step_kind: StepKind,
        configuration: &Configuration,
        component: Option<String>,
    ) -> Result<FencingToken, JobError> {
        let token = FencingToken(self.committed.borrow().next());
        let marked = stage.is_heavy() || step_kind == StepKind::ExactExport;
        let marker = marked.then(|| AttemptMarker {
            token,
            stage,
            step_kind,
            last_step: None,
            memory_tier: configuration.memory_tier,
            quality_tier: configuration.quality_tier,
            backend: configuration.backend.clone(),
            component,
        });
        self.commit(|manifest| {
            manifest.active = Some(token);
            manifest.marker = marker;
            // An export attempt that fails, is cancelled, or dies must leave the job as it stood.
            if stage.is_heavy() {
                manifest.state = JobState::Running;
            }
        })
        .await?;
        self.work_units.set(0);
        Ok(token)
    }

    /// Fails unless `token` belongs to the active attempt.
    pub(crate) fn check(&self, token: FencingToken) -> Result<(), JobError> {
        if self.committed.borrow().manifest.active == Some(token) {
            return Ok(());
        }
        Err(JobError::StaleToken(token))
    }

    /// Commits a finished stage and ends its attempt.
    ///
    /// # Errors
    /// Returns [`JobError::StaleToken`], and changes nothing, unless the reply comes from the active attempt, [`JobError::NotAnArtefact`] if it names an output that neither the job nor the attempt has stored, or [`JobError::Store`] if a payload is not stored right.
    pub async fn accept(&self, reply: Reply) -> Result<(), JobError> {
        self.accept_with(reply, |_| {}).await
    }

    /// As [`Job::accept`], with a further change in the same update, so that output and state appear together (`A-052`).
    pub(crate) async fn accept_with(
        &self,
        reply: Reply,
        change: impl FnOnce(&mut JobManifest),
    ) -> Result<(), JobError> {
        self.check(reply.token)?;
        let known = self.manifest().artefacts;
        for address in &reply.outputs {
            let published = reply.payloads.iter().any(|own| own.address == *address);
            if !published && !known.contains_key(address) {
                return Err(JobError::NotAnArtefact {
                    address: *address,
                    reason: "not an artefact of the job".to_owned(),
                });
            }
        }
        self.commit(|manifest| {
            for payload in reply.payloads {
                let mut record = payload.record;
                record.produced_by = Some(reply.stage);
                let entry = manifest.artefacts.entry(payload.address);
                entry.or_insert(record);
            }
            manifest.outputs.insert(reply.stage, reply.outputs);
            if let Some(record) = reply.record {
                manifest.stages.insert(reply.stage, record);
            }
            manifest.active = None;
            manifest.marker = None;
            if reply.stage == StageKind::Export {
                manifest.state = JobState::Completed;
            }
            change(manifest);
        })
        .await
    }

    /// Ends the attempt of `token` without output and moves the job to `state`.
    ///
    /// # Errors
    /// Returns [`JobError::StaleToken`], and changes nothing, unless the attempt is the active one.
    pub async fn retire(&self, token: FencingToken, state: JobState) -> Result<(), JobError> {
        self.check(token)?;
        self.commit(|manifest| {
            manifest.active = None;
            manifest.marker = None;
            manifest.state = state;
        })
        .await
    }
}

/// Reads a structured artefact that `manifest` names.
///
/// # Errors
/// Returns [`JobError::NotAnArtefact`] if the job holds no such `T`, or the store's refusal.
pub(crate) async fn read_artefact<T: Schema>(
    store: &ArtefactStore,
    manifest: &JobManifest,
    reference: ArtefactRef<T>,
) -> Result<T, JobError> {
    let address = reference.address();
    let wrong = |reason: String| JobError::NotAnArtefact { address, reason };
    let record = manifest.artefacts.get(&address);
    let record = record.ok_or_else(|| wrong("not an artefact of the job".to_owned()))?;
    let bytes = store.read(record).await?;
    decode(&bytes).map_err(|error| wrong(error.to_string()))
}
