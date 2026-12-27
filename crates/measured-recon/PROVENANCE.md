# Provenance of `measured-recon`

Two kinds of code in this crate have an origin that has to be shown. The rest is written for this project.

## Ported code

`src/bundle.rs`, `src/linear.rs`, `src/registration.rs`, `src/resection.rs`, `src/tracks.rs`, `src/two_view.rs`, and `src/sift.rs` are ported from [WebSfM 1.2.0](https://github.com/fdahle/websfm/tree/8318badec6620c9a6dfe1b800829871d4489b05a), as the head of each file says. Its MIT licence is in [`LICENSE-WEBSFM`](LICENSE-WEBSFM).

## Clean-room code

The graph-cut segmenter in `src/segment` is written from published methods. Its record is [`clean-room.json`](clean-room.json).
