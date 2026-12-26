//! Counts what a backend allocates on its device, and refuses what goes beyond a limit.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use core_contracts::component::BackendError;

#[derive(Debug)]
struct Counts {
    live: AtomicU64,
    peak: AtomicU64,
    largest: AtomicU64,
    limit: AtomicU64,
}

/// The allocations of one device, which a backend notes before it makes them. It can be shared by several backends.
#[derive(Clone, Debug)]
pub struct Meter(Arc<Counts>);

/// Bytes that count until this is dropped.
#[derive(Debug)]
pub struct Held {
    counts: Arc<Counts>,
    bytes: u64,
}

impl Meter {
    /// Counts without a limit.
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(Counts {
            live: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            largest: AtomicU64::new(0),
            limit: AtomicU64::new(u64::MAX),
        }))
    }

    /// Refuses from now on what would bring the live bytes above `limit`.
    pub fn limit(&self, limit: u64) {
        self.0.limit.store(limit, Ordering::SeqCst);
    }

    /// Notes an allocation that is about to be made.
    ///
    /// # Errors
    /// Returns [`BackendError::AllocationFailed`] if it would pass the limit. It must then not be made.
    pub fn take(&self, bytes: u64) -> Result<Held, BackendError> {
        let limit = self.0.limit.load(Ordering::SeqCst);
        let taken = self
            .0
            .live
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |live| {
                live.checked_add(bytes).filter(|live| *live <= limit)
            });
        let live = taken.map_err(|_| BackendError::AllocationFailed(bytes))? + bytes;
        self.0.peak.fetch_max(live, Ordering::SeqCst);
        self.0.largest.fetch_max(bytes, Ordering::SeqCst);
        Ok(Held {
            counts: Arc::clone(&self.0),
            bytes,
        })
    }

    /// The bytes that are allocated now.
    #[must_use]
    pub fn live(&self) -> u64 {
        self.0.live.load(Ordering::SeqCst)
    }

    /// The most bytes that were allocated at once since [`Meter::reset`].
    #[must_use]
    pub fn peak(&self) -> u64 {
        self.0.peak.load(Ordering::SeqCst)
    }

    /// The largest single allocation since [`Meter::reset`].
    #[must_use]
    pub fn largest(&self) -> u64 {
        self.0.largest.load(Ordering::SeqCst)
    }

    /// Starts to look for a new peak.
    pub fn reset(&self) {
        self.0.peak.store(self.live(), Ordering::SeqCst);
        self.0.largest.store(0, Ordering::SeqCst);
    }
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.counts.live.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}
