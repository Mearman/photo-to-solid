//! How long a job spends on the exchange of artefacts between its stages, which the benchmark job judges (`A-039`, `A-059`).
//!
//! The store works through two adapters of the host, its digest and its storage, so timing these two covers every read and write of a payload or manifest and every hash. What a stage does to bring its own values into bytes counts as the stage's work.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use artefact_store::digest::Digest;
use artefact_store::manifest::JobId;
use artefact_store::storage::{
    AreaId, Key, Publication, StagedId, Storage, StorageFuture, StorageHost,
};
use core_contracts::LocalFuture;
use core_contracts::stage::Chunk;
use serde::{Deserialize, Serialize};

/// The time that went into the exchange, in nanoseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exchange {
    /// The time in the digest.
    pub digests: u64,
    /// The time in the storage.
    pub storage: u64,
}

/// Adds up the time of one boundary, or of the orchestrator with all that its boundaries report.
#[derive(Debug, Default)]
pub struct Spent {
    digests: AtomicU64,
    storage: AtomicU64,
}

impl Spent {
    /// Adds what a boundary reports.
    pub(crate) fn add(&self, exchange: Exchange) {
        self.digests.fetch_add(exchange.digests, Ordering::SeqCst);
        self.storage.fetch_add(exchange.storage, Ordering::SeqCst);
    }

    /// The time so far.
    #[must_use]
    pub fn so_far(&self) -> Exchange {
        Exchange {
            digests: self.digests.load(Ordering::SeqCst),
            storage: self.storage.load(Ordering::SeqCst),
        }
    }

    /// The time since the last call, which then counts no more.
    pub(crate) fn take(&self) -> Exchange {
        Exchange {
            digests: self.digests.swap(0, Ordering::SeqCst),
            storage: self.storage.swap(0, Ordering::SeqCst),
        }
    }
}

fn nanoseconds(time: Duration) -> u64 {
    u64::try_from(time.as_nanos()).unwrap_or(u64::MAX)
}

/// A digest whose time is added up.
pub(crate) struct MeteredDigest<D> {
    pub(crate) inner: D,
    pub(crate) spent: Arc<Spent>,
}

impl<D: Digest> Digest for MeteredDigest<D> {
    fn digest<'a>(&'a self, bytes: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>> {
        Box::pin(async move {
            let started = Instant::now();
            let digest = self.inner.digest(bytes).await;
            let took = nanoseconds(started.elapsed());
            self.spent.digests.fetch_add(took, Ordering::SeqCst);
            digest
        })
    }
}

/// A storage whose time is added up.
pub(crate) struct MeteredStorage {
    pub(crate) inner: Rc<dyn Storage>,
    pub(crate) spent: Arc<Spent>,
}

impl MeteredStorage {
    fn timed<'a, T: 'a>(
        &'a self,
        work: impl FnOnce() -> StorageFuture<'a, T> + 'a,
    ) -> StorageFuture<'a, T> {
        Box::pin(async move {
            let started = Instant::now();
            let done = work().await;
            let took = nanoseconds(started.elapsed());
            self.spent.storage.fetch_add(took, Ordering::SeqCst);
            done
        })
    }
}

impl Storage for MeteredStorage {
    fn publication(&self) -> Publication {
        self.inner.publication()
    }

    fn stage<'a>(&'a self, key: &'a Key, size: u64) -> StorageFuture<'a, StagedId> {
        self.timed(move || self.inner.stage(key, size))
    }

    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        self.timed(move || self.inner.append(staged, bytes))
    }

    fn flush(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.timed(move || self.inner.flush(staged))
    }

    fn read_staged(&self, staged: StagedId) -> StorageFuture<'_, Vec<u8>> {
        self.timed(move || self.inner.read_staged(staged))
    }

    fn publish<'a>(&'a self, staged: &'a [StagedId]) -> StorageFuture<'a, ()> {
        self.timed(move || self.inner.publish(staged))
    }

    fn discard(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.timed(move || self.inner.discard(staged))
    }

    fn read<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Vec<u8>>> {
        self.timed(move || self.inner.read(key))
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<Key>> {
        self.timed(move || self.inner.list(prefix))
    }

    fn remove<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.timed(move || self.inner.remove(key))
    }

    fn quarantine<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.timed(move || self.inner.quarantine(key))
    }

    fn size<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<u64>> {
        self.timed(move || self.inner.size(key))
    }

    fn map<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Chunk>> {
        self.timed(move || self.inner.map(key))
    }

    fn claim<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.timed(move || self.inner.claim(key))
    }

    fn areas(&self) -> StorageFuture<'_, Vec<AreaId>> {
        self.timed(move || self.inner.areas())
    }

    fn claims<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Vec<Key>> {
        self.timed(move || self.inner.claims(area))
    }

    fn clear<'a>(&'a self, area: &'a AreaId, claims: bool) -> StorageFuture<'a, ()> {
        self.timed(move || self.inner.clear(area, claims))
    }

    fn write_scratch<'a>(&'a self, name: &'a JobId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        self.timed(move || self.inner.write_scratch(name, bytes))
    }

    fn read_scratch<'a>(&'a self, name: &'a JobId) -> StorageFuture<'a, Vec<u8>> {
        self.timed(move || self.inner.read_scratch(name))
    }

    fn reserve(&self, bytes: u64) -> StorageFuture<'_, ()> {
        self.timed(move || self.inner.reserve(bytes))
    }
}

/// A host's storage whose time is added up.
pub(crate) struct MeteredHost<H> {
    pub(crate) inner: H,
    pub(crate) spent: Arc<Spent>,
}

impl<H: StorageHost> StorageHost for MeteredHost<H> {
    fn open<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Rc<dyn Storage>> {
        Box::pin(async move {
            let inner = self.inner.open(area).await?;
            let spent = Arc::clone(&self.spent);
            Ok(Rc::new(MeteredStorage { inner, spent }) as Rc<dyn Storage>)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slow;

    impl Digest for Slow {
        fn digest<'a>(&'a self, _: &'a [u8]) -> LocalFuture<'a, Result<[u8; 32], String>> {
            Box::pin(async {
                std::thread::sleep(Duration::from_millis(2));
                Ok([0; 32])
            })
        }
    }

    #[test]
    fn the_time_of_a_digest_is_added_up_and_taken_once() {
        let spent = Arc::new(Spent::default());
        let digest = MeteredDigest {
            inner: Slow,
            spent: Arc::clone(&spent),
        };
        for _ in 0..2 {
            pollster::block_on(digest.digest(b"")).unwrap();
        }
        // A sleep lasts at least as long as it was asked to.
        assert!(spent.so_far().digests >= 4_000_000);
        assert_eq!(spent.so_far().storage, 0);
        let taken = spent.take();
        assert_eq!(spent.so_far(), Exchange::default());
        spent.add(taken);
        assert_eq!(spent.so_far(), taken);
    }
}
