//! The job manifest and the attempt marker inside it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use core_contracts::artefact::{ContentAddress, Schema};
use core_contracts::choices::Question;
use core_contracts::ladder::{Configuration, MemoryTier, QualityTier};
use core_contracts::names::{JobState, StageKind, StepKind};
use core_contracts::schema::Diagnostic;
use core_contracts::stage::{JobRequest, PeakEstimate, StageInput, StageOutput};
use core_contracts::version::ContractVersion;
use serde::{Deserialize, Serialize};

/// The identifier of a job: 1 to 64 lowercase letters, digits, and hyphens, so that it is safe as part of a host path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct JobId(String);

/// A string that is no job identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidJobId;

impl fmt::Display for InvalidJobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a job identifier is 1 to 64 lowercase letters, digits, and hyphens")
    }
}

impl std::error::Error for InvalidJobId {}

impl TryFrom<String> for JobId {
    type Error = InvalidJobId;

    fn try_from(text: String) -> Result<Self, InvalidJobId> {
        let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
        if (1..=64).contains(&text.len()) && text.bytes().all(allowed) {
            return Ok(Self(text));
        }
        Err(InvalidJobId)
    }
}

impl FromStr for JobId {
    type Err = InvalidJobId;

    fn from_str(text: &str) -> Result<Self, InvalidJobId> {
        text.to_owned().try_into()
    }
}

impl From<JobId> for String {
    fn from(job: JobId) -> Self {
        job.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The number of one manifest generation. The storage key holds it, so it is known even when the manifest's bytes are damaged, and it is never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Generation(pub u64);

/// The token of one attempt: the number of the generation that persisted it (`A-035`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FencingToken(pub Generation);

/// What an attempt was doing, from which a relaunch decides how it ended (`A-019`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptMarker {
    /// The attempt's token.
    pub token: FencingToken,
    /// The stage.
    pub stage: StageKind,
    /// The kind of step.
    pub step_kind: StepKind,
    /// The last step that was attempted, such as a feature or an image digest.
    #[serde(default)]
    pub last_step: Option<String>,
    /// The memory tier in use.
    pub memory_tier: MemoryTier,
    /// The quality tier in use.
    pub quality_tier: QualityTier,
    /// The compute backend in use.
    pub backend: String,
    /// The component in use, where the step runs one.
    #[serde(default)]
    pub component: Option<String>,
}

/// How one payload is stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtefactRecord {
    /// The size of the payload in bytes.
    pub size: u64,
    /// The size of every chunk but the last.
    pub chunk_size: u64,
    /// The digest of each chunk, in order.
    pub chunks: Vec<ContentAddress>,
    /// The stage that produced the payload. Absent for an input.
    #[serde(default)]
    pub produced_by: Option<StageKind>,
    /// Every address that the payload names, where it is an envelope that fits in one chunk.
    #[serde(default)]
    pub references: Vec<ContentAddress>,
}

/// What one finished stage read and gave, from which the earliest stage to run again follows (`A-102`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRecord {
    /// What it read.
    pub input: StageInput,
    /// What it gave.
    pub output: StageOutput,
}

/// An item that storage rejected, refused, or lost.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Item {
    /// An artefact, by its address or, if it was never stored, by the address of the chunk that was rejected.
    Artefact(ContentAddress),
    /// An input, by the same rule.
    Input(ContentAddress),
    /// A weight, by its exact identifier.
    Weight(String),
    /// The job's own state record.
    Record,
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Artefact(address) => write!(f, "artefact {address}"),
            Self::Input(address) => write!(f, "input {address}"),
            Self::Weight(identifier) => write!(f, "weight {identifier}"),
            Self::Record => f.write_str("the job's state record"),
        }
    }
}

/// The retries that a stage has spent since it last finished.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpentRetries {
    /// The stage.
    pub stage: StageKind,
    /// Whether it runs on the CPU instead of the job's backend (`A-107`).
    pub on_cpu: bool,
    /// Whether it runs without its weight (`A-167`).
    pub without_weight: bool,
    /// Whether its single attempt to get a lost device back is spent (`A-020`).
    #[serde(default)]
    pub reacquired: bool,
}

/// What a clean halt reports (`A-108`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HaltReport {
    /// The stage that exhausted memory.
    pub stage: StageKind,
    /// The estimated peak of its last attempt.
    pub peak: PeakEstimate,
    /// The backend of that attempt.
    pub backend: String,
    /// The component of that attempt, where the stage has a choice.
    #[serde(default)]
    pub component: Option<String>,
}

/// The time limit that an attempt exceeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeLimit {
    /// `heartbeat_timeout`.
    Heartbeat,
    /// `stage_deadline`.
    StageDeadline,
    /// `brep_timeout`.
    ExactExport,
}

/// The committed state of one job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobManifest {
    /// The job.
    pub job: JobId,
    /// The state that the user sees.
    pub state: JobState,
    /// The token of the attempt that may still commit. Absent when no attempt runs.
    #[serde(default)]
    pub active: Option<FencingToken>,
    /// The marker of the unfinished attempt of a heavy stage or an exact export.
    #[serde(default)]
    pub marker: Option<AttemptMarker>,
    /// Every payload that the job references, by address.
    #[serde(default)]
    pub artefacts: BTreeMap<ContentAddress, ArtefactRecord>,
    /// The output of each finished stage, in the order of its contract.
    #[serde(default)]
    pub outputs: BTreeMap<StageKind, Vec<ContentAddress>>,
    /// What the user asked for.
    #[serde(default)]
    pub request: Option<JobRequest>,
    /// The tiers and the backend in force, once an attempt has lowered them.
    #[serde(default)]
    pub configuration: Option<Configuration>,
    /// What each finished stage read and gave.
    #[serde(default)]
    pub stages: BTreeMap<StageKind, StageRecord>,
    /// The weights of the job's route that were stored at dispatch or arrived later (`A-119`).
    #[serde(default)]
    pub weights: BTreeSet<String>,
    /// Each item that keeps the job in a storage state, with the host's error.
    #[serde(default)]
    pub troubles: Vec<(Item, String)>,
    /// The retries that a stage has spent at the minimum tier.
    #[serde(default)]
    pub spent: Option<SpentRetries>,
    /// The neural component that a weight-free one replaced, since its weight exhausted memory (`A-122`).
    #[serde(default)]
    pub gave_way: Option<String>,
    /// The report of a clean halt.
    #[serde(default)]
    pub halt: Option<HaltReport>,
    /// Why the last attempt failed or awaits a choice.
    #[serde(default)]
    pub diagnostic: Option<Diagnostic>,
    /// What only the user can settle, while the job waits for it.
    #[serde(default)]
    pub question: Option<Question>,
    /// Why the last export left out the exact file that the user asked for (`A-147`).
    #[serde(default)]
    pub omitted: Option<Diagnostic>,
    /// The limit that the last attempt exceeded.
    #[serde(default)]
    pub exceeded: Option<TimeLimit>,
    /// Images whose decoding ended the process once, and those that ended it again or failed, with the reason.
    #[serde(default)]
    pub images: BTreeMap<ContentAddress, ImageFault>,
}

/// What became of an image whose decoder died with the process, trapped, hung, or ran out of memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFault {
    /// The process died once. The image is tried again at the lowest tier.
    RetryAtMinimum,
    /// The image is rejected for this reason.
    Rejected(String),
    /// The host refused memory that the budget allows, right after another image's decoder had faulted, so the image waits for a restart of the application (`A-114`).
    Kept,
}

impl JobManifest {
    /// The manifest of a new job.
    #[must_use]
    pub const fn new(job: JobId) -> Self {
        Self {
            job,
            state: JobState::Running,
            active: None,
            marker: None,
            artefacts: BTreeMap::new(),
            outputs: BTreeMap::new(),
            request: None,
            configuration: None,
            stages: BTreeMap::new(),
            weights: BTreeSet::new(),
            troubles: Vec::new(),
            spent: None,
            halt: None,
            diagnostic: None,
            question: None,
            omitted: None,
            gave_way: None,
            exceeded: None,
            images: BTreeMap::new(),
        }
    }
}

impl Schema for JobManifest {
    const NAME: &'static str = "job-manifest";
    const VERSION: ContractVersion = ContractVersion::new(1, 2);
}
