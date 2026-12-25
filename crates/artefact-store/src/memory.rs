//! In-memory implementations of the host traits for tests, with the faults that the conformance suite injects.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use core_contracts::LocalFuture;

use crate::conformance::{Harness, Moment};
use crate::lock::{LockGuard, LockProvider};
use crate::storage::{Key, Publication, StagedId, Storage, StorageError, StorageFuture};

#[derive(Debug)]
struct Staged {
    key: Key,
    bytes: Vec<u8>,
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

    fn stage<'a>(&'a self, key: &'a Key) -> StorageFuture<'a, StagedId> {
        self.with(|disk| {
            if disk.step() == Step::Torn {
                return Err(killed());
            }
            let staged = StagedId(disk.next);
            disk.next += 1;
            let item = Staged {
                key: key.clone(),
                bytes: Vec::new(),
            };
            disk.staged.insert(staged, item);
            Ok(staged)
        })
    }

    fn append<'a>(&'a self, staged: StagedId, bytes: &'a [u8]) -> StorageFuture<'a, ()> {
        self.with(|disk| {
            let step = disk.step();
            let key = staged_item(disk, staged)?.key.clone();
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
        self.with(|disk| Ok(disk.published.get(key).cloned()))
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
        }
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
