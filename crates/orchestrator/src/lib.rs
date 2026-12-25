//! Runs a job's five stages, chooses its components, and is the only writer of its manifest (`A-162`).

pub mod components;
mod context;
pub mod job;
pub mod pipeline;
