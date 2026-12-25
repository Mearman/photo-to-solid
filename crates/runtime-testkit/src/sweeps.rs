//! Writes that a harness interrupts or refuses at every step, and the store's own conformance cases on a host's adapters.

use std::cell::RefCell;
use std::rc::Rc;

use artefact_store::conformance::{self, Harness, Moment, Outcome};
use artefact_store::manifest::JobId;
use artefact_store::probe::Refusal;
use artefact_store::storage::{AreaId, Publication, StagedId};
use artefact_store::storage::{Key, Storage, StorageFuture};
use artefact_store::store::ArtefactStore;
use core_contracts::LocalFuture;
use core_contracts::stage::Chunk;

use crate::scenario::{Action, Platform, Rule};

fn text(error: impl ToString) -> String {
    error.to_string()
}

/// Refuses one call after another of [`conformance::torn_publish`] with `refusal`. Each refusal must reach the writer, and [`conformance::torn_check`] must hold after it.
pub(crate) async fn rejections(
    platform: &dyn Platform,
    store: &ArtefactStore,
    refusal: Refusal,
) -> Outcome {
    for call in WRITES {
        for step in 0.. {
            let rule = Rule::new(call, "", Action::Refuse(refusal)).once_after(step);
            platform.arm(vec![rule]);
            let written = conformance::torn_publish(store).await;
            platform.arm(Vec::new());
            conformance::torn_check(store)
                .await
                .map_err(|error| format!("{refusal:?} at {call} {step}: {error}"))?;
            conformance::torn_reset(store).await?;
            if written.is_ok() {
                break;
            }
        }
    }
    Ok(())
}

/// The calls of every adapter that write. A host that never makes one of them passes it at once.
const WRITES: [&str; 9] = [
    "create",
    "preallocate",
    "write",
    "F_FULLFSYNC",
    "fsync",
    "FlushFileBuffers",
    "flush",
    "rename",
    "transaction",
];

/// One case of the suite of `T-001` on the host's own storage and digest.
pub(crate) async fn conform(platform: &dyn Platform, case: &str) -> Outcome {
    let host = platform.host();
    let harness = Adapters {
        platform,
        corruption: Rc::default(),
    };
    let digest = host.digest();
    match case {
        "sha256" => conformance::sha256_vectors(&harness, digest).await,
        "no_overwrite" => conformance::no_overwrite(&harness, digest).await,
        "bit_flip_commit" => conformance::bit_flip_commit(&harness, digest).await,
        "chunk_bound" => conformance::chunk_bound(&harness, digest).await,
        "bit_flip_read" => conformance::bit_flip_read(&harness, digest).await,
        case => platform.own_case(case).await,
    }
}

type Corruption = Rc<RefCell<Option<(Moment, String)>>>;

/// The host's adapters as the conformance suite drives them.
struct Adapters<'a> {
    platform: &'a dyn Platform,
    corruption: Corruption,
}

impl Harness for Adapters<'_> {
    fn open(&self) -> LocalFuture<'_, Result<Rc<dyn Storage>, String>> {
        Box::pin(async move {
            let host = self.platform.host();
            let area = AreaId::try_from("conformance".to_owned()).map_err(text)?;
            let inner = host.storage().open(&area).await.map_err(text)?;
            let storage: Rc<dyn Storage> = Rc::new(Corrupting {
                inner,
                corruption: Rc::clone(&self.corruption),
                damaged: RefCell::default(),
                keys: RefCell::default(),
            });
            Ok(storage)
        })
    }

    /// No case that runs here needs it: a harness outside the process does the killing.
    fn kill_after(&self, _: u64) {}

    fn corrupt_next(&self, moment: Moment, prefix: &str) {
        self.corruption.replace(Some((moment, prefix.to_owned())));
    }

    fn flip_bit<'a>(&'a self, key: &'a Key, byte: usize) -> LocalFuture<'a, Result<(), String>> {
        self.platform.flip(key, byte)
    }
}

/// Changes the bytes of one write between the store and the adapter.
struct Corrupting {
    inner: Rc<dyn Storage>,
    corruption: Corruption,
    /// Staged items to replace by a damaged copy when they are published.
    damaged: RefCell<Vec<(StagedId, Vec<u8>)>>,
    keys: RefCell<Vec<(StagedId, Key)>>,
}

impl Corrupting {
    fn strikes(&self, moment: Moment, key: &Key) -> bool {
        let mut planned = self.corruption.borrow_mut();
        let strikes = planned
            .as_ref()
            .is_some_and(|(at, prefix)| *at == moment && key.as_str().starts_with(prefix));
        if strikes {
            planned.take();
        }
        strikes
    }

    fn key(&self, staged: StagedId) -> Option<Key> {
        let keys = self.keys.borrow();
        let mut keys = keys.iter();
        keys.find(|(id, _)| *id == staged)
            .map(|(_, key)| key.clone())
    }
}

fn flipped(bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    let middle = bytes.len() / 2;
    if let Some(byte) = bytes.get_mut(middle) {
        *byte ^= 1;
    }
    bytes
}

impl Storage for Corrupting {
    fn publication(&self) -> Publication {
        self.inner.publication()
    }

    fn stage<'a>(&'a self, key: &'a Key, size: u64) -> StorageFuture<'a, StagedId> {
        Box::pin(async move {
            let staged = self.inner.stage(key, size).await?;
            self.keys.borrow_mut().push((staged, key.clone()));
            Ok(staged)
        })
    }

    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let key = self.key(staged);
            if key
                .as_ref()
                .is_some_and(|key| self.strikes(Moment::Staged, key))
            {
                return self.inner.append(staged, &flipped(bytes)).await;
            }
            if key
                .as_ref()
                .is_some_and(|key| self.strikes(Moment::Stored, key))
            {
                self.damaged.borrow_mut().push((staged, flipped(bytes)));
            }
            self.inner.append(staged, bytes).await
        })
    }

    fn flush(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.inner.flush(staged)
    }

    fn read_staged(&self, staged: StagedId) -> StorageFuture<'_, Vec<u8>> {
        self.inner.read_staged(staged)
    }

    fn publish<'a>(&'a self, staged: &'a [StagedId]) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let mut items = staged.to_vec();
            for item in &mut items {
                let bytes = {
                    let mut damaged = self.damaged.borrow_mut();
                    let index = damaged.iter().position(|(id, _)| id == item);
                    index.map(|index| damaged.remove(index).1)
                };
                // The bytes change on their way from the staged item to the published one.
                if let (Some(bytes), Some(key)) = (bytes, self.key(*item)) {
                    self.inner.discard(*item).await?;
                    *item = self.inner.stage(&key, bytes.len() as u64).await?;
                    self.inner.append(*item, &bytes).await?;
                    self.inner.flush(*item).await?;
                }
            }
            self.inner.publish(&items).await
        })
    }

    fn discard(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.inner.discard(staged)
    }

    fn read<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Vec<u8>>> {
        self.inner.read(key)
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<Key>> {
        self.inner.list(prefix)
    }

    fn remove<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.inner.remove(key)
    }

    fn quarantine<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.inner.quarantine(key)
    }

    fn size<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<u64>> {
        self.inner.size(key)
    }

    fn map<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Chunk>> {
        self.inner.map(key)
    }

    fn claim<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.inner.claim(key)
    }

    fn areas(&self) -> StorageFuture<'_, Vec<AreaId>> {
        self.inner.areas()
    }

    fn claims<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Vec<Key>> {
        self.inner.claims(area)
    }

    fn clear<'a>(&'a self, area: &'a AreaId, claims: bool) -> StorageFuture<'a, ()> {
        self.inner.clear(area, claims)
    }

    fn write_scratch<'a>(&'a self, name: &'a JobId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        self.inner.write_scratch(name, bytes)
    }

    fn read_scratch<'a>(&'a self, name: &'a JobId) -> StorageFuture<'a, Vec<u8>> {
        self.inner.read_scratch(name)
    }

    fn reserve(&self, bytes: u64) -> StorageFuture<'_, ()> {
        self.inner.reserve(bytes)
    }
}
