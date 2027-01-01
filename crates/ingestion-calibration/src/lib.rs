//! Image ingestion, the click-guided masking harness, and scale calibration.
//!
//! [`ingestion::Ingestion`] and [`calibration::Calibration`] are the first two stages of the pipeline, and [`decode::Decoder`] is what a host's isolated decoder runs. Which boundary decodes an image is the host's choice (`A-114`), so nothing here knows whether it runs in a process, a browser worker, or a thread.

pub mod calibration;
pub mod conditions;
pub mod decode;
pub mod focal;
pub mod geometry;
pub mod header;
pub mod ingestion;
pub mod masking;
pub mod metadata;
pub mod priors;
pub mod sensor_frames;
pub mod settings;
pub mod signals;
pub mod solver;
pub mod support;
pub mod targets;
