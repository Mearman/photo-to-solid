//! What the orchestrator needs of its host: boundaries to run stages in, events, storage, and locks.

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use artefact_store::digest::Digest;
use artefact_store::lock::LockProvider;
use artefact_store::manifest::{ArtefactRecord, FencingToken, JobId};
use artefact_store::storage::{AreaId, StorageHost};
use artefact_store::store::{StoredPayload, WeightAnchor};
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::ladder::Configuration;
use core_contracts::names::StepKind;
use core_contracts::stage::{StageError, StageInput, StageOutput};
use serde::{Deserialize, Serialize};

use crate::worker::Fault;

/// How far a host can separate a stage from the orchestrator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Isolation {
    /// In a process or a browser worker, which the host can end at any moment and whose memory goes with it.
    Boundary,
    /// In a thread of the orchestrator's own process, which ends only when it returns (`A-006`).
    Thread,
}

/// What one boundary is started for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Work {
    /// One stage.
    Stage(Box<StageInput>),
    /// The decoding of one image.
    Decode(ContentAddress),
}

/// Names the work in a log, and an export with its format, since the exact one runs a kernel of its own.
impl fmt::Display for Work {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stage(input) => match &**input {
                StageInput::Export(export) => {
                    write!(formatter, "{} to {}", input.kind(), export.format())
                }
                _ => write!(formatter, "{}", input.kind()),
            },
            Self::Decode(_) => formatter.write_str("image-decoding"),
        }
    }
}

/// All that a boundary is told. It names data by address only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    /// The job.
    pub job: JobId,
    /// The attempt.
    pub token: FencingToken,
    /// The area of the store that the attempt writes to.
    pub area: AreaId,
    /// The work.
    pub work: Work,
    /// Where the work runs.
    pub isolation: Isolation,
    /// The tiers and the backend.
    pub configuration: Configuration,
    /// The component, where the job chose one for the stage.
    pub component: Option<String>,
    /// The weights that the component may read.
    pub weights: Vec<WeightAnchor>,
    /// The memory that the work may allocate, in bytes.
    pub budget: u64,
    /// Every payload that the job's manifest names.
    pub artefacts: BTreeMap<ContentAddress, ArtefactRecord>,
}

/// Says in a log what the boundary is started for and with.
impl fmt::Display for Assignment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Configuration {
            memory_tier,
            quality_tier,
            backend,
        } = &self.configuration;
        write!(
            formatter,
            "{} bytes for {} on {backend} with {} memory and {} quality",
            self.budget,
            self.work,
            memory_tier.name(),
            quality_tier.name()
        )?;
        match &self.component {
            Some(component) => write!(formatter, " by {component}"),
            None => Ok(()),
        }
    }
}

/// What a boundary tells the orchestrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    /// The number of work units finished so far.
    Progress(u64),
    /// The attempt is about to take this step, or is back at the stage's own work. It waits for an [`Answer`].
    Step {
        /// The kind of step.
        kind: StepKind,
        /// The step, such as a feature or an image digest.
        name: Option<String>,
    },
    /// The attempt submits work to a device, or has it back.
    Submission(bool),
    /// The attempt goes on with another backend or tier after a context loss (row 8). It waits for an [`Answer`].
    Continue(Configuration),
    /// The attempt lost its device and wants to get it back. It waits for an [`Answer`], which is [`Answer::Spent`] if the stage has had its single attempt (`A-020`).
    Reacquire,
    /// An image must be decoded in a boundary of its own. It waits for an [`Answer`].
    Decode(ContentAddress),
    /// A stage has published its whole output.
    Finished {
        /// Every payload that the attempt published.
        payloads: Vec<StoredPayload>,
        /// The output.
        output: Box<StageOutput>,
    },
    /// An image is decoded.
    Decoded {
        /// Every payload that the decoder published.
        payloads: Vec<StoredPayload>,
        /// The decoded image.
        image: ContentAddress,
    },
    /// The work ended without its output.
    Failed {
        /// Why.
        error: StageError,
        /// Each refusal of the store that the work met.
        faults: Vec<Fault>,
    },
}

/// What the orchestrator tells a boundary that waits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    /// The marker is stored.
    Proceed,
    /// The stage has spent its single attempt to get a lost device back.
    Spent,
    /// The attempt is over.
    Stop,
    /// The decoded image with the payloads that hold it, or the reason for which it is rejected.
    Decoded(Result<(ContentAddress, Vec<StoredPayload>), String>),
}

/// Names one boundary for as long as the orchestrator's process lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BoundaryId(pub u64);

/// What the host reports to the orchestrator, in the order in which it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A boundary sent a message.
    Message(BoundaryId, Message),
    /// A boundary ended by itself.
    Exited(BoundaryId),
    /// The watchdog's clock ticked. The number is the time in milliseconds since the last tick, without the time that the host knows the application to have been in the background (`A-112`).
    Tick(u64),
    /// The user asked to stop.
    Cancel,
}

/// How a boundary ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Its exit was observed or, where the host cannot observe one, its termination was issued.
    Ended,
    /// It cannot be ended and was retired (`A-021`). Its channel is closed, and what it holds counts in [`Host::unreclaimed`] until it returns.
    Retired,
}

/// One deployment host.
pub trait Host {
    /// Where heavy stages and exact exports run.
    fn isolation(&self) -> Isolation;

    /// Where images are decoded.
    fn decoder_isolation(&self) -> Isolation;

    /// The host's storage.
    fn storage(&self) -> &dyn StorageHost;

    /// The host's digest.
    fn digest(&self) -> Rc<dyn Digest>;

    /// The host's locks, or `None` if it has none that a dead owner releases (`A-113`).
    fn locks(&self) -> Option<&dyn LockProvider>;

    /// The area of this instance, whose lock the host holds for as long as the instance lives.
    fn instance(&self) -> &AreaId;

    /// Starts a boundary.
    fn launch<'a>(
        &'a self,
        assignment: &'a Assignment,
    ) -> LocalFuture<'a, Result<BoundaryId, String>>;

    /// Answers a boundary that waits. An answer to one that has ended is dropped.
    fn answer(&self, boundary: BoundaryId, answer: Answer);

    /// Waits for the next event.
    fn event(&self) -> LocalFuture<'_, Event>;

    /// Ends a boundary, waits for its end, and releases every handle on it. A boundary that has ended already only gives up its handles.
    fn end(&self, boundary: BoundaryId) -> LocalFuture<'_, Ending>;

    /// Takes what a boundary sent before it ended and [`Host::event`] has not returned yet.
    fn late(&self, boundary: BoundaryId) -> Vec<Message>;

    /// Waits for every boundary that an earlier instance left behind to end, and ends those that do not (`A-133`).
    fn end_orphans(&self) -> LocalFuture<'_, Result<(), String>>;

    /// The memory in bytes that retired boundaries, or allocations that were not released, still hold.
    fn unreclaimed(&self) -> u64;
}
