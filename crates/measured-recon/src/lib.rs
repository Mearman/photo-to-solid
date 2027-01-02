//! Shapes from photographs without a neural network: measured reconstruction, silhouette carving, and the weight-free segmenter, inflation, and photometric stereo.
//!
//! Registration and the dense stages are ported from WebSfM 1.2.0, copyright (c) 2026 Felix Dahle, MIT licence, whose text is in `LICENSE-WEBSFM`. Each file that holds ported code says so.

pub mod bundle;
pub mod camera;
pub mod components;
pub mod dense;
pub mod depth_maps;
pub mod fusion;
pub mod hull;
pub mod inflate;
pub mod linear;
pub mod matching;
pub mod photometric;
pub mod placing;
pub mod ply;
pub mod priors;
pub mod registration;
pub mod resection;
pub mod segment;
pub mod sift;
pub mod silhouette;
pub mod small_set;
pub mod support;
pub mod tracks;
pub mod two_view;
pub mod views;
pub mod work;
