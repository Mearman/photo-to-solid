//! The byte storage that a host adapter provides.

use std::fmt;
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::stage::Chunk;
use serde::{Deserialize, Serialize};

use crate::manifest::{FencingToken, Generation, InvalidJobId, JobId};

/// The name of one published item. Only the constructors here make one, so no name from outside reaches a host path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(String);

/// The prefix of every key that belongs to a job.
pub const JOBS: &str = "jobs/";
/// The prefix of every key that holds a chunk of an artefact, an input, or an export.
pub const BLOBS: &str = "blobs/";
/// The prefix of every key that holds a chunk of a cached weight.
pub const WEIGHTS: &str = "weights/";

impl Key {
    /// The key of one artefact chunk.
    #[must_use]
    pub fn blob(chunk: ContentAddress) -> Self {
        Self(format!("{BLOBS}{chunk}"))
    }

    /// The key of one weight chunk.
    #[must_use]
    pub fn weight(chunk: ContentAddress) -> Self {
        Self(format!("{WEIGHTS}{chunk}"))
    }

    /// The prefix of every manifest generation of `job`.
    #[must_use]
    pub fn manifests(job: &JobId) -> String {
        format!("jobs/{job}/manifest/")
    }

    /// The key of one manifest generation.
    #[must_use]
    pub fn manifest(job: &JobId, generation: Generation) -> Self {
        Self(format!("{}{:020}", Self::manifests(job), generation.0))
    }

    /// The generation that a manifest key names, or `None` for any other key.
    #[must_use]
    pub fn generation(&self) -> Option<Generation> {
        let (prefix, number) = self.0.rsplit_once('/')?;
        if !prefix.starts_with("jobs/") {
            return None;
        }
        number.parse().ok().map(Generation)
    }

    /// The job that a manifest key belongs to, or `None` for any other key.
    #[must_use]
    pub fn job(&self) -> Option<JobId> {
        let (job, _) = self.0.strip_prefix(JOBS)?.split_once('/')?;
        job.parse().ok()
    }

    /// The chunk that a blob or weight key names, or `None` for a manifest key.
    #[must_use]
    pub fn chunk(&self) -> Option<ContentAddress> {
        let digest = self.0.strip_prefix(BLOBS);
        digest.or(self.0.strip_prefix(WEIGHTS))?.parse().ok()
    }

    /// The key as text: lowercase letters, digits, hyphens, and slashes.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The part of the store where one writer stages data and lists the blobs that it has written, so that a collection can tell them from what a dead writer left (`A-100`).
///
/// The name has the form of a [`JobId`], but may be longer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AreaId(String);

const ATTEMPT: &str = "attempt-";

impl AreaId {
    /// The area of a process that writes nothing but manifests, one at a time under the lock of each job. It claims no blob.
    #[must_use]
    pub fn shell() -> Self {
        Self("shell".to_owned())
    }

    /// The area of one attempt.
    #[must_use]
    pub fn attempt(job: &JobId, token: FencingToken) -> Self {
        Self(format!("{ATTEMPT}{job}-{:020}", token.0.0))
    }

    /// The job and the token of an attempt's area, or `None` for any other area.
    #[must_use]
    pub fn as_attempt(&self) -> Option<(JobId, FencingToken)> {
        let (job, token) = self.0.strip_prefix(ATTEMPT)?.rsplit_once('-')?;
        let token = token.parse().ok()?;
        Some((job.parse().ok()?, FencingToken(Generation(token))))
    }

    /// The name of the lock that the area's writer holds.
    #[must_use]
    pub fn lock(&self) -> String {
        format!("area-{self}")
    }
}

impl TryFrom<String> for AreaId {
    type Error = InvalidJobId;

    fn try_from(text: String) -> Result<Self, InvalidJobId> {
        let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
        if (1..=128).contains(&text.len()) && text.bytes().all(allowed) {
            return Ok(Self(text));
        }
        Err(InvalidJobId)
    }
}

impl From<AreaId> for String {
    fn from(area: AreaId) -> Self {
        area.0
    }
}

impl fmt::Display for AreaId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a host makes staged items visible (`A-018`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publication {
    /// Each item by an atomic rename of its own, in the order given.
    Rename,
    /// All items together in one transaction.
    Transaction,
}

/// Names an item that is staged but not published.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StagedId(pub u64);

/// Why the host refused an operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageError {
    /// There is no capacity left (`A-017`).
    Exhausted,
    /// The key already holds an item, which is unchanged.
    Exists,
    /// The item opened, but its bytes could not be read (`A-045`).
    Unreadable(String),
    /// Any other error, a refusal to open a stored item included, in the host's words (`A-101`).
    Failed(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exhausted => f.write_str("storage has no capacity left"),
            Self::Exists => f.write_str("the key already holds an item"),
            Self::Unreadable(reason) => write!(f, "its bytes cannot be read: {reason}"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for StorageError {}

/// The result of one storage call.
pub type StorageFuture<'a, T> = LocalFuture<'a, Result<T, StorageError>>;

/// The host's persistent storage, as the writer of one area sees it. Staged items are invisible to [`Storage::read`] and [`Storage::list`], and what a process leaves staged when it dies stays so.
pub trait Storage {
    /// How [`Storage::publish`] makes items visible.
    fn publication(&self) -> Publication;

    /// Starts an unpublished item of `size` bytes that is meant for `key`. A host that can allocate them does so now (`A-131`).
    fn stage<'a>(&'a self, key: &'a Key, size: u64) -> StorageFuture<'a, StagedId>;

    /// Appends to a staged item.
    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()>;

    /// Hands a staged item to the device with the strictest durability that the host offers.
    fn flush(&self, staged: StagedId) -> StorageFuture<'_, ()>;

    /// Reads a staged item back from storage.
    fn read_staged(&self, staged: StagedId) -> StorageFuture<'_, Vec<u8>>;

    /// Makes staged items visible under their keys, as [`Storage::publication`] states. An item whose key is taken fails with [`StorageError::Exists`] and leaves the published one as it is.
    fn publish<'a>(&'a self, staged: &'a [StagedId]) -> StorageFuture<'a, ()>;

    /// Drops a staged item.
    fn discard(&self, staged: StagedId) -> StorageFuture<'_, ()>;

    /// Reads a published item, or `None` if there is none.
    fn read<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Vec<u8>>>;

    /// Lists the published keys that start with `prefix`, in ascending order.
    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<Key>>;

    /// Removes a published item.
    fn remove<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()>;

    /// Takes a damaged item away from its key and keeps it out of every read and listing.
    fn quarantine<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()>;

    /// The size of a published item in bytes, or `None` if there is none. The item is not opened.
    fn size<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<u64>>;

    /// Maps a published item into memory, or returns `None` where the host does not map it and [`Storage::read`] serves it instead (`A-132`).
    fn map<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Chunk>>;

    /// Lists `key` in this handle's area as written by its writer. A writer claims a blob before it publishes it or relies on a published one.
    fn claim<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()>;

    /// Every area that holds staged data, a claim, or a scratch file.
    fn areas(&self) -> StorageFuture<'_, Vec<AreaId>>;

    /// The keys that an area claims.
    fn claims<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Vec<Key>>;

    /// Removes an area's staged data and scratch files, and its claims too if `claims` is set. A file that the host still holds is kept from every reader until a later call can delete it.
    fn clear<'a>(&'a self, area: &'a AreaId, claims: bool) -> StorageFuture<'a, ()>;

    /// Writes a scratch file of this handle's area. `name` has the form of a [`JobId`].
    fn write_scratch<'a>(&'a self, name: &'a JobId, bytes: &'a [u8]) -> StorageFuture<'a, ()>;

    /// Reads a scratch file of this handle's area.
    fn read_scratch<'a>(&'a self, name: &'a JobId) -> StorageFuture<'a, Vec<u8>>;

    /// Holds `bytes` of capacity back from every other write, or gives back what is held if `bytes` is zero (`A-017`).
    fn reserve(&self, bytes: u64) -> StorageFuture<'_, ()>;
}

/// Opens the host's storage for one writer after another.
pub trait StorageHost {
    /// Opens the storage for the writer of `area`.
    fn open<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Rc<dyn Storage>>;
}
