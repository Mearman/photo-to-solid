//! Native hosts.

pub mod helper;
pub mod host;
pub mod measure;
pub mod memory;
pub mod meter;
mod os;
mod wire;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use orchestrator::worker::{Memory, Workshop};
use store_native::storage::NativeStorage;

/// Keeps a log of what the runtime does. A test build gives one, and a shell may too.
pub trait Recorder: Send + Sync {
    /// Adds a line.
    fn note(&self, line: &str);
}

/// A recorder that keeps nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unrecorded;

impl Recorder for Unrecorded {
    fn note(&self, _: &str) {}
}

/// What one boundary, or the orchestrator, builds for itself. Nothing in it is shared with another thread.
pub struct Parts {
    /// The storage.
    pub storage: NativeStorage,
    /// The stages and the decoder.
    pub workshop: Workshop,
    /// Where working memory comes from.
    pub memory: Rc<dyn Memory>,
}

/// Builds the parts of a boundary. The number counts the bytes that the boundary's memory holds: a provider adds to it when it allocates and subtracts once the memory is really released.
pub type Build = Arc<dyn Fn(Arc<AtomicU64>) -> Parts + Send + Sync>;
