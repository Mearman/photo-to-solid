//! Versioned contracts between the pipeline stages, their components, and the artefacts that they exchange.
//!
//! Nothing here performs input or output: stages reach storage, models, and progress reporting through [`stage::StageContext`], and every asynchronous call returns a [`LocalFuture`], so one contract serves a browser worker and a native process.

use std::future::Future;
use std::pin::Pin;

pub mod artefact;
pub mod choices;
pub mod component;
pub mod ladder;
pub mod limits;
pub mod model_slot;
pub mod names;
pub mod schema;
pub mod stage;
pub mod version;

/// A boxed future without a `Send` bound, because browser hosts resolve theirs on the thread that made them.
pub type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;
