//! Host-neutral storage, digest, and lock traits, and the content-addressed store that is built on them.
//!
//! An adapter crate implements [`storage::Storage`], [`digest::Digest`], and [`lock::LockProvider`] for its host and proves them with [`conformance`]. Everything that decides whether bytes are right, complete, or visible is in [`store::ArtefactStore`] and so the same on every host.

pub mod conformance;
pub mod delivery;
pub mod digest;
pub mod inventory;
pub mod lock;
pub mod manifest;
pub mod memory;
pub mod probe;
pub mod storage;
pub mod store;
