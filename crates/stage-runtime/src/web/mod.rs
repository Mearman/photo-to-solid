//! Browser hosts. The orchestrator runs in a dedicated worker, and each stage in a worker that this one starts and terminates (`A-058`).

pub mod boundary;
pub mod host;
pub mod memory;
pub mod page;
mod queue;

use std::rc::Rc;

use orchestrator::worker::{Memory, Workshop};
use store_web::storage::WebStorage;

/// Keeps a log of what the runtime does.
pub trait Recorder {
    /// Adds a line. The caller waits for the future, so a test can hold the runtime at the line.
    fn note<'a>(&'a self, line: &'a str) -> core_contracts::LocalFuture<'a, ()>;
}

/// A recorder that keeps nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unrecorded;

impl Recorder for Unrecorded {
    fn note<'a>(&'a self, _: &'a str) -> core_contracts::LocalFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// What a worker builds for itself.
pub struct Parts {
    /// The storage.
    pub storage: WebStorage,
    /// The stages and the decoder.
    pub workshop: Workshop,
    /// Where working memory comes from.
    pub memory: Rc<dyn Memory>,
}

/// The name of the lock that a boundary's worker holds for as long as it lives. The browser says nothing when a worker dies, but it releases the locks of a dead one.
fn life_lock(instance: &str, boundary: u64) -> String {
    format!("life-{instance}-{boundary}")
}
