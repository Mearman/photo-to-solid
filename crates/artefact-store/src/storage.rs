//! The byte storage that a host adapter provides.

use std::fmt;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;

use crate::manifest::{Generation, JobId};

/// The name of one published item. Only the constructors here make one, so no name from outside reaches a host path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(String);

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageError {
    /// There is no capacity left (`A-017`).
    Exhausted,
    /// The key already holds an item, which is unchanged.
    Exists,
    /// Any other error, in the host's words (`A-101`).
    Failed(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exhausted => f.write_str("storage has no capacity left"),
            Self::Exists => f.write_str("the key already holds an item"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for StorageError {}

/// The result of one storage call.
pub type StorageFuture<'a, T> = LocalFuture<'a, Result<T, StorageError>>;

/// The host's persistent storage. Staged items are invisible to [`Storage::read`] and [`Storage::list`], and what a process leaves staged when it dies stays so.
pub trait Storage {
    /// How [`Storage::publish`] makes items visible.
    fn publication(&self) -> Publication;

    /// Starts an unpublished item that is meant for `key`.
    fn stage<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, StagedId>;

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
}
