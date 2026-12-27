# Clean-room records of the solid engine

Each record names a component of this crate, the files that hold it, and what was read before it was written.

## Writers

- Directory: `src`
- Entry point: `src/export.rs::write_file`
- Source files: `src/export.rs`, `src/stl.rs`, `src/threemf.rs`, `src/sidecar.rs`, `src/components.rs`, `src/stage.rs`
- Sources consulted: the [3MF Core Specification](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md) (its own open specification licence), the Library of Congress page on [STL_binary](https://www.loc.gov/preservation/digital/formats/fdd/fdd000505.shtml) (public domain), and the interfaces of the crates `zip` and `quick-xml` (MIT)
- Confirmation: the sources above are all that was consulted, and none was copyleft code

## Extraction

- Directory: `src`
- Entry point: `src/extraction.rs::extract`
- Source files: `src/extraction.rs`, `src/mesh.rs`, `src/work.rs`, `src/settings.rs`, `src/lib.rs`
- Sources consulted: no source code; the split of a cube into six tetrahedra round a diagonal and the marching of tetrahedra are textbook geometry
- Confirmation: the sources above are all that was consulted, and none was copyleft code

## Repair

- Directory: `src`
- Entry point: `src/repair.rs::repair`
- Source files: `src/repair.rs`, `src/provenance.rs`, `src/spatial.rs`, `src/vector.rs`
- Sources consulted: no source code; the solid angle of a triangle after Van Oosterom and Strackee, "The Solid Angle of a Plane Triangle" (1983), and the nearest point of a triangle after section 5.1.5 of Ericson, "Real-Time Collision Detection" (2004), both as formulas
- Confirmation: the sources above are all that was consulted, and none was copyleft code

## Sliver removal

- Directory: `src`
- Entry point: `src/slivers.rs::tidy`
- Source files: `src/slivers.rs`, `src/vector.rs`
- Sources consulted: no source code; the edge collapse with the link condition and the edge flip are textbook operations on a triangle mesh
- Confirmation: the sources above are all that was consulted, and none was copyleft code

## Ray casting

- Directory: `src`
- Entry point: `src/analysis.rs::analyse`
- Source files: `src/analysis.rs`, `src/spatial.rs`, `src/vector.rs`
- Sources consulted: no source code; the intersection of a line and a triangle by Cramer's rule and the convex hull by Andrew's monotone chain are textbook geometry
- Confirmation: the sources above are all that was consulted, and none was copyleft code

## Self-intersection test

- Directory: `src`
- Entry point: `src/gate.rs::judge`
- Source files: `src/gate.rs`, `src/predicates.rs`, `src/number.rs`, `src/spatial.rs`
- Sources consulted: no source code; the exact sums and products of floating-point numbers after Shewchuk, "Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates" (1997), as theorems
- Confirmation: the sources above are all that was consulted, and none was copyleft code

## Normal integration

- Directory: `src`
- Entry point: `src/relief.rs::relief`
- Source files: `src/relief.rs`
- Sources consulted: no source code; iteratively reweighted least squares and conjugate gradients with a diagonal preconditioner are textbook methods. `BiNI` (GPL-3.0) was not read
- Confirmation: the sources above are all that was consulted, and none was copyleft code
