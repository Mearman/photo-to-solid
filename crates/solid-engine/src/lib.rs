//! Turns fields and relief normals into printable solids: extraction, repair, the topological gate, the printability report, and the 3MF and STL writers.
//!
//! Everything here is clean-room Rust, whose records are in `PROVENANCE.md`. Nothing depends on the platform, and no result depends on time or chance.

pub mod analysis;
pub mod components;
pub mod export;
pub mod extraction;
pub mod gate;
pub mod mesh;
pub mod number;
pub mod predicates;
pub mod provenance;
pub mod relief;
pub mod repair;
pub mod settings;
pub mod sidecar;
pub mod slivers;
pub mod spatial;
pub mod stage;
pub mod stl;
pub mod threemf;
pub mod vector;
pub mod work;
