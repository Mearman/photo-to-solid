//! Fetches weights from the registry, checks them against the trust anchor, and keeps a queue of those that failed (`A-024`, `A-118`, `A-192`).

use std::fmt;

use artefact_store::manifest::JobManifest;
use artefact_store::store::StoreError;
use core_contracts::LocalFuture;
use core_contracts::limits::{LimitError, Limits};
use core_contracts::names::JobState;

use crate::job::JobError;
use crate::supervisor::{Opened, Orchestrator, OwnedJob};

/// The media types under which a weight may be served. Parameters are ignored.
pub const MEDIA_TYPES: [&str; 2] = ["application/octet-stream", "application/wasm"];

/// The job under whose name the queue is stored, so that it has the store's atomic writes, digests, and lock.
const QUEUE: &str = "weight-downloads";

/// The time limits of a download, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadLimits {
    /// `download_timeout`: the time allowed for each chunk of the store.
    pub chunk: u64,
    /// `download_stall`: the time without a received byte.
    pub stall: u64,
    /// The size of the store's chunks in bytes.
    pub chunk_bytes: usize,
}

impl DownloadLimits {
    /// Reads the limits.
    ///
    /// # Errors
    /// Returns [`LimitError`] if one is missing or has another unit.
    pub fn read(limits: &Limits) -> Result<Self, LimitError> {
        let time = |key| {
            let seconds = limits.scalar(key, "seconds")?;
            Ok((seconds * 1000.0) as u64)
        };
        Ok(Self {
            chunk: time("download_timeout")?,
            stall: time("download_stall")?,
            chunk_bytes: limits.scalar("store_chunk_max", "bytes")? as usize,
        })
    }
}

/// Holds the time limits of one download, whatever carries it. Times are milliseconds since any fixed moment.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    limits: DownloadLimits,
    /// When the last byte arrived, or the request was made.
    last: f64,
    /// When the present chunk began.
    began: f64,
    /// The bytes of the present chunk so far.
    held: usize,
}

impl Pace {
    /// Starts with the request.
    #[must_use]
    pub const fn new(limits: DownloadLimits, now: f64) -> Self {
        Self {
            limits,
            last: now,
            began: now,
            held: 0,
        }
    }

    /// How long the next byte may still take.
    ///
    /// # Errors
    /// Returns [`DownloadError::Stalled`] or [`DownloadError::TimedOut`], whichever limit has passed.
    pub fn left(&self, now: f64) -> Result<f64, DownloadError> {
        let silent = self.limits.stall as f64 - (now - self.last);
        let chunk = self.limits.chunk as f64 - (now - self.began);
        if chunk <= 0.0 {
            return Err(DownloadError::TimedOut);
        }
        if silent <= 0.0 {
            return Err(DownloadError::Stalled);
        }
        Ok(silent.min(chunk))
    }

    /// Notes that bytes arrived. The time of a chunk starts again with each one that is full.
    pub const fn received(&mut self, bytes: usize, now: f64) {
        self.last = now;
        self.held += bytes;
        if self.held >= self.limits.chunk_bytes {
            self.held %= self.limits.chunk_bytes;
            self.began = now;
        }
    }
}

/// The address of a weight below the address of a registry. Every byte of the identifier but letters, digits, and the marks that no address reads is escaped.
#[must_use]
pub fn address(base: &str, weight: &str) -> String {
    let mut address = base.trim_end_matches('/').to_owned();
    address.push('/');
    for byte in weight.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
            address.push(char::from(byte));
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address
}

/// Why a weight was not stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadError {
    /// The trust anchor that ships with the application does not hold the weight.
    Untrusted,
    /// The registry answered with this status.
    Status(u16),
    /// The answer has another media type than a weight, or none.
    MediaType(Option<String>),
    /// No byte arrived in time.
    Stalled,
    /// A chunk took longer than it may.
    TimedOut,
    /// The connection could not be made, was not secure, or broke.
    Connection(String),
    /// The bytes are not those of the weight.
    WrongBytes,
    /// The store refused the weight.
    Store(String),
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("this application does not know the weight"),
            Self::Status(status) => write!(f, "the registry answered with status {status}"),
            Self::MediaType(None) => f.write_str("the registry stated no media type"),
            Self::MediaType(Some(own)) => write!(f, "the registry sent {own} and no weight"),
            Self::Stalled => f.write_str("no more data arrived"),
            Self::TimedOut => f.write_str("the download was too slow"),
            Self::Connection(reason) => write!(f, "the connection failed: {reason}"),
            Self::WrongBytes => f.write_str("the data is not that of the weight"),
            Self::Store(reason) => write!(f, "the weight could not be stored: {reason}"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// The registry of weights. Each host has an implementation in an adapter crate, which keeps every cache of the platform out of it and holds both time limits.
pub trait Registry {
    /// Asks for a weight once. A status other than success is an error.
    fn open<'a>(
        &'a self,
        weight: &'a str,
    ) -> LocalFuture<'a, Result<Box<dyn Body + 'a>, DownloadError>>;
}

/// An answer of the registry while it arrives.
pub trait Body {
    /// The media type that the answer states.
    fn media_type(&self) -> Option<String>;

    /// The next bytes, of any length but zero, or `None` at the end.
    fn next(&mut self) -> LocalFuture<'_, Result<Option<Vec<u8>>, DownloadError>>;
}

/// Whether a stated media type is one of [`MEDIA_TYPES`].
#[must_use]
pub fn is_accepted(media_type: Option<&str>) -> bool {
    let essence = media_type.and_then(|stated| stated.split(';').next());
    essence.is_some_and(|own| {
        let own = own.trim();
        MEDIA_TYPES
            .iter()
            .any(|known| own.eq_ignore_ascii_case(known))
    })
}

/// The queue of failed downloads. Nothing in it is fetched until the user asks.
pub struct Queue {
    job: Box<OwnedJob>,
}

impl Queue {
    /// The exact identifiers of the weights in the queue.
    #[must_use]
    pub fn weights(&self) -> Vec<String> {
        self.manifest().weights.into_iter().collect()
    }

    /// The queue's record, whose state names a write that the host refused.
    #[must_use]
    pub fn manifest(&self) -> JobManifest {
        self.job.manifest()
    }
}

impl Orchestrator {
    /// Opens the queue as an earlier launch left it. One that cannot be read counts as empty, since each job names the weights that it lacks.
    ///
    /// # Errors
    /// Returns the store's refusal, or that another instance holds the queue.
    pub async fn queue(&self) -> Result<Queue, JobError> {
        let id = || {
            QUEUE
                .parse()
                .map_err(|_| JobError::NotExportable("the queue has no name".to_owned()))
        };
        let opened = match self.open_job(id()?, false).await {
            Err(JobError::Store(StoreError::Unreadable(_) | StoreError::Corrupt(_))) => {
                self.delete_job(&id()?, true)
                    .await
                    .map_err(JobError::Store)?;
                self.open_job(id()?, false).await?
            }
            opened => opened?,
        };
        match opened {
            Opened::Owned(job) => Ok(Queue { job }),
            Opened::ReadOnly { .. } => Err(JobError::NotExportable(
                "another window of the application holds the downloads".to_owned(),
            )),
        }
    }

    async fn requeue(&self, queue: &Queue, weight: &str, failed: bool) -> Result<(), JobError> {
        if queue.manifest().weights.contains(weight) == failed {
            return Ok(());
        }
        let job = &queue.job;
        let changed = job
            .job()
            .commit(|manifest| {
                if failed {
                    manifest.weights.insert(weight.to_owned());
                } else {
                    manifest.weights.remove(weight);
                }
                manifest.state = JobState::Completed;
                manifest.troubles.clear();
            })
            .await;
        self.or_trouble(job, changed).await
    }

    /// Fetches one weight for a job, once, because the user asked for it. A failure puts the weight into the queue, and leaves no byte of it in the store.
    ///
    /// # Errors
    /// Returns why the weight was not stored.
    pub async fn download(
        &self,
        registry: &dyn Registry,
        queue: &Queue,
        owned: &OwnedJob,
        weight: &str,
    ) -> Result<(), DownloadError> {
        let fetched = self.fetch(registry, owned, weight).await;
        let noted = self.requeue(queue, weight, fetched.is_err()).await;
        fetched?;
        noted.map_err(|error| DownloadError::Store(error.to_string()))
    }

    async fn fetch(
        &self,
        registry: &dyn Registry,
        owned: &OwnedJob,
        weight: &str,
    ) -> Result<(), DownloadError> {
        // No request is made for a weight that nothing could check.
        if !self.anchors().iter().any(|own| own.identifier == weight) {
            return Err(DownloadError::Untrusted);
        }
        let mut body = registry.open(weight).await?;
        let stated = body.media_type();
        if !is_accepted(stated.as_deref()) {
            return Err(DownloadError::MediaType(stated));
        }
        let size = self.chunk_bytes();
        let mut held: Vec<u8> = Vec::new();
        let mut over = false;
        let mut broken = None;
        let next = async || {
            while held.len() < size && !over {
                match body.next().await {
                    Ok(Some(bytes)) => held.extend_from_slice(&bytes),
                    Ok(None) => over = true,
                    Err(error) => {
                        broken = Some(error);
                        return None;
                    }
                }
            }
            let rest = held.split_off(held.len().min(size));
            let chunk = std::mem::replace(&mut held, rest);
            (!chunk.is_empty()).then_some(chunk)
        };
        let stored = self.add_weight(owned, weight, next).await;
        match (broken, stored) {
            (Some(error), _) => Err(error),
            (None, Ok(())) => Ok(()),
            (None, Err(JobError::Store(StoreError::Corrupt(_)))) => Err(DownloadError::WrongBytes),
            (None, Err(error)) => Err(DownloadError::Store(error.to_string())),
        }
    }
}
