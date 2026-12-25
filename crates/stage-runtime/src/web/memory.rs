//! Working memory of a stage in the WebAssembly memory of its own worker, which goes when the worker does.

use core_contracts::names::MemoryKind;
use core_contracts::stage::Allocation;
use orchestrator::pipeline::heap;
use orchestrator::worker::Memory;

/// Heap memory. A module that cannot grow its memory reports it, and does not trap.
#[derive(Clone, Copy, Debug, Default)]
pub struct WebMemory;

impl Memory for WebMemory {
    fn allocate(&self, kind: MemoryKind, bytes: u64) -> Option<Box<dyn Allocation>> {
        heap(kind, bytes)
    }
}
