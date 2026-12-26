//! The host probe of native applications (`A-003`).

#![cfg(not(target_family = "wasm"))]

mod memory;
mod system;

use std::rc::Rc;
use std::time::Instant;

use core_contracts::LocalFuture;
use orchestrator::compute::Clock;
use orchestrator::governor::HostProbe;

#[cfg(target_os = "android")]
pub use memory::ActivityManager;
pub use memory::free_memory;
pub use system::operating_system;

/// The time since the clock was made.
#[derive(Clone, Copy, Debug)]
pub struct MonotonicClock(Instant);

impl MonotonicClock {
    /// Starts at 0.
    #[must_use]
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn milliseconds(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1e3
    }
}

/// Measures the throughput of a backend in multiply-accumulate operations per second.
pub type Throughput = Rc<dyn Fn() -> LocalFuture<'static, Option<u64>>>;
/// Reads the free memory in bytes.
pub type FreeMemory = Rc<dyn Fn() -> Option<u64>>;

/// The probes of this host.
#[derive(Clone)]
pub struct NativeProbe {
    memory: FreeMemory,
    throughput: Throughput,
}

impl NativeProbe {
    /// Reads the operating system's own figure for memory, and measures with `throughput`.
    #[cfg(not(target_os = "android"))]
    #[must_use]
    pub fn new(throughput: Throughput) -> Self {
        Self::with(Rc::new(free_memory), throughput)
    }

    /// Asks the application's `ActivityManager` for memory, and measures with `throughput`.
    #[cfg(target_os = "android")]
    #[must_use]
    pub fn new(manager: ActivityManager, throughput: Throughput) -> Self {
        Self::with(Rc::new(move || manager.free_memory()), throughput)
    }

    /// Takes both figures from the caller.
    #[must_use]
    pub const fn with(memory: FreeMemory, throughput: Throughput) -> Self {
        Self { memory, throughput }
    }
}

impl HostProbe for NativeProbe {
    fn free_memory(&self) -> Option<u64> {
        (self.memory)()
    }

    fn throughput(&self) -> LocalFuture<'_, Option<u64>> {
        (self.throughput)()
    }

    fn is_mobile(&self) -> bool {
        cfg!(any(target_os = "ios", target_os = "android"))
    }
}
