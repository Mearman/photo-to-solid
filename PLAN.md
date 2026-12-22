# Image-to-3D Printable Model System DAG Implementation Plan

architecture-sha256: d000b774f26a8df2b01b775d11a0c581e20f3d240d75d3bcb7637c14beeb9ace

This plan decomposes every normative claim (`A-001` through `A-036`) from `ARCHITECTURE.md` into 10 independently verifiable vertical-slice tasks arranged in a cycle-free directed acyclic graph (DAG). It is a planning document only; executing these tasks happens outside this documentation-only goal.

Expected parallel waves (`arch_plan.py order PLAN.md`): Wave 1 (`T-001 T-002`), Wave 2 (`T-003 T-004 T-005 T-006`), Wave 3 (`T-007`), Wave 4 (`T-008`), Wave 5 (`T-009 T-010`). Critical paths (6 tied paths, 5 waves): `T-001 -> T-006 -> T-007`, `T-002 -> T-006 -> T-007`, and `T-001 -> T-004 -> T-007`, each followed by `-> T-008 -> T-009` or `-> T-008 -> T-010`.

## Dependency Edge Rationale

Every `depends:` edge consumes a concrete output, interface, or gate from its upstream task:

- `T-003` depends on `T-001` to implement `ComputeBackend` and performance-governor types against the versioned core stage contracts and Rust workspace.
- `T-004` depends on `T-001` to host versioned stage contracts inside disposable workers, step down the shared `MemoryTier`/`QualityTier` contract on OOM, and persist content-addressed artefacts via the atomic digest-verified store contract.
- `T-005` depends on `T-001` (stage contracts and diagnostic artefact types).
- `T-006` depends on `T-001` (artefact bus and mesh/SDF types) and `T-002` (approved permissive kernel manifest excluding GPL/AGPL repair libraries).
- `T-007` depends on `T-001` (parametric IR contract types), `T-002` (weak-copyleft external-module licence gate), `T-004` (disposable worker cancellation, timeout, and fencing harness for the isolated B-rep CAD worker), and `T-006` (default `manifold-3d` fallback compiler and watertight gate).
- `T-008` depends on `T-001` (stage bus), `T-002` (approved UK/EU-clean model manifest), `T-003` (`ComputeBackend` and governor), `T-004` (disposable stage runner and offline store), `T-005` (calibrated input and masking stage), `T-006` (solidifying and printability stage), and `T-007` (deterministic 2D contour-to-CAD IR route).
- `T-009` depends on `T-001` (versioned stage contracts for drop-in replacement), `T-002` (training-dataset and weight UK/EU licence gate), `T-007` (grammar-constrained CAD IR compiler for execution-feedback RL rewards), and `T-008` (Phase 1 open modules retained as fallback).
- `T-010` depends on `T-003` (hardware-acceleration override trait and `wgpu`/CPU backends), `T-004` (OPFS/Web Worker and `mmap`/OS thread adapters), `T-007` (optional isolated B-rep CAD worker packaging), and `T-008` (complete Phase 1 pipeline wired end-to-end).

## Tasks

### T-001 Core stage contracts, atomic artefact bus, and Rust workspace
depends: -
implements: A-005 A-007 A-018 A-025
verify: cargo test --workspace --all-targets passes contract serialisation, pluggable stage-swap tests, and interrupted-write digest rejection tests, and cargo check --target wasm32-unknown-unknown succeeds for all core crates with zero browser-only or OS-only imports

Create the modular Rust workspace (`crates/core-contracts`, `crates/artefact-store`, `crates/orchestrator`) defining the five discrete pipeline stage traits (ingestion and masking, camera and scale calibration, geometry reconstruction, solidifying and printability verification, and export), the shared `MemoryTier`/`QualityTier` step-down enum contract (including the minimum CPU tier sentinel), immutable content-addressed artefact manifests with SHA-256 verification, and temporary-write-then-replace atomic commit logic. Verify pure compilation to both native host and `wasm32-unknown-unknown` targets with a mock stage-swap integration test proving a custom stage replaces a default stage with zero edits to neighbouring crates.

### T-002 UK/EU licence compliance gate and provenance manifest
depends: -
implements: A-014 A-015 A-016 A-034
verify: python3 scripts/check_licences.py --manifest manifests/deps.json --bundle dist/ exits 0 on approved permissive fixtures and exits non-zero when injected with a UK/EU-excluded weight, a GPL/AGPL binary, or a statically merged LGPL-2.1 kernel

Define the machine-readable licence and territory provenance manifest covering code crates, JavaScript/WASM packages, model weights, and training datasets. Build an automated checker that rejects UK/EU territory exclusions (including output/derivative restrictions), non-commercial default weights, any strong-copyleft component (GPL/AGPL) in default or optional bundles, and any weak-copyleft component (LGPL-2.1) lacking separate dynamic module isolation and required notice files (including LGPL-2.1 text and Open CASCADE Exception 1.0 prominent attribution).

### T-003 ComputeBackend abstraction, performance governor, and device-loss fallback
depends: T-001
implements: A-002 A-003 A-004 A-020 A-026
verify: cargo test -p compute-backend passes adapter-limit negotiation tests (128 MiB storage binding, missing shader-f16 FP32 widening) including physical iOS and Android mobile-browser runs, real-hardware dispatch checks confirming at least one concrete native accelerator backend per supported platform family and multi-core CPU work-stealing scheduling actually execute kernels with identical output parity, dynamic quality-tier downgrade tests with zero disabled capabilities, and fault-injected GPU/accelerator device-loss fallback to deterministic CPU execution from the last committed checkpoint

Implement the `ComputeBackend` trait with a portable `wgpu`/WGSL backend (explicitly negotiating `maxBufferSize`, `maxStorageBufferBindingSize`, and `shader-f16`, with chunked tensor tiling below 64 MiB), a deterministic CPU SIMD fallback backend, a multi-core CPU work-stealing scheduler, and at least one concrete native acceleration backend per supported platform family (Metal/MPS/CoreML on Apple, CUDA or Vulkan on desktop Linux/Windows, Vulkan on Android) behind the override trait sharing identical stage semantics. Implement the dynamic performance governor that scales grid resolution, precision, step count, tile size, and weight tier continuously against measured memory and compute budgets without hiding any capability, plus single-retry GPU device re-acquisition followed by CPU fallback on context loss.

### T-004 Disposable stage runtime and persistent storage adapters
depends: T-001
implements: A-006 A-017 A-019 A-021 A-027 A-035
verify: Automated desktop and physical iOS/Android mobile-browser Playwright plus native Rust fault-injection tests confirm worker termination reclaims heap memory between sequential stages, interrupted-write and un-flushed-crash tests on the OPFS, chunked IndexedDB (single-transaction manifest swap plus orphan-chunk cleanup), and native adapters reject torn writes and verify digests on read, quota-rejection preserves prior committed artefacts and enters storage-exhausted state, upstream/input/weight eviction names every missing item and re-runs from the earliest affected point, and native ENOSPC writes return errors without SIGBUS, simulated worker OOM plus whole-process/tab kill-and-relaunch against an unfinished persisted marker steps the tier down from the last checkpoint, and minimum-tier exhaustion halts cleanly without a crash loop, browser WebGPU `device.lost` injection inside a real worker falls back to CPU within the one-retry cap, and user cancellation or heartbeat timeout destroys the active worker (or cooperates and taints an un-terminable fallback thread under `A-006`) and clears uncommitted scratch files

Implement the stage execution harness and storage adapters satisfying `T-001` contracts: Origin Private File System (OPFS) synchronous access handles (with chunked IndexedDB fallback) plus disposable Web Workers terminated between stages for browsers, and memory-mapped (`mmap`) local files plus disposable helper subprocesses wherever the OS permits them (using in-process worker threads with cooperative cancellation only as the `A-006` degraded fallback on sandboxed mobile OSes). Wire deterministic recovery handlers for storage quota exhaustion/eviction, unexpected worker OOM crashes (stepping down governor tiers until minimum CPU tier), and cancellation or heartbeat timeouts (reclaiming uncommitted buffers before setting `cancelled` or `timed-out`).

### T-005 Input ingestion diagnostics, masking harness, and explicit scale calibration
depends: T-001
implements: A-011 A-022 A-036
verify: cargo test -p ingestion-calibration passes mixed corrupt/valid image batch tests producing per-image rejected and uncalibrated diagnostics without aborting valid images, confirms uncalibrated monocular depth never sets exported millimetre scale, rejects oversized decompression-bomb inputs and zero-valid-image batches, refuses invalid or conflicting calibration signals, blocks millimetre-labelled export and millimetre wall-thickness checks on uncalibrated jobs, and proves linear-measurement, ArUco/AprilTag fiducial scale bar, and native depth-prior ingest each hit under 1% error on synthetic calibrated fixtures

Implement image decoding and metadata ingestion producing structured per-image diagnostics (`rejected` for unreadable/corrupt inputs, `uncalibrated` for missing lens/scale metadata) while isolating bad files from healthy batch members. Implement the pluggable masking stage harness and explicit metric-scale solvers (user linear measurement along a major axis, ArUco/AprilTag `tag36h11` printed fiducial scale bar, and optional native calibrated depth-prior ingest contract), explicitly disallowing silent uncalibrated monocular depth from overriding exported millimetre dimensions.

### T-006 Permissive solid geometry engine, watertight gate, and printability analyser
depends: T-001 T-002
implements: A-009 A-012 A-013 A-028
verify: cargo test -p solid-engine and node tests/manifold-wasm.test.mjs verify closed SDF extraction, winding-number repair of intentionally open/non-manifold meshes, export blocking when repair fails or drops sub-voxel shells, accurate wall-thickness/overhang/component/stability reporting against known geometric test solids, 3MF/STL export via @jscad serializers, and clean pass of scripts/check_licences.py with zero GPL/AGPL deps

Integrate `manifold-3d` (Apache-2.0, `0.57 MiB` WASM / native `manifold`), `clipper2-wasm` (BSL-1.0, `0.20 MiB` WASM / native `Clipper2` or `countertype/clipper2-ts`), and `@jscad/3mf-serializer` plus `@jscad/stl-serializer` (MIT) behind the `T-001` solid-kernel contract. Implement canonical closed volumetric SDF/occupancy extraction to watertight two-manifold meshes, generalised/fast winding-number or flood-fill solidifying repair for open/non-manifold inputs, the mandatory pre-export watertight two-manifold topological gate (blocking printable export on unresolved defects and offering thickened-shell rebuild), and the deterministic printability report (minimum wall thickness, overhangs, stray components, and static base-contact stability).

### T-007 Grammar-constrained parametric CAD IR and isolated optional B-rep worker
depends: T-001 T-002 T-004 T-006
implements: A-010 A-023 A-029
verify: cargo test -p cad-ir passes fuzz/rejection tests proving arbitrary script text cannot execute, executes deterministic 2D contour-to-IR extrusion via imagetracerjs/clipper2-wasm/manifold-3d, verifies bounded grammar repair handles degenerate IR and runtime OCCT crashes by surfacing failing-feature diagnostics and requiring explicit user selection before any organic watertight fallback, confirms scripts/check_licences.py passes with replicad-opencascadejs dynamically isolated outside the main bundle, exercises CAD worker cancellation, timeout, lost-reply manifest reconciliation, and stale-commit fencing rejection, and verifies fallback to 3MF/STL when the B-rep worker is disabled or its WASM fetch fails offline

Design and implement the typed, grammar-constrained CAD intermediate representation (sketch profiles, Boolean operations, feature dimensions, zero arbitrary script `eval`/`exec`) plus the deterministic 2D contour vectoriser (`imagetracerjs` Unlicense or clean-room Marching Squares feeding `clipper2-wasm` and `manifold-3d`). Implement bounded grammar-constrained repair retries that surface failing feature diagnostics and hand off calibrated inputs to the organic watertight path on exhaustion (requiring explicit user confirmation before accepting organic fallback). Package `replicad` (MIT) plus `replicad-opencascadejs` (LGPL-2.1, `21.88 MiB` single-threaded WASM) or dynamically linked native OCCT as a lazily loaded, replaceable external worker carrying LGPL-2.1 and OCCT Exception 1.0 notices.

### T-008 Unified multi-image dispatcher, offline cache, and Phase 1 open modules
depends: T-001 T-002 T-003 T-004 T-005 T-006 T-007
implements: A-008 A-024 A-030 A-033
verify: End-to-end integration tests with network disabled and local mock fixtures verify 1-image, sparse-view, dense overlapping, multi-view parametric, and hybrid organic-plus-parametric routing with accurate measured-vs-inferred surface tags, confirm offline execution of cached neural and deterministic routes with exact missing-weight IDs surfaced for uncached stages, reject HTTP 5xx, captive-portal HTML, and truncated/digest-mismatched downloads without caching, confirm licence gate rejects Hunyuan/FlashVDM/TripoSG/Llama-3.2-Vision/RMBG/DUSt3R/MASt3R/CAD-Recode/cadrille/Pixal3D, and smoke-test clean-licence adapters for ormbg/BiRefNet_lite, WebSfM, TripoSR, TRELLIS v1 (+ optional MDT-dist), and optional LINO-UniPS

Build the unified `1..N`-image geometry dispatcher routing dense overlapping photos to measurement-first reconstruction (`WebSfM` MIT), small photo sets to sparse-view conditioned generation (Phase 1 interim fallback: calibrated visual-hull silhouette carving or primary-view `TripoSR`/`TRELLIS v1` with secondary-view silhouette/scale check and explicit `inferred` tags until Phase 2 custom weights land), and single photos to organic generation (`TripoSR` MIT `485 MB` int8, `TRELLIS v1` MIT `2.10 GB` plus optional `MDT-dist` Apache-2.0 `1.42 GB`), deterministic 2D contour CAD, or optional `LINO-UniPS` MIT relief photometric stereo, attaching measured-versus-inferred provenance labels to every surface region. Wire `ormbg` (Apache-2.0 `44 MB` int8) as zero-caveat default matting alongside click-guided `SAM 2.1 tiny` (Apache-2.0), gating `BiRefNet_lite` (MIT `114.5 MB` fp16) behind cleared legal review and click-guided `SAM 2.1 tiny` (Apache-2.0), plus full offline registry-outage resilience executing cached weights and deterministic routes while reporting exact missing weight identifiers.

### T-009 Custom compact sparse-view and real-photo CAD model pipeline
depends: T-001 T-002 T-007 T-008
implements: A-031
verify: Reproducible training/evaluation harness validates dataset licence manifests (zero NC or EU/UK-excluded sources), produces benchmarked INT4 quantised artefacts under 250 MB for mobile tiers behind T-001 stage contracts, reports single-view and multi-view real-photo CAD compilation validity and IoU against held-out printed-object photo sets, and verifies Phase 1 open modules remain active whenever custom tier quality gates are not met

Build the reproducible clean-data training, distillation, execution-feedback reinforcement learning, and INT4 quantisation pipeline targeting Phase 2 and Phase 3 custom compact models behind identical `T-001` stage contracts: (1) a sub-250 MB INT4 sparse-view grounded organic SDF generator alongside higher-fidelity desktop/native tiers, and (2) a real-photo grammar-constrained parametric CAD decoder trained on commercially clean datasets (for example `ADSKAILab/Zero-To-CAD` Apache-2.0 plus owned real-photo captures) with `T-007` IR compilation rewards to close the synthetic-to-real invalidity gap. Enforce licence auditing via `T-002` and automatic fallback retention to `T-008` Phase 1 modules whenever candidate checkpoints fail quality or size thresholds.

### T-010 Thin PWA, Tauri v2, and UniFFI host shells with capability-parity suite
depends: T-003 T-004 T-007 T-008
implements: A-001 A-032
verify: Automated end-to-end parity suite running the identical job fixture matrix across desktop browser PWA, mobile browsers on physical iOS and Android devices (including CPU fallback), Tauri v2 desktop build, and UniFFI Swift/Kotlin mobile harness asserts identical user-visible capability availability, export gating, printability report schema, and offline diagnostic behaviour, plus zero core-logic duplication outside the Rust workspace

Wrap the compiled Rust core with thin platform shells: a Progressive Web App (TypeScript/PWA) for desktop and mobile browsers, a Tauri v2 shell for desktop OSes, and UniFFI-generated Swift and Kotlin bindings for iOS and Android exposing optional ARKit/ARCore depth/pose priors and native filesystem/accelerator hooks. Verify cross-target capability parity across desktop browser, mobile browser, and native builds so constrained hosts adjust only speed and quality parameters via `T-003`, never hiding or removing capabilities, with PWA delivery remaining usable independently of native app-store packaging.
