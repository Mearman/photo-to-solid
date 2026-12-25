//! The job manifest and the attempt marker inside it.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use core_contracts::artefact::{ContentAddress, Schema};
use core_contracts::ladder::{MemoryTier, QualityTier};
use core_contracts::names::{JobState, StageKind, StepKind};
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
        }
    }
}

impl Schema for JobManifest {
    const NAME: &'static str = "job-manifest";
    const VERSION: ContractVersion = ContractVersion::new(1, 0);
}
