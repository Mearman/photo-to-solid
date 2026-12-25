//! Working memory that goes back to the operating system when it is dropped.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use core_contracts::names::MemoryKind;
use core_contracts::stage::Allocation;
use memmap2::MmapMut;
use orchestrator::worker::Memory;

/// Heap memory of one boundary. Each allocation is a mapping of its own, so nothing that a stage frees stays with the process's allocator, also where the stage runs in a thread (`A-006`).
#[derive(Clone, Debug, Default)]
pub struct HostMemory {
    held: Arc<AtomicU64>,
}

impl HostMemory {
    /// Counts what it holds in `held`.
    #[must_use]
    pub const fn new(held: Arc<AtomicU64>) -> Self {
        Self { held }
    }
}

struct Block {
    map: Option<MmapMut>,
    bytes: u64,
    held: Arc<AtomicU64>,
}

impl Allocation for Block {
    fn bytes(&mut self) -> Option<&mut [u8]> {
        self.map.as_deref_mut()
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        drop(self.map.take());
        self.held.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}

impl Memory for HostMemory {
    /// Only heap memory. The adapters of native libraries and accelerators bring providers of their own.
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        if kind != MemoryKind::Heap {
            return None;
        }
        let map = match usize::try_from(bytes).ok()? {
            0 => None,
            length => Some(MmapMut::map_anon(length).ok()?),
        };
        self.held.fetch_add(bytes, Ordering::SeqCst);
        Some(Box::new(Block {
            map,
            bytes,
            held: Arc::clone(&self.held),
        }))
    }
}
