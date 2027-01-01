//! Runs a job through a host's boundaries and brings it back after every way in which an attempt can end.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fmt;
use std::rc::Rc;

use artefact_store::delivery::{Delivered, DeliveryError, Destination, Parcel};
use artefact_store::inventory::{Collection, Inventory, StoredWeight};
use artefact_store::lock::LockGuard;
use artefact_store::manifest::{
    FencingToken, ImageFault, Item, JobId, JobManifest, StageRecord, TimeLimit,
};
use artefact_store::storage::{AreaId, Key, StorageError};
use artefact_store::store::{ArtefactStore, StoreError, StoredPayload, WeightAnchor};
use core_contracts::artefact::{ArtefactRef, ContentAddress, encode};
use core_contracts::choices::{Question, UserChoices};
use core_contracts::ladder::{Configuration, MemoryTier};
use core_contracts::names::{
    CalibrationStatus, ExportFormat, JobMode, JobState, Route, StageKind, StepKind,
};
use core_contracts::schema::{
    BuildSettings, CalibrationResult, CalibrationSignal, Diagnostic, Export, GateVerdict,
};
use core_contracts::stage::{
    Exchange, ExportInput, JobRequest, PeakEstimate, Progress, ReconstructedShape, StageError,
    StageInput, StageOutput,
};

use crate::gate::StageGate;
use crate::host::{Answer, Assignment, BoundaryId, Ending, Event, Host, Isolation, Message, Work};
use crate::job::{Job, JobError, Reply, read_artefact};
use crate::pipeline::Stages;
use crate::recovery::{self, End, Exhausted, Goal, Row};
use crate::watchdog::{TimeLimits, Watchdog};
use crate::worker::{Fault, rejected_item};

/// What a state record needs beyond two copies of the manifest: the names of rejected items and their errors.
const RECORD_MARGIN: u64 = 4096;

/// What the user must know before a rebuild as a thickened shell (`A-042`).
pub const THICKEN_WARNING: &str = "The solid could not be repaired without moving its surface too far. It can be rebuilt as a thickened shell instead. Openings, clearances, and small parts may then close or vanish.";

/// Why a hybrid job without a marked region does not start (`A-033`).
pub const NO_REGION: &str = "Mark the regions of at least one photo that are parametric, or choose an organic or a parametric reconstruction.";

/// One application instance on its host.
pub struct Orchestrator {
    host: Rc<dyn Host>,
    store: ArtefactStore,
    stages: Stages,
    anchors: Vec<WeightAnchor>,
    limits: Cell<TimeLimits>,
    budget: Cell<u64>,
    chunk_max: usize,
    intakes: Cell<u64>,
    /// Whether an image decoder of this instance has faulted, after which memory may still be held (`A-114`).
    decoder_faulted: Cell<bool>,
    stage_gate: Option<StageGate>,
}

/// A job as this instance may use it.
pub enum Opened {
    /// The instance owns the job and may run it.
    Owned(Box<OwnedJob>),
    /// Another live instance owns the job, or the host cannot tell whether one does (`A-113`).
    ReadOnly(Box<JobManifest>),
}

/// A job that this instance owns until it drops this value.
pub struct OwnedJob {
    job: Job,
    ended: RefCell<Option<Diagnostic>>,
    _lock: Option<Box<dyn LockGuard>>,
}

impl OwnedJob {
    /// The job's manifest, with any state that storage refused to record.
    #[must_use]
    pub fn manifest(&self) -> JobManifest {
        self.job.manifest()
    }

    /// The job.
    #[must_use]
    pub const fn job(&self) -> &Job {
        &self.job
    }

    /// Why the last attempt of this instance ended without output, where it said so.
    #[must_use]
    pub fn last_failure(&self) -> Option<Diagnostic> {
        self.ended.borrow().clone()
    }
}

/// What the application offers for a job that cannot go on by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// Run the attempt again with a longer limit (`A-170`).
    LongerLimit(TimeLimit),
    /// Run the attempt again as it was.
    Rerun,
    /// Free storage through the reclaim list (`A-100`).
    Reclaim,
    /// Supply these inputs or weights again.
    Supply(Vec<Item>),
    /// Export a faceted mesh in place of the exact file (`A-064`). The job's diagnostic names the failure.
    Faceted {
        /// The features whose analytic surfaces the mesh only approximates.
        lost: Vec<String>,
    },
    /// Answer the question that the job waits for, with [`Orchestrator::choose`]. The job's diagnostic says what it is about.
    Answer(Question),
    /// Hand the views, masks, poses, signals, and scale of a parametric part that did not compile to an organic route, which [`Orchestrator::hand_over`] does once the user has chosen one (`A-048`, `A-117`).
    OrganicHandoff,
    /// Export the committed solid.
    PrintableExport,
    /// Rebuild a solid that repair could not save as a thickened shell, which [`Orchestrator::rebuild_thickened`] does once the user has read the warning and confirmed (`A-042`).
    ThickenedRebuild {
        /// What the user must know first.
        warning: &'static str,
    },
    /// Export completed geometry as non-printable diagnostic data, without units on an uncalibrated job (`A-108`).
    DiagnosticGeometry {
        /// Whether the geometry has no scale.
        unitless: bool,
    },
    /// Export the job bundle for a host with more memory (`A-108`).
    Bundle,
    /// Restart the application, which releases the memory that a faulted decoder may still hold, and let the job go on (`A-114`).
    Restart,
}

/// What follows an attempt.
enum Next {
    /// The job goes on.
    Again,
    /// The job stops in its present state.
    Stop,
}

/// How a supervised attempt ended, with what it left.
enum Ended {
    Finished {
        payloads: Vec<StoredPayload>,
        output: Box<StageOutput>,
        /// Whether the user cancelled the job while the output was on its way.
        cancelled: bool,
    },
    Failed(StageError),
    Storage(Vec<Fault>),
    TimedOut(TimeLimit),
    /// Work submitted to a device did not finish in time, or failed in a way that is no context loss.
    DeviceHung,
    Cancelled,
    Died,
}

/// Why one image was not decoded.
enum DecodeFault {
    /// The decoder found the image unusable, which leaves the decoder sound.
    Diagnosed(String),
    /// The host refused this many bytes.
    Memory(u64),
    /// The decoder trapped, died, hung, or could not start.
    Other(String),
}

impl fmt::Display for DecodeFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Diagnosed(reason) | Self::Other(reason) => f.write_str(reason),
            Self::Memory(requested) => StageError::AllocationFailed {
                requested: *requested,
            }
            .fmt(f),
        }
    }
}

/// One attempt while it runs.
struct Attempt<'a> {
    job: &'a Job,
    assignment: Assignment,
    limit: TimeLimit,
}

impl Orchestrator {
    /// Opens the store as this instance and removes what nothing references (`A-165`).
    ///
    /// `budget` is the memory that one heavy stage may use, in bytes.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn open(
        host: Rc<dyn Host>,
        stages: Stages,
        anchors: Vec<WeightAnchor>,
        limits: TimeLimits,
        budget: u64,
        chunk_max: usize,
    ) -> Result<Self, StoreError> {
        let store = open_store(host.as_ref(), host.instance(), chunk_max).await?;
        let orchestrator = Self {
            host,
            store,
            stages,
            anchors,
            limits: Cell::new(limits),
            budget: Cell::new(budget),
            chunk_max,
            intakes: Cell::new(0),
            decoder_faulted: Cell::new(false),
            stage_gate: None,
        };
        orchestrator.collect().await?;
        Ok(orchestrator)
    }

    /// Judges the backend of each heavy stage from here on. A host whose stages dispatch kernels to another backend than the CPU one needs a gate, since without it a stage runs on the backend that its job names.
    #[must_use]
    pub fn with_stage_gate(mut self, gate: StageGate) -> Self {
        self.stage_gate = Some(gate);
        self
    }

    /// The store, as this instance opened it.
    #[must_use]
    pub const fn store(&self) -> &ArtefactStore {
        &self.store
    }

    /// The host.
    #[must_use]
    pub fn host(&self) -> &dyn Host {
        self.host.as_ref()
    }

    /// The size of every chunk but the last that the store writes, in bytes.
    #[must_use]
    pub const fn chunk_bytes(&self) -> usize {
        self.chunk_max
    }

    /// The digests of every weight that the application trusts.
    #[must_use]
    pub fn anchors(&self) -> &[WeightAnchor] {
        &self.anchors
    }

    /// The time limits in force.
    #[must_use]
    pub const fn limits(&self) -> TimeLimits {
        self.limits.get()
    }

    /// Changes one time limit for every later attempt (`A-169`).
    pub fn set_limit(&self, limit: TimeLimit, milliseconds: u64) {
        let mut limits = self.limits.get();
        limits.set(limit, milliseconds);
        self.limits.set(limits);
    }

    /// Changes the memory that one heavy stage may use, in bytes, for every later attempt. What a host has free is another figure each time.
    pub fn set_budget(&self, budget: u64) {
        self.budget.set(budget);
    }

    // ---- Ownership and relaunch

    /// Opens a job, creates it if the store does not know it, and resolves what an earlier instance left unfinished (`A-019`).
    ///
    /// `sole` states that the user has confirmed that no other instance runs. It counts only on a host without locks.
    ///
    /// # Errors
    /// Returns [`JobError::Store`] if the manifest cannot be read or created.
    pub async fn open_job(&self, id: JobId, sole: bool) -> Result<Opened, JobError> {
        let lock = match self.host.locks() {
            Some(locks) => locks
                .try_acquire(&job_lock(&id))
                .await
                .map_err(|error| host_error(&id, error))?,
            None if sole => None,
            None => return self.read_only(&id).await,
        };
        if lock.is_none() && self.host.locks().is_some() {
            return self.read_only(&id).await;
        }
        let owned = OwnedJob {
            job: Job::open(self.store.clone(), id).await?,
            ended: RefCell::new(None),
            _lock: lock,
        };
        self.resolve_unfinished(&owned).await?;
        Ok(Opened::Owned(Box::new(owned)))
    }

    async fn read_only(&self, id: &JobId) -> Result<Opened, JobError> {
        let loaded = self.store.load_manifest(id).await?;
        let manifest =
            loaded.map_or_else(|| JobManifest::new(id.clone()), |loaded| loaded.manifest);
        Ok(Opened::ReadOnly(Box::new(manifest)))
    }

    async fn resolve_unfinished(&self, owned: &OwnedJob) -> Result<(), JobError> {
        let manifest = owned.manifest();
        let Some(token) = manifest.active else {
            return Ok(());
        };
        let orphans = self.host.end_orphans().await;
        orphans.map_err(|error| host_error(&manifest.job, error))?;
        match &manifest.marker {
            // A printable export keeps no marker, and its death leaves the job as it stood.
            None => owned.job.retire(token, manifest.state).await?,
            Some(marker) => {
                if let Err(error) = self.probe(&manifest).await {
                    self.trouble(&owned.job, vec![(Item::Record, error)])
                        .await?;
                } else {
                    let row = recovery::row(End::ProcessDied, marker.stage, marker.step_kind);
                    self.apply(owned, row, None).await?;
                }
            }
        }
        self.leave_area(&AreaId::attempt(&manifest.job, token))
            .await?;
        Ok(())
    }

    /// Asks for the capacity of a state record and writes as much, since storage that failed to record its own failure looks like a death (`A-017`).
    async fn probe(&self, manifest: &JobManifest) -> Result<(), StorageError> {
        let storage = self.store.storage();
        let size = record_size(manifest);
        let bytes = vec![
            0;
            usize::try_from(size)
                .unwrap_or(self.chunk_max)
                .min(self.chunk_max)
        ];
        let address = self.store.hash_chunk(&bytes).await;
        let address = address.map_err(|error| StorageError::Failed(error.to_string()))?;
        storage.reserve(0).await?;
        let staged = storage
            .stage(&Key::blob(address), bytes.len() as u64)
            .await?;
        let written = async {
            storage.append(staged, &bytes).await?;
            storage.flush(staged).await
        }
        .await;
        storage.discard(staged).await?;
        written
    }

    // ---- What the user does

    /// Stores what the user asked for. An image that an earlier run rejected or kept for a fault of its decoder is decoded again, since the user submits it again (`A-114`). The weights of its components that are stored now are named in the manifest (`A-119`).
    ///
    /// # Errors
    /// Returns the store's refusal, which also sets the job's state.
    pub async fn start(&self, owned: &OwnedJob, request: JobRequest) -> Result<(), JobError> {
        let mut stored = BTreeSet::new();
        for anchor in &self.anchors {
            let used = request.components.values();
            let mut used = used.flat_map(|choice| &choice.weights);
            if used.any(|weight| *weight == anchor.identifier)
                && self.store.has_weight(anchor).await?
            {
                stored.insert(anchor.identifier.clone());
            }
        }
        let changed = owned
            .job
            .commit(|manifest| {
                if !manifest.images.is_empty() {
                    manifest.images.clear();
                    manifest.stages.remove(&StageKind::Ingestion);
                }
                manifest.request = Some(request);
                manifest.weights.extend(stored);
                manifest.state = JobState::Running;
            })
            .await;
        self.or_trouble(owned, changed).await
    }

    /// Stores an input. A refusal names it in the job's state.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn add_input(
        &self,
        owned: &OwnedJob,
        bytes: &[u8],
    ) -> Result<ContentAddress, JobError> {
        let area = self.new_area("intake")?;
        let lock = self.lock_area(&area).await?;
        let added = async {
            let store = open_store(self.host.as_ref(), &area, self.chunk_max).await?;
            let stored = store.put(bytes).await?;
            let address = stored.address;
            owned
                .job
                .commit(|manifest| {
                    let entry = manifest.artefacts.entry(address);
                    entry.or_insert(stored.record);
                })
                .await?;
            Ok(address)
        }
        .await;
        self.leave_area(&area).await?;
        drop(lock);
        match added {
            Err(JobError::Store(error @ StoreError::Storage { .. })) => {
                let whole = self.store.address(bytes).await?;
                let item = match rejected_item(&error, Item::Input) {
                    Item::Record => Item::Record,
                    _ => Item::Input(whole),
                };
                self.store_trouble(
                    &owned.job,
                    vec![Fault {
                        item,
                        error: error.clone(),
                    }],
                )
                .await?;
                Err(JobError::Store(error))
            }
            added => added,
        }
    }

    /// Stores a weight for a job, from chunks in order, and names it in the manifest. A refusal of the host names it in the job's state.
    ///
    /// # Errors
    /// Returns [`JobError::Store`] for a weight that the trust anchor does not hold, a chunk that does not match it, or the host's refusal.
    pub async fn add_weight(
        &self,
        owned: &OwnedJob,
        identifier: &str,
        next: impl AsyncFnMut() -> Option<Vec<u8>>,
    ) -> Result<(), JobError> {
        let anchor = self.anchor(identifier);
        let anchor = anchor.ok_or_else(|| StoreError::Missing(identifier.to_owned()))?;
        let area = self.new_area("weight")?;
        let lock = self.lock_area(&area).await?;
        let stored = async {
            let store = open_store(self.host.as_ref(), &area, self.chunk_max).await?;
            store.put_weight(anchor, next).await
        }
        .await;
        self.leave_area(&area).await?;
        drop(lock);
        match stored {
            Err(error @ StoreError::Storage { .. }) => {
                let fault = Fault {
                    item: Item::Weight(identifier.to_owned()),
                    error: error.clone(),
                };
                self.store_trouble(&owned.job, vec![fault]).await?;
                Err(JobError::Store(error))
            }
            Err(error) => Err(JobError::Store(error)),
            Ok(()) => {
                let named = owned
                    .job
                    .commit(|manifest| {
                        manifest.weights.insert(identifier.to_owned());
                    })
                    .await;
                self.or_trouble(owned, named).await
            }
        }
    }

    /// Lets a job that waits for storage, an item, or the user go on, once storage takes a write again. Items that only the user can supply keep it where it is.
    ///
    /// # Errors
    /// Returns the first error that the job's state does not name.
    pub async fn resume(&self, owned: &OwnedJob, goal: Goal) -> Result<JobState, JobError> {
        let manifest = owned.manifest();
        if let Err(error) = self.probe(&manifest).await {
            let mut troubles = manifest.troubles.clone();
            if troubles.is_empty() {
                troubles.push((Item::Record, error.to_string()));
            }
            let state = state_of(&error);
            owned
                .job
                .note(|manifest| {
                    manifest.state = state;
                    manifest.troubles.clone_from(&troubles);
                })
                .await?;
            return Ok(state);
        }
        let changed = owned
            .job
            .commit(|manifest| {
                if manifest.state == JobState::Halted {
                    manifest.spent = None;
                }
                manifest.state = JobState::Running;
                manifest.troubles.clear();
                manifest.halt = None;
                manifest.exceeded = None;
                manifest.question = None;
                manifest.diagnostic = None;
            })
            .await;
        self.or_trouble(owned, changed).await?;
        self.advance(owned, goal, true).await
    }

    /// Runs the job until it completes or stops. It does nothing for a job that waits for the user or has halted.
    ///
    /// # Errors
    /// Returns the first error that the job's state does not name.
    pub async fn run(&self, owned: &OwnedJob) -> Result<JobState, JobError> {
        match owned.manifest().state {
            JobState::Running => self.advance(owned, Goal::Export, false).await,
            state => Ok(state),
        }
    }

    /// Exports the job's solid, again if need be. A stage runs only if it must.
    ///
    /// # Errors
    /// As for [`Orchestrator::run`].
    pub async fn export(
        &self,
        owned: &OwnedJob,
        format: ExportFormat,
    ) -> Result<JobState, JobError> {
        let current = owned.manifest().request.map(|request| request.format);
        if current != Some(format) {
            let changed = owned
                .job
                .commit(|manifest| {
                    if let Some(request) = &mut manifest.request {
                        request.format = format;
                    }
                    manifest.omitted = None;
                })
                .await;
            self.or_trouble(owned, changed).await?;
        }
        self.advance(owned, Goal::Export, false).await
    }

    /// Sets how the solid is built and judged, `None` for as it lies and at the default thresholds. The next export runs the fourth stage again if this changes anything (`A-013`).
    ///
    /// # Errors
    /// Returns the store's refusal, which also sets the job's state.
    pub async fn set_build(
        &self,
        owned: &OwnedJob,
        settings: Option<&BuildSettings>,
    ) -> Result<(), JobError> {
        let stored = match settings {
            Some(settings) => {
                let bytes = encode(settings).map_err(|error| {
                    JobError::NotExportable(format!("the build settings are not valid: {error}"))
                })?;
                Some(ArtefactRef::new(self.add_input(owned, &bytes).await?))
            }
            None => None,
        };
        let changed = owned
            .job
            .commit(|manifest| {
                if let Some(request) = &mut manifest.request {
                    request.settings = stored;
                }
            })
            .await;
        self.or_trouble(owned, changed).await
    }

    /// Rebuilds the solid as a thickened shell and exports it if that passes the gate. Calling this is the user's confirmation. It does nothing for a job that does not offer it.
    ///
    /// # Errors
    /// As for [`Orchestrator::run`].
    pub async fn rebuild_thickened(&self, owned: &OwnedJob) -> Result<JobState, JobError> {
        let manifest = owned.manifest();
        if !self.can_thicken(&manifest).await? {
            return Ok(manifest.state);
        }
        let changed = owned
            .job
            .commit(|manifest| {
                if let Some(request) = &mut manifest.request {
                    request.thicken = true;
                }
            })
            .await;
        self.or_trouble(owned, changed).await?;
        self.advance(owned, Goal::Export, false).await
    }

    /// Starts the organic `route` for a parametric part that failed. Calling this is the user's choice. Ingestion and calibration are not repeated, so the route reads the very artefacts that the parametric part was made from. It does nothing for a job that does not offer it.
    ///
    /// # Errors
    /// As for [`Orchestrator::run`].
    pub async fn hand_over(&self, owned: &OwnedJob, route: Route) -> Result<JobState, JobError> {
        let manifest = owned.manifest();
        if !can_hand_over(&manifest) {
            return Ok(manifest.state);
        }
        let changed = owned
            .job
            .commit(|manifest| {
                if let Some(request) = &mut manifest.request {
                    request.hand_over(route);
                }
                manifest.state = JobState::Running;
                manifest.diagnostic = None;
            })
            .await;
        self.or_trouble(owned, changed).await?;
        self.advance(owned, Goal::Export, false).await
    }

    /// Stores what the user says about the shape in place of what they said before, and lets a job that waited for it, or that failed, go on.
    ///
    /// # Errors
    /// As for [`Orchestrator::run`].
    pub async fn choose(
        &self,
        owned: &OwnedJob,
        choices: &UserChoices,
    ) -> Result<JobState, JobError> {
        let bytes = encode(choices).map_err(|error| {
            JobError::NotExportable(format!("the choices are not valid: {error}"))
        })?;
        let stored = ArtefactRef::new(self.add_input(owned, &bytes).await?);
        self.change(owned, |request| request.choices = Some(stored))
            .await
    }

    /// Replaces the scale signals: `signals` were marked on the photographs, and `picked` on the reconstructed object. This is how the user resolves a conflict (`A-036`).
    ///
    /// # Errors
    /// As for [`Orchestrator::run`].
    pub async fn set_signals(
        &self,
        owned: &OwnedJob,
        signals: &[ArtefactRef<CalibrationSignal>],
        picked: &[ArtefactRef<CalibrationSignal>],
    ) -> Result<JobState, JobError> {
        self.change(owned, |request| {
            request.signals = signals.to_vec();
            request.object_signals = picked.to_vec();
        })
        .await
    }

    /// Changes the request of a job that this state does not keep, and runs the stages whose input changes with it.
    async fn change(
        &self,
        owned: &OwnedJob,
        change: impl Fn(&mut JobRequest),
    ) -> Result<JobState, JobError> {
        let changed = owned
            .job
            .commit(|manifest| {
                if let Some(request) = &mut manifest.request {
                    change(request);
                }
                if matches!(
                    manifest.state,
                    JobState::AwaitingChoice | JobState::Failed | JobState::Completed
                ) {
                    manifest.state = JobState::Running;
                    manifest.diagnostic = None;
                    manifest.question = None;
                }
            })
            .await;
        self.or_trouble(owned, changed).await?;
        self.run(owned).await
    }

    /// The features of the job's parametric part that a mesh only approximates.
    async fn lost_in_mesh(&self, manifest: &JobManifest) -> Result<Vec<String>, JobError> {
        let record = manifest.stages.get(&StageKind::Reconstruction);
        let Some(StageOutput::Reconstruction(output)) = record.map(|record| &record.output) else {
            return Ok(Vec::new());
        };
        let ((ReconstructedShape::Parametric(part), _) | (_, Some(part))) =
            (output.shape, output.part)
        else {
            return Ok(Vec::new());
        };
        match self.read(manifest, part).await {
            // A lost part is made again before anything is exported from it.
            Err(JobError::Store(StoreError::Missing(_) | StoreError::Corrupt(_))) => Ok(Vec::new()),
            part => part.map(|part| part.faceted_features()),
        }
    }

    /// Whether the fourth stage repaired an organic solid in vain and has not thickened it yet. A failed parametric part is never rebuilt (`A-116`).
    async fn can_thicken(&self, manifest: &JobManifest) -> Result<bool, JobError> {
        let record = manifest.stages.get(&StageKind::Solidification);
        let Some((StageInput::Solidification(input), StageOutput::Solidification(output))) =
            record.map(|record| (&record.input, &record.output))
        else {
            return Ok(false);
        };
        // Nor is a hybrid, whose part a rebuild would round off (`A-187`).
        let parametric =
            input.part.is_some() || matches!(input.shape, ReconstructedShape::Parametric(_));
        if input.thicken || parametric {
            return Ok(false);
        }
        Ok(match self.verdict(manifest, output.verdict).await? {
            Some(verdict) => !verdict.passed(),
            None => false,
        })
    }

    /// Makes what a view of `stage` reads available. Nothing runs unless something is lost, which the job's state then names.
    ///
    /// # Errors
    /// As for [`Orchestrator::run`].
    pub async fn view(&self, owned: &OwnedJob, stage: StageKind) -> Result<JobState, JobError> {
        self.advance(owned, Goal::View(stage), false).await
    }

    /// What the application offers in the job's present state.
    ///
    /// # Errors
    /// Returns the store's refusal to read the job's calibration or verdict.
    pub async fn offers(&self, owned: &OwnedJob) -> Result<Vec<Offer>, JobError> {
        let manifest = owned.manifest();
        let mut offers = Vec::new();
        match manifest.state {
            JobState::Halted => {
                if manifest.stages.contains_key(&StageKind::Reconstruction) {
                    let unitless = self.is_uncalibrated(&manifest).await?;
                    offers.push(Offer::DiagnosticGeometry { unitless });
                }
                offers.push(Offer::Bundle);
                return Ok(offers);
            }
            JobState::StorageExhausted => offers.push(Offer::Reclaim),
            JobState::StorageError | JobState::Failed | JobState::Cancelled => {
                offers.push(Offer::Rerun);
                if can_hand_over(&manifest) {
                    offers.push(Offer::OrganicHandoff);
                }
            }
            JobState::ArtefactEvicted | JobState::MissingWeights => {
                let supplied = manifest.troubles.iter().map(|(item, _)| item);
                let supplied = supplied.filter(|item| !matches!(item, Item::Artefact(_)));
                offers.push(Offer::Supply(supplied.cloned().collect()));
                // What the other offers depend on may be among what is lost.
                if manifest.state == JobState::ArtefactEvicted {
                    return Ok(offers);
                }
            }
            JobState::AwaitingChoice if keeps_images(&manifest) => offers.push(Offer::Restart),
            JobState::AwaitingChoice if manifest.question.is_some() => {
                offers.extend(manifest.question.map(Offer::Answer));
            }
            JobState::AwaitingChoice => {
                let lost = self.lost_in_mesh(&manifest).await?;
                offers.extend([Offer::Faceted { lost }, Offer::Rerun]);
            }
            JobState::Running | JobState::Completed | JobState::TimedOut => {}
        }
        if let Some(limit) = manifest.exceeded {
            offers.push(Offer::LongerLimit(limit));
        }
        if self.passed(&manifest).await? && self.scaled(&manifest).await? {
            offers.push(Offer::PrintableExport);
        }
        if self.can_thicken(&manifest).await? {
            offers.push(Offer::ThickenedRebuild {
                warning: THICKEN_WARNING,
            });
        }
        Ok(offers)
    }

    /// The job's scale as last judged, on the reconstructed object where a signal needed one.
    fn scale_of(manifest: &JobManifest) -> Option<ArtefactRef<CalibrationResult>> {
        let request = manifest.request.as_ref()?;
        request.judged_scale(&recovery::given(manifest))
    }

    /// Whether the job has no accepted scale.
    pub(crate) async fn is_uncalibrated(&self, manifest: &JobManifest) -> Result<bool, JobError> {
        let Some(calibration) = Self::scale_of(manifest) else {
            return Ok(true);
        };
        let result = self.read(manifest, calibration).await?;
        Ok(result.status() == CalibrationStatus::Uncalibrated)
    }

    /// Whether the job has a scale on which its signals agree, which every printable and exact export needs (`A-036`, `A-050`, `A-091`).
    async fn scaled(&self, manifest: &JobManifest) -> Result<bool, JobError> {
        let Some(calibration) = Self::scale_of(manifest) else {
            return Ok(false);
        };
        match self.read(manifest, calibration).await {
            // A lost result proves nothing until the stage has run again.
            Err(JobError::Store(StoreError::Missing(_) | StoreError::Corrupt(_))) => Ok(false),
            result => Ok(CalibrationResult::is_settled(&result?)),
        }
    }

    /// Whether the fourth stage committed a solid that passed its gate.
    async fn passed(&self, manifest: &JobManifest) -> Result<bool, JobError> {
        let record = manifest.stages.get(&StageKind::Solidification);
        let Some(StageOutput::Solidification(output)) = record.map(|record| &record.output) else {
            return Ok(false);
        };
        let verdict = self.verdict(manifest, output.verdict).await?;
        Ok(verdict.is_some_and(|verdict| verdict.passed() && verdict.solid == output.solid))
    }

    /// The verdict at `reference`, or `None` if it is lost, which proves nothing until the stage has run again.
    async fn verdict(
        &self,
        manifest: &JobManifest,
        reference: ArtefactRef<GateVerdict>,
    ) -> Result<Option<GateVerdict>, JobError> {
        match self.read(manifest, reference).await {
            Err(JobError::Store(StoreError::Missing(_) | StoreError::Corrupt(_))) => Ok(None),
            verdict => verdict.map(Some),
        }
    }

    async fn read<T: core_contracts::artefact::Schema>(
        &self,
        manifest: &JobManifest,
        reference: ArtefactRef<T>,
    ) -> Result<T, JobError> {
        read_artefact(&self.store, manifest, reference).await
    }

    // ---- Reclaiming

    /// The reclaim list (`A-164`).
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn reclaim_list(&self) -> Result<Inventory, StoreError> {
        self.store.inventory(self.host.locks(), &self.anchors).await
    }

    /// Deletes a job and what only it references. Every blob that it names goes with it, so `confirmed` states that the user has agreed.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn delete_job(&self, id: &JobId, confirmed: bool) -> Result<Deletion, StoreError> {
        if !confirmed {
            return Ok(Deletion::NeedsConfirmation(vec![id.clone()]));
        }
        let _lock = match self.host.locks() {
            Some(locks) => {
                let lock = locks.try_acquire(&job_lock(id)).await;
                let lock = lock.map_err(|error| failed(id, error))?;
                if lock.is_none() {
                    return Ok(Deletion::OwnedElsewhere);
                }
                lock
            }
            None => None,
        };
        self.store.delete_job(id).await?;
        self.collect().await?;
        Ok(Deletion::Done)
    }

    /// Deletes a cached weight, after a confirmation if a job that has not ended names it.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn delete_weight(
        &self,
        weight: &StoredWeight,
        confirmed: bool,
    ) -> Result<Deletion, StoreError> {
        let users = self.store.jobs_where(|manifest| {
            manifest.weights.contains(&weight.identifier) && manifest.state != JobState::Completed
        });
        let users = users.await?;
        if !confirmed && !users.is_empty() {
            return Ok(Deletion::NeedsConfirmation(users));
        }
        self.store.delete_weight(weight).await?;
        Ok(Deletion::Done)
    }

    /// Deletes one blob of the reclaim list, after a confirmation if a rejected manifest generation may name it.
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn delete_blob(&self, key: &Key, confirmed: bool) -> Result<Deletion, StoreError> {
        let list = self.reclaim_list().await?;
        if !list.unreferenced.iter().any(|(listed, _)| listed == key) {
            let users = self.store.jobs_where(|manifest| {
                let mut chunks = manifest
                    .artefacts
                    .values()
                    .flat_map(|record| &record.chunks);
                chunks.any(|chunk| Key::blob(*chunk) == *key)
            });
            return Ok(Deletion::NeedsConfirmation(users.await?));
        }
        if list.uncertain() && !confirmed {
            let rejected = list.jobs.into_iter().filter(|job| job.rejected);
            return Ok(Deletion::NeedsConfirmation(
                rejected.map(|job| job.job).collect(),
            ));
        }
        let removed = self.store.storage().remove(key).await;
        removed.map_err(|error| StoreError::Storage {
            item: key.to_string(),
            error,
        })?;
        Ok(Deletion::Done)
    }

    /// Removes what nothing references (`A-165`).
    ///
    /// # Errors
    /// Returns the store's refusal.
    pub async fn collect(&self) -> Result<Collection, StoreError> {
        self.store.collect(self.host.locks()).await
    }

    // ---- Delivery

    /// Delivers the finished export under `name`, with its sidecar under `sidecar`. No stage runs (`A-161`).
    ///
    /// # Errors
    /// Returns [`DeliveryError`], which names the file and the destination's error (`A-160`).
    pub async fn deliver(
        &self,
        owned: &OwnedJob,
        name: &str,
        sidecar: &str,
        destination: Destination<'_>,
    ) -> Result<Delivered, DeliveryError> {
        let manifest = owned.manifest();
        let missing = || DeliveryError::Store(StoreError::Missing("a finished export".to_owned()));
        let record = manifest.stages.get(&StageKind::Export);
        let Some(StageOutput::Export(output)) = record.map(|record| &record.output) else {
            return Err(missing());
        };
        let export: Export = match self.read(&manifest, output.export).await {
            Ok(export) => export,
            Err(JobError::Store(error)) => return Err(DeliveryError::Store(error)),
            Err(_) => return Err(missing()),
        };
        let parcel = |name, address| {
            let record = manifest.artefacts.get(&address).ok_or_else(missing)?;
            Ok::<_, DeliveryError>(Parcel { name, record })
        };
        let files = (parcel(sidecar, export.sidecar)?, parcel(name, export.file)?);
        self.store.deliver(files.0, files.1, destination).await
    }

    // ---- Running

    async fn advance(
        &self,
        owned: &OwnedJob,
        goal: Goal,
        remake: bool,
    ) -> Result<JobState, JobError> {
        if let Some(reason) = self.undispatchable(&owned.manifest()).await? {
            let failure = diagnostic(StageKind::Ingestion, reason, None);
            owned.ended.replace(Some(failure.clone()));
            let change = |manifest: &mut JobManifest| {
                manifest.state = JobState::Failed;
                manifest.diagnostic = Some(failure.clone());
            };
            owned.job.note(change).await?;
            return Ok(JobState::Failed);
        }
        loop {
            let manifest = owned.manifest();
            let lost = match self.lost(&manifest).await {
                Err(error @ StoreError::Storage { .. }) => {
                    let item = rejected_item(&error, Item::Artefact);
                    self.store_trouble(&owned.job, vec![Fault { item, error }])
                        .await?;
                    return Ok(owned.manifest().state);
                }
                lost => lost?,
            };
            let plan = recovery::plan(&manifest, &lost, goal);
            let Some(input) = plan.next else {
                self.finish(owned, &manifest).await?;
                return Ok(owned.manifest().state);
            };
            let mut items: Vec<_> = plan.lost.into_iter().collect();
            let unnamed = self
                .lost_weights(&manifest, &plan.stages, &mut items)
                .await?;
            let external = items.iter().any(|item| !matches!(item, Item::Artefact(_)));
            if external || (!remake && !items.is_empty()) {
                self.evict(&owned.job, items).await?;
                return Ok(owned.manifest().state);
            }
            if !unnamed.is_empty() {
                owned
                    .job
                    .note(|manifest| {
                        manifest.state = JobState::MissingWeights;
                        manifest.troubles = unnamed
                            .iter()
                            .map(|weight| (Item::Weight(weight.clone()), "not stored".to_owned()))
                            .collect();
                    })
                    .await?;
                return Ok(JobState::MissingWeights);
            }
            match self.attempt(owned, input).await? {
                Next::Again => {}
                Next::Stop => {
                    self.end_job(owned).await?;
                    return Ok(owned.manifest().state);
                }
            }
        }
    }

    /// Why no stage of the job may start: a hybrid without a marked region (`A-033`).
    async fn undispatchable(&self, manifest: &JobManifest) -> Result<Option<String>, JobError> {
        let Some(request) = &manifest.request else {
            return Ok(None);
        };
        if request.made() != JobMode::Hybrid {
            return Ok(None);
        }
        let marked = match request.choices {
            Some(choices) => match self.read(manifest, choices).await {
                // A lost input is asked for again before anything else.
                Err(JobError::Store(StoreError::Missing(_) | StoreError::Corrupt(_))) => true,
                choices => !choices?.regions.is_empty(),
            },
            None => false,
        };
        Ok((!marked).then(|| NO_REGION.to_owned()))
    }

    /// Marks a job completed again once everything that was lost is remade.
    async fn finish(&self, owned: &OwnedJob, manifest: &JobManifest) -> Result<(), JobError> {
        // What is lost of a completed job matters only once someone asks for it.
        let rest = recovery::plan(manifest, &BTreeSet::new(), Goal::Export);
        if rest.next.is_none() && manifest.state == JobState::Running {
            let change = |manifest: &mut JobManifest| manifest.state = JobState::Completed;
            owned.job.note(change).await?;
        }
        self.end_job(owned).await
    }

    /// Collects what an ended job no longer references.
    async fn end_job(&self, owned: &OwnedJob) -> Result<(), JobError> {
        let state = owned.manifest().state;
        let ended = matches!(
            state,
            JobState::Completed
                | JobState::Failed
                | JobState::Cancelled
                | JobState::TimedOut
                | JobState::Halted
        );
        if ended {
            // The job's own outcome stands whatever becomes of the collection, which the next opening of the store repeats.
            drop(self.collect().await);
        }
        Ok(())
    }

    async fn lost(&self, manifest: &JobManifest) -> Result<BTreeSet<ContentAddress>, StoreError> {
        let mut lost = BTreeSet::new();
        for (address, record) in &manifest.artefacts {
            if !self.store.has_payload(record).await? {
                lost.insert(*address);
            }
        }
        Ok(lost)
    }

    /// Adds each lost weight that a stage still needs and the manifest names, and returns those that it does not name.
    async fn lost_weights(
        &self,
        manifest: &JobManifest,
        stages: &BTreeSet<StageKind>,
        items: &mut Vec<Item>,
    ) -> Result<Vec<String>, StoreError> {
        let mut unnamed = Vec::new();
        for stage in stages {
            let Some((_, _, weights)) = recovery::setup_of(manifest, *stage) else {
                continue;
            };
            for weight in weights {
                let stored = match self.anchor(&weight) {
                    Some(anchor) => self.store.has_weight(anchor).await?,
                    None => false,
                };
                if stored {
                    continue;
                }
                if manifest.weights.contains(&weight) {
                    items.push(Item::Weight(weight));
                } else {
                    unnamed.push(weight);
                }
            }
        }
        Ok(unnamed)
    }

    fn anchor(&self, identifier: &str) -> Option<&WeightAnchor> {
        let mut anchors = self.anchors.iter();
        anchors.find(|anchor| anchor.identifier == identifier)
    }

    async fn attempt(&self, owned: &OwnedJob, input: StageInput) -> Result<Next, JobError> {
        let manifest = owned.manifest();
        let stage = input.kind();
        let Some((mut configuration, component, weights)) = recovery::setup_of(&manifest, stage)
        else {
            return Ok(Next::Stop);
        };
        let exact = is_exact(&input);
        if let StageInput::Export(ExportInput::Solid(input)) = &input {
            match owned.job.check_exportable(input).await {
                Err(JobError::NotExportable(reason)) => {
                    let failure = diagnostic(stage, reason, None);
                    owned.ended.replace(Some(failure));
                    return Ok(Next::Stop);
                }
                checked => checked?,
            }
        }
        if stage == StageKind::Export && !self.scaled(&manifest).await? {
            // A signal that only the object can settle is judged by the fourth stage, which an exact export skips otherwise.
            let signalled = manifest.request.as_ref().is_some_and(|request| {
                !request.signals.is_empty() || !request.object_signals.is_empty()
            });
            if exact
                && signalled
                && !recovery::given(&manifest).contains_key(&StageKind::Solidification)
            {
                let solid = Goal::View(StageKind::Solidification);
                let state = Box::pin(self.advance(owned, solid, false)).await?;
                let judged = recovery::given(&owned.manifest());
                if state == JobState::Running && judged.contains_key(&StageKind::Solidification) {
                    return Ok(Next::Again);
                }
                return Ok(Next::Stop);
            }
            let reason = "the job has no settled scale, so nothing can be exported in millimetres";
            let failure = diagnostic(stage, reason.to_owned(), None);
            owned.ended.replace(Some(failure));
            return Ok(Next::Stop);
        }
        let heavy = stage.is_heavy();
        if heavy && self.host.isolation() == Isolation::Thread {
            // Memory that earlier stages retained cannot be had back, so the stage plans for less (`A-006`).
            configuration = configuration.step_down_memory().unwrap_or(configuration);
        }
        if let (true, Some(gate)) = (
            heavy && configuration.backend != recovery::CPU,
            &self.stage_gate,
        ) {
            let backend = gate.choose(
                &configuration.backend,
                stage,
                component.as_deref(),
                &weights,
            );
            configuration = match backend.await {
                own if own == recovery::CPU => recovery::cpu(),
                backend => Configuration {
                    backend,
                    ..configuration
                },
            };
        }
        let declaration = self.stages.declare(&input, &configuration);
        let contract = self.stages.contract(stage);
        let admitted = owned.job.admit(stage, contract, &declaration, &input).await;
        if let Err(JobError::Store(error)) = admitted {
            let item = rejected_item(&error, |chunk| owner_of(&manifest, chunk));
            self.store_trouble(&owned.job, vec![Fault { item, error }])
                .await?;
            return Ok(Next::Stop);
        }
        admitted?;
        let exhausted = Exhausted {
            stage,
            configuration: configuration.clone(),
            component: component.clone(),
            peak: declaration.peak.clone(),
        };
        let budget = self.budget.get().saturating_sub(self.host.unreclaimed());
        if heavy && declaration.peak.bytes > budget {
            return self.exhaust(owned, exhausted).await;
        }

        let step = if exact {
            StepKind::ExactExport
        } else {
            StepKind::Stage
        };
        let reserved = self.store.storage().reserve(record_size(&manifest)).await;
        let begun = match reserved {
            Err(error) => Err(JobError::Store(StoreError::Storage {
                item: "the job's state record".to_owned(),
                error,
            })),
            Ok(()) => {
                let begun = owned
                    .job
                    .begin_with(stage, step, &configuration, component.clone());
                begun.await
            }
        };
        let token = match begun {
            Err(JobError::Store(
                error @ (StoreError::Storage { .. } | StoreError::Manifest(_)),
            )) => {
                let item = Item::Record;
                self.refuse(owned, stage, step, vec![Fault { item, error }])
                    .await?;
                return Ok(Next::Stop);
            }
            begun => begun?,
        };
        let limit = match declaration.progress {
            _ if exact => TimeLimit::ExactExport,
            Progress::WorkUnits { .. } => TimeLimit::Heartbeat,
            Progress::Deadline => TimeLimit::StageDeadline,
        };
        let area = AreaId::attempt(&manifest.job, token);
        let area_lock = self.lock_area(&area).await?;
        let weights = weights.iter().filter_map(|weight| self.anchor(weight));
        let attempt = Attempt {
            job: &owned.job,
            limit,
            assignment: Assignment {
                job: manifest.job.clone(),
                token,
                area: area.clone(),
                isolation: if heavy || exact {
                    self.host.isolation()
                } else {
                    // A printable export holds a bounded buffer, so it only has to leave the watchdog's thread (`A-111`).
                    Isolation::Thread
                },
                configuration,
                component,
                weights: weights.cloned().collect(),
                budget,
                artefacts: manifest.artefacts.clone(),
                work: Work::Stage(Box::new(input.clone())),
            },
        };
        let mut attempt = attempt;
        let configuration_before = attempt.assignment.configuration.clone();
        let mut ended = self.supervise(&attempt).await?;
        if matches!(ended, Ended::DeviceHung) {
            // Row 8: the same attempt goes on without the device, under the tiers of `A-073`. The CPU makes no submission, so this happens once.
            let cpu = recovery::cpu();
            ended = match owned.job.mark_configuration(&cpu).await {
                Ok(()) => {
                    attempt.assignment.configuration = cpu;
                    attempt.assignment.budget =
                        self.budget.get().saturating_sub(self.host.unreclaimed());
                    self.supervise(&attempt).await?
                }
                Err(error) => match storage_end(error)? {
                    Some(ended) => ended,
                    None => Ended::Died,
                },
            };
        }
        // After a context loss the worker may have gone on with another backend, which only the marker names.
        let ran_with = owned.manifest().marker.map(|marker| Configuration {
            memory_tier: marker.memory_tier,
            quality_tier: marker.quality_tier,
            backend: marker.backend,
        });
        let ran_with = ran_with.unwrap_or(configuration_before);
        let exhausted = Exhausted {
            peak: self.stages.declare(&input, &ran_with).peak,
            configuration: ran_with,
            ..exhausted
        };
        // Scratch files go before the attempt is marked, and the claims after it, once the manifest names what it keeps.
        // What the host refuses to clear stays in the area, which no attempt reads and a later collection removes.
        drop(self.clear(&area, false).await);
        drop(self.store.storage().reserve(0).await);
        let next = self.settle(owned, token, input, exhausted, ended).await?;
        drop(self.leave_area(&area).await);
        drop(area_lock);
        Ok(next)
    }

    /// Turns the end of an attempt into the job's next state.
    async fn settle(
        &self,
        owned: &OwnedJob,
        token: FencingToken,
        input: StageInput,
        exhausted: Exhausted,
        ended: Ended,
    ) -> Result<Next, JobError> {
        let stage = input.kind();
        // A batch with a kept image is not finished, and what the stage made of the others is made again after the restart.
        let over = matches!(
            ended,
            Ended::Finished {
                cancelled: false,
                ..
            } | Ended::Failed(StageError::Diagnosed(_))
        );
        if stage == StageKind::Ingestion && over && keeps_images(&owned.manifest()) {
            return self.await_restart(owned).await;
        }
        let step = owned.manifest().marker.map(|marker| marker.step_kind);
        let step = step.unwrap_or(StepKind::Stage);
        let row = |end| recovery::row(end, stage, step);
        let running = |stage: StageKind| {
            if stage == StageKind::Export {
                Next::Stop
            } else {
                Next::Again
            }
        };
        match ended {
            Ended::Finished {
                payloads,
                output,
                cancelled,
            } => {
                match self
                    .adopt(owned, token, input, payloads, *output, cancelled)
                    .await?
                {
                    Some(fault) => {
                        self.refuse(owned, stage, step, vec![fault]).await?;
                        Ok(Next::Stop)
                    }
                    None if cancelled => Ok(Next::Stop),
                    None => Ok(running(stage)),
                }
            }
            Ended::Storage(faults) => {
                self.refuse(owned, stage, step, faults).await?;
                Ok(Next::Stop)
            }
            Ended::TimedOut(limit) => {
                let step = recovery::row(End::TimedOut, stage, step);
                self.apply(owned, step, Some(timed_out(owned, stage, limit)))
                    .await?;
                let change = |manifest: &mut JobManifest| manifest.exceeded = Some(limit);
                owned.job.note(change).await?;
                Ok(Next::Stop)
            }
            Ended::Cancelled | Ended::Failed(StageError::Cancelled) => {
                self.apply(owned, row(End::Cancelled), None).await?;
                Ok(Next::Stop)
            }
            Ended::Failed(StageError::AllocationFailed { requested }) => {
                match row(End::AllocationFailed) {
                    Row::Exhausted => self.exhaust(owned, exhausted).await,
                    other => {
                        let reason = StageError::AllocationFailed { requested }.to_string();
                        let failure = self.named(owned, stage, reason);
                        self.apply(owned, other, Some(failure)).await?;
                        Ok(Next::Stop)
                    }
                }
            }
            Ended::Failed(StageError::Diagnosed(diagnosed)) => {
                self.apply(owned, row(End::Diagnosed), Some(diagnosed))
                    .await?;
                Ok(Next::Stop)
            }
            Ended::Failed(StageError::Question(question, asked)) => {
                self.apply(owned, row(End::Diagnosed), Some(asked)).await?;
                let change = |manifest: &mut JobManifest| {
                    manifest.state = JobState::AwaitingChoice;
                    manifest.question = Some(question);
                };
                owned.job.note(change).await?;
                Ok(Next::Stop)
            }
            Ended::Failed(StageError::NoExactFile(reason)) if step == StepKind::ExactExport => {
                // Row 5 waits for the user, who has nothing to decide here: no exact file can be had (`A-147`).
                let reason = format!("the STEP file is left out: {reason}");
                let notice = diagnostic(stage, reason, None);
                owned.ended.replace(Some(notice.clone()));
                let change = |manifest: &mut JobManifest| {
                    manifest.active = None;
                    manifest.marker = None;
                    manifest.omitted = Some(notice.clone());
                    if let Some(request) = &mut manifest.request {
                        request.format = ExportFormat::ThreeMf;
                    }
                };
                owned.job.note(change).await?;
                Ok(Next::Again)
            }
            Ended::Failed(error) => {
                let failure = self.named(owned, stage, error.to_string());
                self.apply(owned, row(End::Diagnosed), Some(failure))
                    .await?;
                Ok(Next::Stop)
            }
            // Only the CPU runs a stage a second time, and it submits nothing, so a device cannot hang twice.
            Ended::Died | Ended::DeviceHung => match row(End::WorkerDied) {
                Row::Exhausted => self.exhaust(owned, exhausted).await,
                other => {
                    let failure = self.named(owned, stage, "the worker died".to_owned());
                    self.apply(owned, other, Some(failure)).await?;
                    Ok(Next::Stop)
                }
            },
        }
    }

    /// Leaves the job waiting for a restart of the application, with the images that wait for it named (`A-114`).
    async fn await_restart(&self, owned: &OwnedJob) -> Result<Next, JobError> {
        let manifest = owned.manifest();
        let kept = manifest.images.iter();
        let kept = kept.filter(|(_, fault)| **fault == ImageFault::Kept);
        let names: Vec<_> = kept.map(|(image, _)| image.to_string()).collect();
        let reason = "the host has no memory left for an image that fits the budget, since another image's decoder failed before it: restart the application, and the image is decoded";
        let failure = diagnostic(
            StageKind::Ingestion,
            reason.to_owned(),
            Some(names.join(" ")),
        );
        owned.ended.replace(Some(failure.clone()));
        let change = |manifest: &mut JobManifest| {
            manifest.active = None;
            manifest.marker = None;
            manifest.state = JobState::AwaitingChoice;
            manifest.diagnostic = Some(failure.clone());
        };
        owned.job.note(change).await?;
        Ok(Next::Stop)
    }

    /// A diagnostic that names the last attempted step of the marker.
    fn named(&self, owned: &OwnedJob, stage: StageKind, reason: String) -> Diagnostic {
        let marker = owned.manifest().marker;
        diagnostic(stage, reason, marker.and_then(|marker| marker.last_step))
    }

    /// Ends an attempt whose work or record the store did not take. A manifest that is too large is neither lost nor refused by the host, so it fails the attempt and names itself (row 5).
    async fn refuse(
        &self,
        owned: &OwnedJob,
        stage: StageKind,
        step: StepKind,
        faults: Vec<Fault>,
    ) -> Result<(), JobError> {
        let unfit = faults.iter().find_map(|fault| match &fault.error {
            StoreError::Manifest(reason) => Some(format!("{}: {reason}", Item::Record)),
            _ => None,
        });
        let Some(reason) = unfit else {
            return self.store_trouble(&owned.job, faults).await;
        };
        let failure = self.named(owned, stage, reason);
        let row = recovery::row(End::Diagnosed, stage, step);
        self.apply(owned, row, Some(failure)).await
    }

    /// Commits a finished stage with its token retired in one update, and returns the fault if the message names output that the store does not hold as claimed (`A-052`).
    async fn adopt(
        &self,
        owned: &OwnedJob,
        token: FencingToken,
        input: StageInput,
        payloads: Vec<StoredPayload>,
        output: StageOutput,
        cancelled: bool,
    ) -> Result<Option<Fault>, JobError> {
        let stage = input.kind();
        let mut known = owned.manifest().artefacts;
        for payload in &payloads {
            known.insert(payload.address, payload.record.clone());
        }
        let resolved = match output.kind() == stage {
            true => owned.job.resolve(&known, &output).await,
            false => Err(JobError::NotAnArtefact {
                address: ContentAddress::from_digest([0; 32]),
                reason: format!("output of {} where {stage} ran", output.kind()),
            }),
        };
        let reply = Reply {
            token,
            stage,
            outputs: output.artefacts().iter().map(|item| item.address).collect(),
            payloads,
            record: Some(StageRecord { input, output }),
        };
        let accepted = match resolved {
            Ok(()) => {
                let accepted = owned.job.accept_with(reply, |manifest| {
                    if manifest
                        .spent
                        .as_ref()
                        .is_some_and(|spent| spent.stage == stage)
                    {
                        manifest.spent = None;
                    }
                    manifest.diagnostic = None;
                    manifest.exceeded = None;
                    if cancelled {
                        manifest.state = JobState::Cancelled;
                    }
                });
                accepted.await
            }
            Err(error) => Err(error),
        };
        match accepted {
            Ok(()) => Ok(None),
            Err(JobError::Store(error)) => Ok(Some(Fault {
                item: rejected_item(&error, Item::Artefact),
                error,
            })),
            Err(JobError::NotAnArtefact { address, reason }) => Ok(Some(Fault {
                item: Item::Artefact(address),
                error: StoreError::Missing(reason),
            })),
            Err(error) => Err(error),
        }
    }

    /// Applies a row that ends the attempt without output.
    async fn apply(
        &self,
        owned: &OwnedJob,
        row: Row,
        failure: Option<Diagnostic>,
    ) -> Result<(), JobError> {
        owned.ended.replace(failure.clone());
        let before = owned.manifest();
        let marker = before.marker.clone();
        let exhausted = match (&marker, row) {
            (Some(marker), Row::Exhausted) => Some(Exhausted {
                stage: marker.stage,
                configuration: Configuration {
                    memory_tier: marker.memory_tier,
                    quality_tier: marker.quality_tier,
                    backend: marker.backend.clone(),
                },
                component: marker.component.clone(),
                peak: self.peak_of(&before, marker.stage),
            }),
            _ => None,
        };
        let last = marker.as_ref().and_then(|marker| marker.last_step.clone());
        let stage = marker.as_ref().map(|marker| marker.stage);
        let died =
            stage.map(|stage| diagnostic(stage, "the process died".to_owned(), last.clone()));
        owned
            .job
            .note(|manifest| {
                manifest.active = None;
                manifest.marker = None;
                manifest.diagnostic.clone_from(&failure);
                match row {
                    Row::Succeeds | Row::Storage | Row::ExportEnds => {}
                    Row::Diagnosed | Row::CompileEnds => manifest.state = JobState::Failed,
                    Row::Cancelled => manifest.state = JobState::Cancelled,
                    Row::TimedOut => manifest.state = JobState::TimedOut,
                    Row::ExactExportEnds => {
                        manifest.state = JobState::AwaitingChoice;
                        manifest.diagnostic = failure.clone().or_else(|| died.clone());
                    }
                    Row::DiedInCompile => {
                        manifest.state = JobState::Failed;
                        manifest.diagnostic.clone_from(&died);
                    }
                    Row::DiedInDecode => {
                        if let Some(image) = last.as_ref().and_then(|image| image.parse().ok()) {
                            let fault = match manifest.images.get(&image) {
                                None => ImageFault::RetryAtMinimum,
                                Some(_) => ImageFault::Rejected(
                                    "its decoder ended the process twice".to_owned(),
                                ),
                            };
                            manifest.images.insert(image, fault);
                        }
                    }
                    Row::Exhausted => {
                        if let Some(exhausted) = exhausted.clone() {
                            recovery::step_down(manifest, exhausted);
                        }
                    }
                }
            })
            .await
    }

    fn peak_of(&self, manifest: &JobManifest, stage: StageKind) -> PeakEstimate {
        let given = manifest.stages.iter();
        let given = given
            .map(|(stage, record)| (*stage, record.output.clone()))
            .collect();
        let input = manifest
            .request
            .as_ref()
            .and_then(|request| request.input_of(stage, &given));
        let marker = manifest.marker.as_ref();
        match (input, marker) {
            (Some(input), Some(marker)) => {
                let configuration = Configuration {
                    memory_tier: marker.memory_tier,
                    quality_tier: marker.quality_tier,
                    backend: marker.backend.clone(),
                };
                self.stages.declare(&input, &configuration).peak
            }
            _ => PeakEstimate {
                bytes: 0,
                derivation: "the stage's input is not known".to_owned(),
            },
        }
    }

    async fn exhaust(&self, owned: &OwnedJob, exhausted: Exhausted) -> Result<Next, JobError> {
        let change = |manifest: &mut JobManifest| {
            manifest.active = None;
            manifest.marker = None;
            recovery::step_down(manifest, exhausted.clone());
        };
        owned.job.note(change).await?;
        Ok(if owned.manifest().state == JobState::Halted {
            Next::Stop
        } else {
            Next::Again
        })
    }

    // ---- Supervision

    /// Runs an attempt in its boundary and returns once the boundary has ended or is retired.
    async fn supervise(&self, attempt: &Attempt<'_>) -> Result<Ended, JobError> {
        let stage = attempt.stage();
        let boundary = match self.host.launch(&attempt.assignment).await {
            Ok(boundary) => boundary,
            Err(reason) => {
                return Ok(Ended::Failed(StageError::Diagnosed(diagnostic(
                    stage, reason, None,
                ))));
            }
        };
        let ended = self.watch(attempt, boundary).await;
        let _: Ending = self.host.end(boundary).await;
        let ended = ended?;
        // A complete commit that was on its way when the stage was stopped is adopted before the stage is marked (`A-052`).
        if matches!(ended, Ended::TimedOut(_) | Ended::Cancelled) {
            for message in self.host.late(boundary) {
                if let Message::Finished { payloads, output } = message {
                    return Ok(self.late_commit(attempt, payloads, output, ended).await);
                }
            }
        }
        Ok(ended)
    }

    async fn late_commit(
        &self,
        attempt: &Attempt<'_>,
        payloads: Vec<StoredPayload>,
        output: Box<StageOutput>,
        ended: Ended,
    ) -> Ended {
        let mut known = attempt.assignment.artefacts.clone();
        for payload in &payloads {
            known.insert(payload.address, payload.record.clone());
        }
        let right = output.kind() == attempt.stage();
        if !right || attempt.job.resolve(&known, output.as_ref()).await.is_err() {
            return ended;
        }
        for payload in &payloads {
            if self.store.read(&payload.record).await.is_err() {
                return ended;
            }
        }
        Ended::Finished {
            payloads,
            output,
            cancelled: matches!(ended, Ended::Cancelled),
        }
    }

    async fn watch(&self, attempt: &Attempt<'_>, boundary: BoundaryId) -> Result<Ended, JobError> {
        let limits = self.limits.get();
        let mut watchdog = Watchdog::new(&limits, attempt.limit);
        let mut on_cpu = attempt.assignment.configuration.backend == recovery::CPU;
        let mut submitted = false;
        loop {
            match self.host.event().await {
                Event::Tick(elapsed) => {
                    if watchdog.tick(elapsed) {
                        if submitted && !on_cpu {
                            return Ok(Ended::DeviceHung);
                        }
                        return Ok(Ended::TimedOut(watchdog.limit()));
                    }
                }
                Event::Cancel => return Ok(Ended::Cancelled),
                Event::Exited(ended) if ended == boundary => return Ok(Ended::Died),
                Event::Message(sender, Message::Submission(active)) if sender == boundary => {
                    submitted = active;
                }
                Event::Message(sender, message) if sender == boundary => {
                    if let Message::Continue(configuration) = &message {
                        on_cpu = configuration.backend == recovery::CPU;
                    }
                    let ended = self
                        .hear(attempt, boundary, &mut watchdog, on_cpu, message)
                        .await?;
                    if let Some(ended) = ended {
                        return Ok(ended);
                    }
                }
                // Whatever else arrives comes from a boundary that is over (`A-035`).
                Event::Exited(_) | Event::Message(..) => {}
            }
        }
    }

    async fn hear(
        &self,
        attempt: &Attempt<'_>,
        boundary: BoundaryId,
        watchdog: &mut Watchdog,
        on_cpu: bool,
        message: Message,
    ) -> Result<Option<Ended>, JobError> {
        let marked = match message {
            Message::Progress(units) => {
                attempt.job.work_units.set(units);
                watchdog.progress(units);
                return Ok(None);
            }
            Message::Step { kind, name } => attempt.job.mark(kind, name.as_deref()).await,
            Message::Continue(configuration) => {
                attempt.job.mark_configuration(&configuration).await
            }
            Message::Reacquire => match attempt.job.spend_reacquisition().await {
                Ok(false) => {
                    self.host.answer(boundary, Answer::Spent);
                    return Ok(None);
                }
                spent => spent.map(|_| ()),
            },
            Message::Decode(image) => {
                return self.decode(attempt, boundary, image).await;
            }
            Message::Decoded { .. } | Message::Submission(_) => return Ok(None),
            Message::Finished { payloads, output } => {
                return Ok(Some(Ended::Finished {
                    payloads,
                    output,
                    cancelled: false,
                }));
            }
            Message::Failed { error, faults } => {
                let storage = matches!(error, StageError::Store(_)) && !faults.is_empty();
                return Ok(Some(if storage {
                    Ended::Storage(faults)
                } else if matches!(error, StageError::Device(_)) && !on_cpu {
                    // Row 8: the worker ends, and the attempt goes on without the device.
                    Ended::DeviceHung
                } else {
                    Ended::Failed(error)
                }));
            }
        };
        match marked {
            Ok(()) => {
                self.host.answer(boundary, Answer::Proceed);
                Ok(None)
            }
            Err(JobError::Store(error)) => Ok(Some(Ended::Storage(vec![Fault {
                item: Item::Record,
                error,
            }]))),
            Err(error) => Err(error),
        }
    }

    /// Decodes one image in a boundary of its own and answers the stage (row 14). Returns how the attempt ended if it did so meanwhile.
    async fn decode(
        &self,
        attempt: &Attempt<'_>,
        stage: BoundaryId,
        image: ContentAddress,
    ) -> Result<Option<Ended>, JobError> {
        let manifest = attempt.job.manifest();
        let fault = manifest.images.get(&image);
        if let Some(ImageFault::Rejected(reason)) = fault {
            let rejected = Answer::Decoded(Err(reason.clone()));
            self.host.answer(stage, rejected);
            return Ok(None);
        }
        let mut assignment = attempt.assignment.clone();
        assignment.work = Work::Decode(image);
        assignment.isolation = self.host.decoder_isolation();
        // A decoder that was retired since the stage began still holds its memory.
        assignment.budget = self.budget.get().saturating_sub(self.host.unreclaimed());
        if fault == Some(&ImageFault::RetryAtMinimum) {
            assignment.configuration.memory_tier = MemoryTier::Minimum;
        }
        let name = image.to_string();
        if let Err(error) = attempt.job.mark(StepKind::ImageDecode, Some(&name)).await {
            return storage_end(error);
        }
        let (decoded, ended) = match self.host.launch(&assignment).await {
            Err(reason) => (Err(DecodeFault::Other(reason)), None),
            Ok(decoder) => {
                let watched = self.watch_decoder(stage, decoder).await;
                let _: Ending = self.host.end(decoder).await;
                watched
            }
        };
        let decoded = match (decoded, &ended) {
            (Err(fault), None) => {
                let held = matches!(fault, DecodeFault::Memory(requested) if requested <= self.budget.get());
                let kept = held && self.decoder_faulted.get();
                if !matches!(fault, DecodeFault::Diagnosed(_)) {
                    self.decoder_faulted.set(true);
                }
                let reason = fault.to_string();
                let fault = if kept {
                    ImageFault::Kept
                } else {
                    ImageFault::Rejected(reason.clone())
                };
                let change = |manifest: &mut JobManifest| {
                    manifest.images.insert(image, fault);
                    if let Some(marker) = &mut manifest.marker {
                        marker.step_kind = StepKind::Stage;
                        marker.last_step = None;
                    }
                };
                if let Err(error) = attempt.job.commit(change).await {
                    return storage_end(error);
                }
                Err(reason)
            }
            (decoded, _) => {
                let change = |manifest: &mut JobManifest| {
                    if decoded.is_ok() && manifest.images.get(&image) == Some(&ImageFault::Kept) {
                        manifest.images.remove(&image);
                    }
                    if let Some(marker) = &mut manifest.marker {
                        marker.step_kind = StepKind::Stage;
                        marker.last_step = None;
                    }
                };
                if let Err(error) = attempt.job.commit(change).await {
                    return storage_end(error);
                }
                decoded.map_err(|fault| fault.to_string())
            }
        };
        if ended.is_none() {
            self.host.answer(stage, Answer::Decoded(decoded));
        }
        Ok(ended)
    }

    #[allow(clippy::type_complexity)]
    async fn watch_decoder(
        &self,
        stage: BoundaryId,
        decoder: BoundaryId,
    ) -> (
        Result<(ContentAddress, Vec<StoredPayload>), DecodeFault>,
        Option<Ended>,
    ) {
        let limits = self.limits.get();
        let mut watchdog = Watchdog::new(&limits, TimeLimit::Heartbeat);
        let refused = |reason: &str| Err(DecodeFault::Other(reason.to_owned()));
        loop {
            match self.host.event().await {
                Event::Tick(elapsed) if watchdog.tick(elapsed) => {
                    return (refused("its decoder did not finish in time"), None);
                }
                Event::Cancel => return (refused("cancelled"), Some(Ended::Cancelled)),
                Event::Exited(ended) if ended == decoder => {
                    return (refused("its decoder died"), None);
                }
                Event::Exited(ended) if ended == stage => {
                    return (refused("its stage died"), Some(Ended::Died));
                }
                Event::Message(sender, message) if sender == decoder => match message {
                    Message::Decoded { payloads, image } => return (Ok((image, payloads)), None),
                    Message::Failed { error, faults } => {
                        let storage = matches!(error, StageError::Store(_)) && !faults.is_empty();
                        let ended = storage.then_some(Ended::Storage(faults));
                        let fault = match error {
                            StageError::AllocationFailed { requested } => {
                                DecodeFault::Memory(requested)
                            }
                            StageError::Diagnosed(found) => DecodeFault::Diagnosed(found.reason),
                            error => DecodeFault::Other(error.to_string()),
                        };
                        return (Err(fault), ended);
                    }
                    Message::Progress(units) => watchdog.progress(units),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    // ---- Storage states

    /// Sets the state that a refusal calls for, and ends any attempt in the same update (row 7).
    async fn store_trouble(&self, job: &Job, faults: Vec<Fault>) -> Result<(), JobError> {
        let refused: Vec<_> = faults
            .iter()
            .filter_map(|fault| match &fault.error {
                StoreError::Storage { error, .. } => Some((fault.item.clone(), error.clone())),
                _ => None,
            })
            .collect();
        if !refused.is_empty() {
            return self.trouble(job, refused).await;
        }
        let manifest = job.manifest();
        let lost = match self.lost(&manifest).await {
            Err(StoreError::Storage { error, .. }) => {
                return self.trouble(job, vec![(Item::Record, error)]).await;
            }
            lost => lost?,
        };
        let goal = Goal::Export;
        let mut items: Vec<_> = recovery::plan(&manifest, &lost, goal)
            .lost
            .into_iter()
            .collect();
        for fault in faults {
            let item = match fault.item {
                Item::Artefact(address) | Item::Input(address) => owner_of(&manifest, address),
                item => item,
            };
            if !items.contains(&item) {
                items.push(item);
            }
        }
        self.evict(job, items).await
    }

    async fn evict(&self, job: &Job, items: Vec<Item>) -> Result<(), JobError> {
        let reason = "missing or unreadable";
        job.note(|manifest| {
            manifest.active = None;
            manifest.marker = None;
            manifest.state = JobState::ArtefactEvicted;
            manifest.troubles = items
                .iter()
                .map(|item| (item.clone(), reason.to_owned()))
                .collect();
        })
        .await
    }

    async fn trouble(&self, job: &Job, faults: Vec<(Item, StorageError)>) -> Result<(), JobError> {
        let exhausted = faults
            .iter()
            .find(|(_, error)| *error == StorageError::Exhausted);
        let state = match exhausted.or(faults.first()) {
            Some((_, error)) => state_of(error),
            None => return Ok(()),
        };
        // The state record takes the capacity that was held back for it.
        drop(self.store.storage().reserve(0).await);
        job.note(|manifest| {
            if manifest.state != state {
                manifest.troubles.clear();
            }
            manifest.active = None;
            manifest.marker = None;
            manifest.state = state;
            for (item, error) in &faults {
                let trouble = (item.clone(), error.to_string());
                if !manifest.troubles.contains(&trouble) {
                    manifest.troubles.push(trouble);
                }
            }
        })
        .await
    }

    /// Turns the host's refusal of a manifest into the job's state, and passes the error on.
    pub(crate) async fn or_trouble<T>(
        &self,
        owned: &OwnedJob,
        result: Result<T, JobError>,
    ) -> Result<T, JobError> {
        if let Err(JobError::Store(StoreError::Storage { error, .. })) = &result {
            self.trouble(&owned.job, vec![(Item::Record, error.clone())])
                .await?;
        }
        result
    }

    // ---- Areas

    /// A new area of this instance, which no other instance uses since every one has its own name.
    pub(crate) fn new_area(&self, purpose: &str) -> Result<AreaId, JobError> {
        let number = self.intakes.get() + 1;
        self.intakes.set(number);
        let name = format!("{purpose}-{}-{number}", self.host.instance());
        let area = AreaId::try_from(name.clone());
        area.map_err(|error| JobError::Store(StoreError::Manifest(format!("{name}: {error}"))))
    }

    pub(crate) async fn lock_area(
        &self,
        area: &AreaId,
    ) -> Result<Option<Box<dyn LockGuard>>, JobError> {
        match self.host.locks() {
            None => Ok(None),
            Some(locks) => {
                let lock = locks.try_acquire(&area.lock()).await;
                lock.map_err(|error| host_error(area, error))
            }
        }
    }

    pub(crate) async fn open_area(&self, area: &AreaId) -> Result<ArtefactStore, StoreError> {
        open_store(self.host.as_ref(), area, self.chunk_max).await
    }

    async fn clear(&self, area: &AreaId, claims: bool) -> Result<(), JobError> {
        let cleared = self.store.storage().clear(area, claims).await;
        cleared.map_err(|error| host_error(area, error.to_string()))
    }

    /// Gives up an area whose work is over.
    pub(crate) async fn leave_area(&self, area: &AreaId) -> Result<(), JobError> {
        self.clear(area, true).await
    }
}

/// What became of a deletion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deletion {
    /// The item is gone.
    Done,
    /// These jobs reference the item, or may do so, and the user has not confirmed.
    NeedsConfirmation(Vec<JobId>),
    /// Another live instance owns the job (`A-113`).
    OwnedElsewhere,
}

impl Attempt<'_> {
    fn stage(&self) -> StageKind {
        match &self.assignment.work {
            Work::Stage(input) => input.kind(),
            Work::Decode(_) => StageKind::Ingestion,
        }
    }
}

async fn open_store(
    host: &dyn Host,
    area: &AreaId,
    chunk_max: usize,
) -> Result<ArtefactStore, StoreError> {
    let storage = host.storage().open(area).await;
    let storage = storage.map_err(|error| StoreError::Storage {
        item: area.to_string(),
        error,
    })?;
    ArtefactStore::open(storage, host.digest(), chunk_max).await
}

fn storage_end(error: JobError) -> Result<Option<Ended>, JobError> {
    match error {
        JobError::Store(error) => Ok(Some(Ended::Storage(vec![Fault {
            item: Item::Record,
            error,
        }]))),
        error => Err(error),
    }
}

fn failed(item: &impl ToString, reason: String) -> StoreError {
    StoreError::Storage {
        item: item.to_string(),
        error: StorageError::Failed(reason),
    }
}

fn host_error(item: &impl ToString, reason: String) -> JobError {
    JobError::Store(failed(item, reason))
}

/// The state that a refusal of the host calls for (`A-017`, `A-101`).
const fn state_of(error: &StorageError) -> JobState {
    match error {
        StorageError::Exhausted => JobState::StorageExhausted,
        _ => JobState::StorageError,
    }
}

/// The capacity that recording a state may take: the new manifest beside the old one, and the names of what was rejected.
fn record_size(manifest: &JobManifest) -> u64 {
    let size = encode(manifest).map_or(0, |bytes| bytes.len() as u64);
    2 * size + RECORD_MARGIN
}

/// The name of the lock on a job.
#[must_use]
pub fn job_lock(job: &JobId) -> String {
    format!("job-{job}")
}

/// The input or artefact that a chunk belongs to, or the chunk itself as an artefact that no manifest names.
fn owner_of(manifest: &JobManifest, chunk: ContentAddress) -> Item {
    let mut records = manifest.artefacts.iter();
    let owner =
        records.find(|(address, record)| **address == chunk || record.chunks.contains(&chunk));
    owner.map_or(Item::Artefact(chunk), |(address, _)| {
        recovery::item(manifest, *address)
    })
}

/// Whether an image of the job waits for a restart of the application.
fn keeps_images(manifest: &JobManifest) -> bool {
    let mut faults = manifest.images.values();
    faults.any(|fault| *fault == ImageFault::Kept)
}

fn is_exact(input: &StageInput) -> bool {
    matches!(input, StageInput::Export(input) if input.format() == ExportFormat::Step)
}

/// Whether the job's parametric part failed, so that an organic route could take its views (`A-048`).
fn can_hand_over(manifest: &JobManifest) -> bool {
    let parametric = manifest
        .request
        .as_ref()
        .is_some_and(|request| request.made() != JobMode::Organic);
    let calibrated = manifest.stages.contains_key(&StageKind::Calibration);
    parametric && calibrated && manifest.state == JobState::Failed && manifest.diagnostic.is_some()
}

const fn diagnostic(stage: StageKind, reason: String, subject: Option<String>) -> Diagnostic {
    Diagnostic {
        stage,
        reason,
        subject,
    }
}

fn timed_out(owned: &OwnedJob, stage: StageKind, limit: TimeLimit) -> Diagnostic {
    let reason = match limit {
        TimeLimit::Heartbeat => "it finished no work unit in time",
        TimeLimit::StageDeadline | TimeLimit::ExactExport => "it did not finish in time",
    };
    let marker = owned.manifest().marker;
    let last = marker.and_then(|marker| marker.last_step);
    diagnostic(stage, reason.to_owned(), last)
}
