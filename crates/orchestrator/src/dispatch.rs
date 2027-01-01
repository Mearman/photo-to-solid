//! Sends each kernel to the first enabled backend that registers it (`A-056`).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use core_contracts::component::{BackendError, BackendRank, ComputeBackend};

/// The kernels that a backend may run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Every kernel that it registers. For the CPU, which is the reference, and for tests that force a backend on.
    All,
    /// Only these, which its gate has compared (`A-037`, `A-080`).
    Only(BTreeSet<String>),
}

struct Entry {
    backend: Rc<dyn ComputeBackend>,
    kernels: BTreeSet<String>,
    lost: bool,
}

/// The backends of one worker in the order of `A-056`.
#[derive(Default)]
pub struct Dispatcher {
    entries: RefCell<Vec<Entry>>,
    unavailable: RefCell<Vec<(String, BackendError)>>,
}

impl Dispatcher {
    /// Adds a backend with the kernels that `permission` leaves it.
    pub fn add(&self, backend: Rc<dyn ComputeBackend>, permission: &Permission) {
        let registered = backend.kernels().into_iter();
        let kernels = registered.filter(|kernel| match permission {
            Permission::All => true,
            Permission::Only(allowed) => allowed.contains(kernel),
        });
        let entry = Entry {
            kernels: kernels.collect(),
            backend,
            lost: false,
        };
        let mut entries = self.entries.borrow_mut();
        let rank = entry.backend.device().rank;
        let at = entries.partition_point(|other| other.backend.device().rank <= rank);
        entries.insert(at, entry);
    }

    /// Notes a backend that did not initialise. It counts as not enabled, so its kernels go to the next one.
    pub fn unavailable(&self, id: &str, error: BackendError) {
        self.unavailable.borrow_mut().push((id.to_owned(), error));
    }

    /// Every backend that did not initialise, with its error.
    #[must_use]
    pub fn failures(&self) -> Vec<(String, BackendError)> {
        self.unavailable.borrow().clone()
    }

    /// The backend that runs `kernel`, or `None` if none that is enabled registers it.
    #[must_use]
    pub fn route(&self, kernel: &str) -> Option<Rc<dyn ComputeBackend>> {
        let entries = self.entries.borrow();
        let mut able = entries.iter().filter(|entry| !entry.lost);
        let found = able.find(|entry| entry.kernels.contains(kernel));
        found.map(|entry| Rc::clone(&entry.backend))
    }

    /// Whether a backend other than the CPU is enabled.
    #[must_use]
    pub fn has_device(&self) -> bool {
        let entries = self.entries.borrow();
        let mut devices = entries
            .iter()
            .filter(|entry| entry.backend.device().rank != BackendRank::Cpu);
        devices.any(|entry| !entry.lost && !entry.kernels.is_empty())
    }

    /// The first enabled device whose identifier is among `ids`.
    #[must_use]
    pub fn device_among(&self, ids: &BTreeSet<String>) -> Option<String> {
        let entries = self.entries.borrow();
        let mut devices = entries
            .iter()
            .filter(|entry| !entry.lost && entry.backend.device().rank != BackendRank::Cpu)
            .map(|entry| entry.backend.info().id);
        devices.find(|id| ids.contains(id))
    }

    /// Leaves only the CPU for the rest of the stage (`A-020`, `A-002`).
    pub fn keep_cpu(&self) {
        for entry in self.entries.borrow_mut().iter_mut() {
            entry.lost |= entry.backend.device().rank != BackendRank::Cpu;
        }
    }

    /// Enables every backend again for the next stage.
    pub fn next_stage(&self) {
        for entry in self.entries.borrow_mut().iter_mut() {
            entry.lost = false;
        }
    }
}
