//! Runs a job's five stages, chooses its components, recovers it, and is the only writer of its manifest (`A-162`).

pub mod adapters;
pub mod bundle;
pub mod components;
pub mod compute;
pub mod dispatch;
pub mod gate;
pub mod generator;
pub mod governor;
pub mod graph;
pub mod host;
pub mod inference;
pub mod job;
pub mod neural;
pub mod pipeline;
pub mod reconstruction;
pub mod recovery;
pub mod registry;
pub mod routing;
pub mod slots;
pub mod stereo;
pub mod supervisor;
mod survey;
pub mod watchdog;
pub mod worker;
