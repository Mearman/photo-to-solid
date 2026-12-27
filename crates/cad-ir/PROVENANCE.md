# Clean-room records of the parametric crate

Each record names a component of this crate, the files that hold it, and what was read before it was written.

## Contour tracer

- Directory: `src/contour`
- Entry point: `src/contour/mod.rs::trace`
- Source files: `src/contour/mod.rs`
- Sources consulted: no source code; the sixteen cases of Marching Squares, the test of the centre for two opposite corners, and the simplification of a line by its farthest point are textbook geometry. `esm-potrace-wasm` (GPL-2.0) was not read
- Confirmation: the sources above are all that was consulted, and none was copyleft code
