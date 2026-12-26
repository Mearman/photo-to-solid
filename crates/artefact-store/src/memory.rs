//! In-memory implementations of the host traits for tests, with the faults that the conformance suite injects.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::stage::Chunk;

use crate::conformance::{Harness, Moment};
use crate::lock::{LockGuard, LockProvider};
use crate::manifest::JobId;
use crate::storage::{
    AreaId, Key, Publication, StagedId, Storage, StorageError, StorageFuture, StorageHost,
};

#[derive(Debug)]
struct Staged {
    area: AreaId,
    key: Key,
    bytes: Vec<u8>,
}

/// What one writer has besides its staged items.
#[derive(Debug, Default)]
struct Area {
    claims: BTreeSet<Key>,
    scratch: BTreeMap<JobId, Vec<u8>>,
}

/// The call that an injected refusal strikes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    /// Any step of a write: staging, appending, flushing, or publishing.
    Write,
    /// Opening or reading a published item.
    Read,
}

/// A refusal that lasts until [`MemoryHost::heal`].
#[derive(Clone, Debug)]
struct Refusal {
    call: Call,
    prefix: String,
    error: StorageError,
}

#[derive(Debug, Default)]
struct Disk {
    published: BTreeMap<Key, Vec<u8>>,
    staged: BTreeMap<StagedId, Staged>,
    next: u64,
    /// The write steps left before the process dies, or `None` while no death is planned.
    fuse: Option<u64>,
    /// Counts process starts. A handle from an earlier start is dead.
    process: u64,
    corruption: Option<(Moment, String)>,
    areas: BTreeMap<AreaId, Area>,
    refusals: Vec<Refusal>,
    /// The most bytes that the disk holds, or `None` for no bound.
    capacity: Option<u64>,
    reserved: u64,
    /// The key of every item that was ever staged, also of those that are gone.
    history: BTreeSet<Key>,
}

/// What a write step may do before the planned death.
#[derive(PartialEq, Eq)]
enum Step {
    Whole,
    Torn,
}

impl Disk {
    /// Spends one write step.
    fn step(&mut self) -> Step {
        match self.fuse {
            None => Step::Whole,
            Some(0) => {
                self.process += 1;
                self.fuse = None;
                Step::Torn
            }
            Some(left) => {
                self.fuse = Some(left - 1);
                Step::Whole
            }
        }
    }

    fn used(&self) -> u64 {
        let published = self.published.values().map(Vec::len);
        let staged = self.staged.values().map(|item| item.bytes.len());
        let scratch = self.areas.values().flat_map(|area| area.scratch.values());
        published
            .chain(staged)
            .chain(scratch.map(Vec::len))
            .sum::<usize>() as u64
    }

    /// Fails if `bytes` more do not fit beside what is held and reserved.
    fn room(&self, bytes: u64) -> Result<(), StorageError> {
        match self.capacity {
            Some(capacity) if self.used() + self.reserved + bytes > capacity => {
                Err(StorageError::Exhausted)
            }
            _ => Ok(()),
        }
    }

    fn refuses(&self, call: Call, key: &Key) -> Result<(), StorageError> {
        let refusal = self
            .refusals
            .iter()
            .find(|refusal| refusal.call == call && key.as_str().starts_with(&refusal.prefix));
        refusal.map_or(Ok(()), |refusal| Err(refusal.error.clone()))
    }

    /// Whether the planned corruption applies to a write to `key` at `moment`. It applies once.
    fn corrupts(&mut self, moment: Moment, key: &Key) -> bool {
        let applies = self
            .corruption
            .as_ref()
            .is_some_and(|(at, prefix)| *at == moment && key.as_str().starts_with(prefix));
        if applies {
            self.corruption = None;
        }
        applies
    }
}

fn killed() -> StorageError {
    StorageError::Failed("the process has ended".to_owned())
}

/// Storage that lives as long as its [`MemoryHost`].
#[derive(Clone, Debug)]
pub struct MemoryStorage {
    disk: Rc<RefCell<Disk>>,
    publication: Publication,
    process: u64,
    area: AreaId,
}

impl MemoryStorage {
    /// Runs `operation` on the disk unless the process that opened this handle has died.
    fn with<T: 'static>(
        &self,
        operation: impl FnOnce(&mut Disk) -> Result<T, StorageError>,
    ) -> StorageFuture<'static, T> {
        let mut disk = self.disk.borrow_mut();
        let result = if disk.process == self.process {
            operation(&mut disk)
        } else {
            Err(killed())
        };
        Box::pin(std::future::ready(result))
    }
}

fn staged_item(disk: &mut Disk, staged: StagedId) -> Result<&mut Staged, StorageError> {
    disk.staged
        .get_mut(&staged)
        .ok_or_else(|| StorageError::Failed("no such staged item".to_owned()))
}

impl Storage for MemoryStorage {
    fn publication(&self) -> Publication {
        self.publication
    }

    fn stage<'a>(&'a self, key: &'a Key, size: u64) -> StorageFuture<'a, StagedId> {
        self.with(|disk| {
            disk.refuses(Call::Write, key)?;
            disk.room(size)?;
            if disk.step() == Step::Torn {
                return Err(killed());
            }
            let staged = StagedId(disk.next);
            disk.next += 1;
            let item = Staged {
                area: self.area.clone(),
                key: key.clone(),
                bytes: Vec::new(),
            };
            disk.history.insert(item.key.clone());
            disk.staged.insert(staged, item);
            Ok(staged)
        })
    }

    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        self.with(|disk| {
            let step = disk.step();
            let key = staged_item(disk, staged)?.key.clone();
            disk.refuses(Call::Write, &key)?;
            disk.room(bytes.len() as u64)?;
            let corrupt = disk.corrupts(Moment::Staged, &key);
            let item = staged_item(disk, staged)?;
            if step == Step::Torn {
                item.bytes.extend_from_slice(&bytes[..bytes.len() / 2]);
                return Err(killed());
            }
            item.bytes.extend_from_slice(bytes);
            if corrupt {
                flip(&mut item.bytes);
            }
            Ok(())
        })
    }

    fn flush(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.with(|disk| {
            if disk.step() == Step::Torn {
                return Err(killed());
            }
            staged_item(disk, staged).map(|_| ())
        })
    }

    fn read_staged(&self, staged: StagedId) -> StorageFuture<'_, Vec<u8>> {
        self.with(|disk| staged_item(disk, staged).map(|item| item.bytes.clone()))
    }

    fn publish<'a>(&'a self, staged: &'a [StagedId]) -> StorageFuture<'a, ()> {
        let publication = self.publication;
        self.with(|disk| {
            if publication == Publication::Transaction {
                if disk.step() == Step::Torn {
                    return Err(killed());
                }
                for id in staged {
                    let key = staged_item(disk, *id)?.key.clone();
                    if disk.published.contains_key(&key) {
                        return Err(StorageError::Exists);
                    }
                }
            }
            for id in staged {
                if publication == Publication::Rename && disk.step() == Step::Torn {
                    return Err(killed());
                }
                let key = staged_item(disk, *id)?.key.clone();
                if disk.published.contains_key(&key) {
                    return Err(StorageError::Exists);
                }
                let corrupt = disk.corrupts(Moment::Stored, &key);
                if let Some(mut item) = disk.staged.remove(id) {
                    if corrupt {
                        flip(&mut item.bytes);
                    }
                    disk.published.insert(item.key, item.bytes);
                }
            }
            Ok(())
        })
    }

    fn discard(&self, staged: StagedId) -> StorageFuture<'_, ()> {
        self.with(|disk| {
            disk.staged.remove(&staged);
            Ok(())
        })
    }

    fn read<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<Vec<u8>>> {
        self.with(|disk| {
            if disk.published.contains_key(key) {
                disk.refuses(Call::Read, key)?;
            }
            Ok(disk.published.get(key).cloned())
        })
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<Key>> {
        self.with(|disk| {
            let keys = disk.published.keys();
            Ok(keys
                .filter(|key| key.as_str().starts_with(prefix))
                .cloned()
                .collect())
        })
    }

    fn remove<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.with(|disk| {
            if disk.step() == Step::Torn {
                return Err(killed());
            }
            disk.published.remove(key);
            Ok(())
        })
    }

    fn quarantine<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.remove(key)
    }

    fn size<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, Option<u64>> {
        self.with(|disk| Ok(disk.published.get(key).map(|bytes| bytes.len() as u64)))
    }

    fn map<'a>(&'a self, _: &'a Key) -> StorageFuture<'a, Option<Chunk>> {
        self.with(|_| Ok(None))
    }

    fn claim<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, ()> {
        self.with(|disk| {
            let area = disk.areas.entry(self.area.clone()).or_default();
            area.claims.insert(key.clone());
            Ok(())
        })
    }

    fn areas(&self) -> StorageFuture<'_, Vec<AreaId>> {
        self.with(|disk| {
            let staged = disk.staged.values().map(|item| &item.area);
            let areas: BTreeSet<_> = disk.areas.keys().chain(staged).cloned().collect();
            Ok(areas.into_iter().collect())
        })
    }

    fn claims<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Vec<Key>> {
        self.with(|disk| {
            let area = disk.areas.get(area);
            Ok(area.map_or_else(Vec::new, |area| area.claims.iter().cloned().collect()))
        })
    }

    fn clear<'a>(&'a self, area: &'a AreaId, claims: bool) -> StorageFuture<'a, ()> {
        self.with(|disk| {
            disk.staged.retain(|_, item| item.area != *area);
            if claims {
                disk.areas.remove(area);
            } else if let Some(area) = disk.areas.get_mut(area) {
                area.scratch.clear();
            }
            Ok(())
        })
    }

    fn write_scratch<'a>(&'a self, name: &'a JobId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        self.with(|disk| {
            disk.room(bytes.len() as u64)?;
            let area = disk.areas.entry(self.area.clone()).or_default();
            area.scratch.insert(name.clone(), bytes.to_vec());
            Ok(())
        })
    }

    fn read_scratch<'a>(&'a self, name: &'a JobId) -> StorageFuture<'a, Vec<u8>> {
        self.with(|disk| {
            let area = disk.areas.get(&self.area);
            let bytes = area.and_then(|area| area.scratch.get(name)).cloned();
            bytes.ok_or_else(|| StorageError::Failed(format!("no scratch file {name}")))
        })
    }

    fn reserve(&self, bytes: u64) -> StorageFuture<'_, ()> {
        self.with(|disk| {
            disk.reserved = 0;
            disk.room(bytes)?;
            disk.reserved = bytes;
            Ok(())
        })
    }
}

/// Inverts one bit in the middle of `bytes`.
fn flip(bytes: &mut [u8]) {
    let middle = bytes.len() / 2;
    if let Some(byte) = bytes.get_mut(middle) {
        *byte ^= 1;
    }
}

/// A host whose storage outlives the processes that open it.
#[derive(Debug)]
pub struct MemoryHost {
    disk: Rc<RefCell<Disk>>,
    publication: Publication,
}

impl MemoryHost {
    /// An empty host that publishes as `publication` states.
    #[must_use]
    pub fn new(publication: Publication) -> Self {
        Self {
            disk: Rc::default(),
            publication,
        }
    }

    /// Opens the storage as a new process, which ends the previous one.
    #[must_use]
    pub fn storage(&self) -> MemoryStorage {
        let mut disk = self.disk.borrow_mut();
        disk.process += 1;
        disk.fuse = None;
        MemoryStorage {
            disk: Rc::clone(&self.disk),
            publication: self.publication,
            process: disk.process,
            area: AreaId::shell(),
        }
    }

    /// Refuses every `call` on a key that starts with `prefix` with `error`, until [`MemoryHost::heal`].
    pub fn refuse(&self, call: Call, prefix: &str, error: StorageError) {
        let refusal = Refusal {
            call,
            prefix: prefix.to_owned(),
            error,
        };
        self.disk.borrow_mut().refusals.push(refusal);
    }

    /// Ends every refusal.
    pub fn heal(&self) {
        self.disk.borrow_mut().refusals.clear();
    }

    /// Bounds what the disk holds, or lifts the bound.
    pub fn set_capacity(&self, bytes: Option<u64>) {
        self.disk.borrow_mut().capacity = bytes;
    }

    /// The bytes that the disk holds, without the reserve.
    #[must_use]
    pub fn used(&self) -> u64 {
        self.disk.borrow().used()
    }

    /// Whether an item was ever staged under `key`, also if it is gone.
    #[must_use]
    pub fn ever_held(&self, key: &Key) -> bool {
        self.disk.borrow().history.contains(key)
    }

    /// Removes a published item behind the store's back, and returns whether there was one.
    #[must_use]
    pub fn lose(&self, key: &Key) -> bool {
        self.disk.borrow_mut().published.remove(key).is_some()
    }
}

impl StorageHost for MemoryStorage {
    fn open<'a>(&'a self, area: &'a AreaId) -> StorageFuture<'a, Rc<dyn Storage>> {
        let storage: Rc<dyn Storage> = Rc::new(Self {
            area: area.clone(),
            ..self.clone()
        });
        Box::pin(std::future::ready(Ok(storage)))
    }
}

impl Harness for MemoryHost {
    fn open(&self) -> LocalFuture<'_, Result<Rc<dyn Storage>, String>> {
        let storage: Rc<dyn Storage> = Rc::new(self.storage());
        Box::pin(std::future::ready(Ok(storage)))
    }

    fn kill_after(&self, steps: u64) {
        self.disk.borrow_mut().fuse = Some(steps);
    }

    fn corrupt_next(&self, moment: Moment, prefix: &str) {
        self.disk.borrow_mut().corruption = Some((moment, prefix.to_owned()));
    }

    fn flip_bit<'a>(&'a self, key: &'a Key, byte: usize) -> LocalFuture<'a, Result<(), String>> {
        let mut disk = self.disk.borrow_mut();
        let target = disk
            .published
            .get_mut(key)
            .and_then(|bytes| bytes.get_mut(byte));
        let result = match target {
            Some(byte) => {
                *byte ^= 1;
                Ok(())
            }
            None => Err(format!("{key} holds no byte {byte}")),
        };
        Box::pin(std::future::ready(result))
    }
}

/// Locks that live as long as this value and its clones.
#[derive(Clone, Debug, Default)]
pub struct MemoryLocks {
    held: Rc<RefCell<BTreeSet<String>>>,
}

struct MemoryGuard {
    name: String,
    held: Rc<RefCell<BTreeSet<String>>>,
}

impl LockGuard for MemoryGuard {}

impl Drop for MemoryGuard {
    fn drop(&mut self) {
        self.held.borrow_mut().remove(&self.name);
    }
}

impl LockProvider for MemoryLocks {
    fn try_acquire<'a>(
        &'a self,
        name: &'a str,
    ) -> LocalFuture<'a, Result<Option<Box<dyn LockGuard>>, String>> {
        let free = self.held.borrow_mut().insert(name.to_owned());
        let guard: Option<Box<dyn LockGuard>> = free.then(|| {
            let guard: Box<dyn LockGuard> = Box::new(MemoryGuard {
                name: name.to_owned(),
                held: Rc::clone(&self.held),
            });
            guard
        });
        Box::pin(std::future::ready(Ok(guard)))
    }
}
