# Provenance of `measured-recon`

Two kinds of code have an origin that has to be shown. The rest is written for this project.

## Ported code

Code in these files is ported from [WebSfM 1.2.0](https://github.com/fdahle/websfm/tree/8318badec6620c9a6dfe1b800829871d4489b05a), as the head of each file says or, for a kernel, the comment on it:

- in this crate: `src/bundle.rs`, `src/depth_maps.rs`, `src/fusion.rs`, `src/linear.rs`, `src/ply.rs`, `src/registration.rs`, `src/resection.rs`, `src/sift.rs`, `src/tracks.rs`, and `src/two_view.rs`
- in `crates/compute-backend`: the plane-cost kernel, in `src/cpu/stereo.rs`, `src/gpu/steps.wgsl`, and `src/gpu/steps.ptx`

Its MIT licence is in [`LICENSE-WEBSFM`](LICENSE-WEBSFM), and every bundle carries that text.

## Clean-room code

The graph-cut segmenter in `src/segment` is written from published methods. Its record is [`clean-room.json`](clean-room.json).
