# Image-to-3D Printable Model System Architecture

## Purpose and Scope

This document specifies the implementation-agnostic architecture and the technology-specific realisation for a modular system that turns one or more photographs of an object into a solid, 3D-printable model (organic meshes and/or parametric mechanical parts) across desktop browsers, mobile browsers, and native installed applications. It is a design document only: no application source code, package installation, model weight download, or model execution is part of this artefact.

Normative requirements are written as uniquely identified, single-statement, falsifiable claims (`A-001` through `A-036`). Claims `A-001` through `A-024` belong strictly to the implementation-agnostic core architecture and name no programming languages, libraries, operating systems, browser APIs, file-format brands, model product names, or cloud vendors. Claims `A-025` through `A-032` belong to the dedicated technology-specific realisation section. A companion DAG implementation plan (`PLAN.md`) pins this file's SHA-256 digest and traces every claim to a verifiable vertical-slice task.

## Requirements and Constraints

The design answers the following fixed requirements stated by the user in this thread, alongside empirical constraints audited across 115 read papers and live read-only ecosystem metadata stored under `` (dated 22 December 2026):

- **Organic and parametric solids from 1 or more images:** The system must generate both organic 3D-printable solids and parametric mechanical solids from either a single image or multiple images of an object. Source: user request in this thread.
- **Desktop and mobile in-browser execution:** The system must execute inside desktop and mobile web browsers using GPU compute where available and CPU compute fallback otherwise. Source: user request in this thread.
- **Native installed application leveraging native resources:** The system must also ship as a native installed application able to exploit native memory, multi-core CPU, GPU matrix units, neural accelerators, and optional native capture hardware. Source: user request in this thread.
- **Performance gates speed versus quality, not capability:** Resource-constrained hosts may reduce speed or fidelity parameters, never hide or drop user-facing capabilities. Source: user request in this thread.
- **Non-monolithic modularity:** Execution must be decomposed into replaceable stages with isolated memory boundaries and narrow versioned contracts. Source: user request in this thread.
- **Unconstrained clean-slate scope:** No component is limited to pre-existing libraries or models; custom-trained models, custom intermediate representations, custom runtimes, and custom geometry kernels are in scope alongside open components. Source: user request in this thread.
- **UK and EU clean licensing:** The system targets a user likely located in the UK or EU and prohibits territory-excluded dependencies (for example Hunyuan3D 2.x, FlashVDM, TripoSG EU provenance risk, UltraShape 1.0, Spe3DUp, and Llama 3.2 Vision EU multimodal bans), non-commercial default code modules, model weights, or training datasets, strong-copyleft code in any default or optional bundle, and unisolated weak-copyleft code. Source: user brief and `updated-notes/Image-to-3D Printing in the Browser.md`.
- **Empirical feasibility baseline (not independently benchmarked here):** All paper metrics, browser limits, bundle sizes, and licence findings derive from read-only audits in `updated-notes/` and `audit/`. Because no models were run or downloaded, unmeasured device performance claims carry explicit conservative fallbacks.

## Implementation-Agnostic Architecture

This section defines core behavioural invariants, architectural decisions, and failure-mode contracts independent of any chosen programming language, runtime, library, OS, browser API, or model product. Each architectural decision records `rejected-alternatives:`, `rationale:`, and `reopen-trigger:`.

### Capability Parity, Compute Backends, and Resource Governor

- A-001: Desktop browser, mobile browser, and native installed deployment targets expose the identical set of user-visible reconstruction, calibration, printability-verification, and export capabilities.
  - evidence: User constraint ("desktop and mobile in-browser", "performance should gate speed vs quality not capability", and "also be a native installed application").
- A-002: Every deployment target executes the complete reconstruction pipeline on a deterministic CPU fallback backend whenever GPU compute is unavailable or unusable.
  - evidence: Real-world browser photogrammetry and generation ports already document device-loss and missing-operator CPU fallbacks in `updated-notes/Multi-View Object Reconstruction for 3D Printing.md` (WebSfM `v1.1.0` CPU depth fallback) and `updated-notes/Browser and On-Device 3D Models.md` (single-stage CPU execution when GPU ops are absent).
  - fallback: Execute CPU compute at the lowest performance-governor resolution and precision tier with explicit progress and estimated-duration reporting; no capability is removed.
- A-003: The performance governor adapts runtime quality parameters (grid resolution, numerical precision, sampling step count, tile size, and model weight tier) to measured host memory and compute budgets instead of disabling capabilities on constrained hosts.
  - rejected-alternatives: Disabling multi-view reconstruction, parametric decoding, or high-detail generation on mobile hosts; shipping a single fixed desktop memory profile that crashes constrained devices.
  - rationale: Capability parity requires scaling fidelity and latency continuously inside available memory and buffer limits rather than gating features by device class.
  - reopen-trigger: If a minimum-tier quality floor proves mathematically incapable of producing a valid closed solid inside mobile tab memory ceilings.
  - evidence: `updated-notes/Browser and On-Device 3D Models.md` documents mobile storage-binding limits (41% of Android reports reach 1 GiB) and 4 GiB 32-bit addressable ceilings requiring tiled execution and resolution scaling.
- A-004: Native installed hosts consume the identical core stage contracts as browser hosts through an optional hardware-acceleration override interface so native memory mapping, multi-core scheduling, neural accelerators, and local depth or camera-pose sensors accelerate execution without altering pipeline semantics.
  - rejected-alternatives: Maintaining separate divergent browser and native codebases; locking native applications to the lowest-common-denominator browser compute ceiling.
  - rationale: One core contract prevents semantic drift across targets while allowing installed applications to unlock larger memory, parallel throughput, and dedicated hardware accelerators.
  - reopen-trigger: If a native-only capability cannot be expressed as an equivalent lower-speed or user-calibrated browser stage under `A-001`.
  - evidence: User constraint ("also be a native installed application" able to "leverage resources better") paired with `updated-notes/Printable Watertight Mesh Production.md` (native device depth sensors supply optional metric priors without blocking fiducial calibration elsewhere).

### Modular Stage Pipeline, Isolation, and Replaceable Contracts

- A-005: The system decomposes execution into discrete pipeline stages (ingestion and masking, camera and scale calibration, geometry reconstruction, solidifying and printability verification, and export) exchanging only versioned, immutable, content-addressed artefacts through a persistent local artefact store.
  - rejected-alternatives: A single monolithic end-to-end process keeping all intermediate tensors, point clouds, and meshes live in shared process memory; ephemeral non-persisted inter-stage hand-offs (prevent crash recovery and tier step-down from completed checkpoints); a mutable path-keyed store (risks stale reads and silent partial overwrites between stages); finer per-operator process boundaries (multiply serialisation overhead without isolating heavy peak allocations) or coarser merged stages (combine incompatible memory peaks inside one worker).
  - rationale: Monolithic execution prevents stage-level checkpointing, blocks independent replacement of models or kernels, and compounds peak memory above mobile and 32-bit ceilings.
  - reopen-trigger: If inter-stage serialisation overhead exceeds 15% of total wall-clock reconstruction time on a benchmark multi-view job (12 photos at 12 megapixels, default balanced quality tier, measured on desktop and mid-range mobile hosts); a breach reopens only the persistence hand-off mechanism, not stage isolation.
  - evidence: `updated-notes/Browser and On-Device 3D Models.md` shows multi-stage 3D pipelines totalling over 4 GB can only stay within 4 GiB addressable memory by loading and releasing one stage at a time.
- A-006: Each heavy pipeline stage executes inside a dedicated disposable memory boundary that is torn down and reclaimed upon stage completion before the next heavy stage allocates working memory.
  - evidence: `updated-notes/Browser and On-Device 3D Models.md` records memory-retention and 32-bit heap exhaustion failures (for example single-process remeshing exhausting 4 GiB heaps on large subjects) when sequential stages share one allocator.
  - fallback: If a host cannot isolate sub-stages into separate OS processes or workers, run sequential in-process execution with explicit allocator destruction between stages and drop the performance governor down one memory tier.
- A-007: Every segmenter, calibration solver, reconstruction model, inference runtime, parametric compiler, solid kernel, printability analyser, exporter, and compute backend binds behind a versioned stage contract, with intermediate representations defined by versioned artefact schemas, so custom-trained or clean-room components conforming to the same major contract and schema versions replace pre-existing components without modifying adjacent stages.
  - rejected-alternatives: Tightly coupling orchestration logic to one specific pretrained model family or one third-party geometry library API; dynamically loading arbitrary runtime-discovered plugins across an unstable ABI (increases packaging complexity, security surface, and cross-target verification cost compared with versioned compile-time stage traits plus isolated optional workers).
  - rationale: The user explicitly left clean-slate custom components in scope, and audited models churn rapidly across quality, size, and licence terms.
  - reopen-trigger: Never for core stage boundaries; revisit individual contract fields only when a new geometry representation requires a major version bump.
  - evidence: `updated-notes/Image-to-3D Printing in the Browser.md` documents frequent licence reversals and replacements across matting, multi-view, generative, and CAD layers, requiring clean swappability.

### Geometry Reconstruction, Parametric IR, Scale, and Printability

- A-008: A unified multi-image geometry dispatcher selects measurement-first reconstruction from dense overlapping photos, sparse-view conditioned generation from a small photo set, or single-image generation from one photo while tagging each surface region as measured or inferred.
  - rejected-alternatives: Treating all multi-image inputs through single-image view hallucination; silently mixing invented rear geometry with measured front surfaces without provenance labels.
  - rationale: Measured reconstruction preserves dimensional truth from real photographs whereas generative completion invents unseen regions; users printing functional parts must know which faces rest on evidence.
  - reopen-trigger: If a unified learned model demonstrates verified millimetre accuracy across both dense overlapping captures and single-photo captures without hallucinated drift on measured regions.
  - evidence: `updated-notes/Multi-View Object Reconstruction for 3D Printing.md` distinguishes measuring methods, grounded sparse-view generation, and single-image hallucinating methods, showing single-image multi-view generators discard extra user photos.
- A-009: Organic solids are represented canonically as a closed volumetric signed-distance or occupancy solid field extracted to a watertight two-manifold mesh rather than an unconstrained open triangle soup.
  - rejected-alternatives: Canonical open surface meshes, unstructured triangle soups, or view-dependent radiance/splat clouds as the primary printable representation.
  - rationale: Slicers require closed oriented solids defining interior volume; open soups and splats require lossy downstream conversion before printing and frequently hide holes or inverted shells.
  - reopen-trigger: If downstream additive-manufacturing toolchains adopt native volumetric field or spline-based organic input directly without mesh extraction.
  - evidence: `updated-notes/Printable Watertight Mesh Production.md` documents that open flexible dual-grid outputs contain small holes and non-manifold edges needing re-voxelisation before solid export, whereas closed signed-distance fields extract watertight two-manifold shells directly.
- A-010: Parametric mechanical parts are represented canonically as a deterministic, grammar-constrained typed intermediate representation of sketch profiles, Boolean operations, and feature dimensions compiled by a deterministic solid kernel rather than arbitrary untrusted script execution.
  - rejected-alternatives: Generating and evaluating arbitrary general-purpose scripting code inside the client runtime; emitting unstructured token sequences without grammar enforcement.
  - rationale: Unrestricted scripts create remote-code-execution and resource-exhaustion hazards plus memory leaks, while unconstrained token decoding suffers severe compilation failure rates on real photographs.
  - reopen-trigger: If a formally sandboxed, memory-bounded general-purpose CAD scripting VM achieves zero arbitrary-code exposure and compiles below 1% invalidity on real-photo benchmarks.
  - evidence: `audit/arxiv-2410.03417.md` reports 34.7% invalid sequences and 9.27x worse Chamfer distance on real KOCAD photos; `audit/arxiv-2608.30617.md` reports 48.72% invalidity on OpenRealCAD real photos; `audit/arxiv-2412.14042.md` documents arbitrary-script execution risks and kernel memory leaks requiring subprocess timeouts.
- A-011: Absolute millimetre scale is established exclusively from an explicit calibration signal (a user-entered linear measurement spanning a major object axis, a detected printed fiducial scale target, or calibrated native depth hardware) rather than silent uncalibrated monocular depth inference.
  - rejected-alternatives: Silently applying uncalibrated monocular metric depth predictions as real-world millimetres for printable exports.
  - rationale: Audited monocular metric depth models exhibit 13% to 31% relative error on close-range objects and scene datasets, representing centimetres of dimensional error on a 100 mm printable part.
  - reopen-trigger: If a commercially clean monocular object-scale estimator proves sub-1% dimensional error across independent close-range rigid-object benchmarks.
  - evidence: `updated-notes/Printable Watertight Mesh Production.md` cites MoGe-2 unaligned metric depth error of 15.7% overall and 26.9% on close-range HAMMER (with ObjaverseV1 lacking metric labels); `updated-notes/Multi-View Object Reconstruction for 3D Printing.md` cites MapAnything Table 4 unposed metric error of 13% (ETH3D/SN++v2/TAv2) and 22% to 31% (ScanNet), dropping to 1% to 2% only with external metric priors.
- A-036: Scale calibration refuses invalid or mutually conflicting calibration signals and blocks millimetre-labelled export and millimetre wall-thickness checks on uncalibrated jobs.
  - evidence: Conflicting measurements, NaN/Inf/non-positive dimensions, or uncalibrated arbitrary units silently produce mis-scaled printable parts if allowed through millimetre-labelled export.
- A-012: Every exported solid passes a mandatory watertight two-manifold topological verification gate prior to export, invoking deterministic solidifying repair whenever an upstream stage produces open or non-manifold geometry.
  - evidence: `updated-notes/Printable Watertight Mesh Production.md` confirms mesh-based photogrammetry (open underside), flexible dual-grid generation (small holes), and Marching/Dual Contouring variants can emit open boundaries, non-manifold edges, or self-intersections.
  - fallback: If winding-number or flood-fill re-voxelisation loses sub-voxel thin features or fails to produce a closed two-manifold solid, block export as printable and present the topological defect report with an explicit thickened-shell rebuild option.
- A-013: Every exported solid is accompanied by a deterministic geometric printability report evaluating minimum wall thickness, unsupported overhang zones, disconnected components, and static base-contact stability against user-configured printer thresholds.
  - evidence: `updated-notes/Printable Watertight Mesh Production.md` establishes that watertightness alone does not guarantee printability and that wall thickness (inward ray casting), overhangs (normal angle against build direction), stray components, and static equilibrium (centre of mass over contact hull) require only deterministic geometry with no neural model.

- A-033: The job dispatcher routes every one-or-more-image job to organic, parametric, or hybrid reconstruction, forwarding all supplied views to condition the selected route.
  - rejected-alternatives: Restricting parametric reconstruction to a single front-view contour; handling hybrid parts only by manually exporting and re-importing separate models outside the pipeline.
  - rationale: The system requirement covers organic and parametric solids from one or more images, so multi-view conditioning and combined routing must be first-class dispatcher contracts.
  - reopen-trigger: Never for the one-or-more-image requirement; revisit internal fusion rules only when a joint organic-parametric model replaces separate sub-routes.
  - evidence: User requirement in this thread and `updated-notes/Image-to-CAD and Parametric Reconstruction in the Browser.md`.

### Licensing and Compliance Boundaries

- A-014: Every code module, model weight, and training dataset that is bundled, optional, or fetched on demand carries zero UK or EU territory exclusions.
  - rejected-alternatives: Bundling territory-excluded models behind runtime geolocation flags; shipping separate regional builds or geo-fenced downloads.
  - rationale: The user is likely in the UK or EU, and territory-excluded licences (including output restrictions and derivative clauses) create unacceptable legal exposure; runtime geolocation flags still distribute excluded artefacts, separate regional builds split compliance and testing across variants, and covering optional, on-demand, and training-data items prevents tainted outputs or accidental pulls.
  - reopen-trigger: Only if the user explicitly opts into a non-UK/EU build target or purchases a commercial licence grant removing territory restrictions.
  - evidence: `updated-notes/Image-to-3D Printing in the Browser.md` enumerates UK/EU-excluded licences (including outputs/derivatives) and non-commercial checkpoints audited across all 115 papers.
- A-034: Every default code module, model weight, and training dataset carries a commercially usable licence.
  - rejected-alternatives: Shipping non-commercial research code modules, weights, or datasets as default components; banning optional non-commercial items outright (unnecessarily blocks opt-in user research profiles); shipping permissively licensed weights trained on non-commercial datasets without provenance separation.
  - rationale: Commercial usability of default components preserves open distribution and downstream manufacturing use without per-user non-commercial restrictions; covering training datasets prevents upstream licence taint from contaminating default model weights, while leaving non-default opt-in components outside this default-only claim.
  - reopen-trigger: Only if the user explicitly selects a non-commercial research-only build profile or purchases a commercial licence grant covering the restricted component.
  - evidence: `updated-notes/Image-to-3D Printing in the Browser.md` enumerates non-commercial checkpoints excluded from default builds.
- A-015: Strong-copyleft components are excluded from every default and optional distribution bundle.
  - rejected-alternatives: Bundling strong-copyleft mesh repair, normal integration, or contour-tracing binaries inside client distributions; isolating optional GPL/AGPL components in external workers; executing strong-copyleft tools server-side; licensing the entire application as strong copyleft; shipping on-demand downloads of strong-copyleft binaries or relying on user-supplied external tools as core dependencies.
  - rationale: Client-side delivery distributes executable code directly to end users, triggering strong-copyleft source-disclosure obligations across combined distributions; this rule is stricter than rejecting only unisolated code because isolated optional or on-demand workers still require maintaining copyleft source distribution and compliance pipelines, server-side execution violates the local-first client requirement, whole-app copyleft constrains downstream licensing, and user-supplied tools break out-of-the-box capability parity.
  - reopen-trigger: Only if the entire distributed application is intentionally licensed compatibly under the corresponding strong-copyleft licence, or a commercial alternative licence is procured.
  - evidence: `audit/browser-cad-kernels-n2.md` documents client-side GPL-2.0 distribution triggers for contour vectorisers, and `updated-notes/Printable Watertight Mesh Production.md` documents GPL-3.0 and AGPL-3.0 obligations on standard repair and photogrammetry libraries.
- A-016: Any optional weak-copyleft geometry kernel is isolated behind a lazily loaded, replaceable external module boundary outside the core application bundle.
  - rejected-alternatives: Statically linking weak-copyleft CAD kernels into the core application binary or obfuscating them into the primary script bundle; excluding weak-copyleft kernels entirely (forfeits exact analytic boundary-representation export while no permissive equivalent exists); eagerly loading a separate weak-copyleft module on every job (imposes multi-megabyte download overhead on organic jobs); static linking paired with relinkable object files (creates heavy build-artefact distribution burdens and breaks runtime replaceability in browser distributions).
  - rationale: Keeping weak-copyleft modules separate, lazily loaded, and replaceable preserves compliance while avoiding payload overhead on jobs that do not need exact boundary-representation export; plain static linking prevents end users from swapping modified versions of the library inside the distributed application.
  - reopen-trigger: If a permissively licensed analytic boundary-representation kernel achieves equivalent solid-modelling and export coverage, if a commercial licence grant or compatible relicensing removes weak-copyleft obligations, or if a target platform forbids dynamic loading of external modules.
  - evidence: `audit/browser-cad-kernels-n2.md` documents weak-copyleft licensing terms and separate-library distribution obligations for modern browser-compiled boundary-representation kernels.

### Failure Modes and Recovery Contracts

- A-017: On local persistent storage write rejection or external artefact eviction, the orchestrator transitions the job into a recoverable `storage-exhausted` or `artefact-evicted` state naming every rejected or missing artefact, input, or weight.
  - evidence: Browser persistent storage quotas and mobile OS cache reclamation can evict or reject multi-hundred-megabyte intermediate artefacts and model caches during a job.
  - fallback: Write rejection preserves all previously committed artefacts intact; after external eviction, re-run or re-request every missing artefact, input, or weight from the earliest affected stage once capacity is restored.
- A-018: Every persistent artefact write commits atomically via a temporary-write-then-replace protocol verified by a cryptographic content digest so downstream stages never observe a truncated or partially written artefact.
  - evidence: Interrupted writes from tab closures, power loss, or process kills leave corrupted intermediate caches unless reads validate content digests against committed manifests.
- A-019: Before launching each heavy stage, the orchestrator persists an in-flight attempt and memory-tier marker so unexpected worker, tab, or whole-process memory-exhaustion termination resumes from the last committed stage checkpoint at the next lower memory tier on relaunch until completion or minimum-tier exhaustion.
  - evidence: `updated-notes/Browser and On-Device 3D Models.md` documents out-of-memory worker/heap termination on large fixtures (for example post-processing hitting `std::bad_alloc` at 4 GiB) with no built-in automatic downgrade.
  - fallback: If the minimum-tier CPU fallback also exhausts host memory, halt cleanly with the last committed checkpoint retained, report peak estimated requirement, and allow exporting any completed intermediate geometry or moving the job bundle to a higher-memory host.
- A-020: On GPU or neural-accelerator context loss mid-stage, the stage aborts the in-flight submission and falls back to the CPU compute backend from the last committed stage checkpoint if the single re-acquisition allowed per stage fails or context is lost again.
  - evidence: `updated-notes/Multi-View Object Reconstruction for 3D Printing.md` records real-world GPU device-loss bugs during multi-view depth estimation (for example browser GPU context loss skipping remaining depth maps prior to CPU fallback fixes).
  - fallback: Preserve deterministic intermediate progress from completed tiles or views so CPU resumption recomputes only incomplete work where supported, otherwise restarts the active stage from its committed input checkpoint.
- A-021: On user cancellation or stage heartbeat timeout, the orchestrator terminates the active worker boundary and reclaims uncommitted transient buffers and scratch files before marking the job `cancelled` or `timed-out`.
  - evidence: Unbounded hangs in iterative optimisation, autoregressive decoding, or kernel tessellation leak memory and starve subsequent jobs unless termination destroys the worker boundary directly.
  - fallback: When an OS forbids terminating an isolated helper subprocess (under `A-006` in-process worker-thread fallback), enforce cooperative cancellation checkpoints, reject further commits from the cancelled attempt, and mark the thread tainted until safe exit or process restart.
- A-035: Every stage attempt carries a monotonic fencing token so late replies and commits from superseded attempts are rejected after reconciling the committed manifest prior to marking a stage `timed-out`.
  - evidence: Delayed or dropped completion replies and tab backgrounding can race with cancellation or retries unless commits are fenced and manifests are checked before aborting.
- A-022: The ingestion stage marks unreadable files and images exceeding pre-decode byte or pixel bounds as `rejected`, marks missing lens or scale metadata as `uncalibrated` without crashing valid remaining inputs, and ends a zero-valid-image batch in a diagnosed failure.
  - evidence: Real user photo sets routinely mix corrupted files, unsupported image encodings, stripped lens metadata, or uncalibrated images lacking scale targets.
- A-023: When parametric compilation fails, crashes, or yields an empty, zero-volume, out-of-bounds, or unintended partial solid after bounded grammar-constrained repair retries, the parametric stage surfaces the failing feature diagnostic and offers calibrated handoff to the organic watertight reconstruction path without silent substitution.
  - evidence: `audit/arxiv-2410.03417.md` (34.7% real-photo invalidity), `audit/arxiv-2608.30617.md` (48.72% real-photo invalidity), and `audit/arxiv-2609.34494.md` (23% invalidity even on synthetic Zero2CAD-100K after RL) prove parametric compilation cannot be assumed to succeed on every object photo.
  - fallback: Never silently export a broken or partial parametric solid; require explicit user selection before accepting an organic fallback mesh in place of a parametric part.
- A-024: When remote model registries are unreachable or return errors, unexpected content types, or digest-mismatched downloads, the runtime rejects bad payloads without caching them and executes cached neural stages and deterministic routes offline while surfacing exact missing weight identifiers.
  - evidence: Offline workshops, captive networks, or registry outages occur frequently in consumer and fabrication environments; deterministic contour-to-solid and cached geometry stages need zero network connectivity.
  - fallback: Queue uncached neural weight downloads for manual retry and route supported tasks to already-cached tiers or deterministic photogrammetry/profile reconstruction.

### C4 System Context Diagram (Implementation-Agnostic)

```mermaid
C4Context
    title System Context diagram for Image-to-3D Printable Model System

    Person(maker, "Maker or Designer", "Supplies 1+ object photos, optional scale targets or measurements, and printer thresholds (A-001, A-011)")
    Person(mlEng, "Model and Kernel Author", "Supplies custom-trained or clean-room stage modules behind versioned contracts (A-007, A-014)")

    System(i2p, "Image-to-3D Printable System", "Runs identically in desktop browsers, mobile browsers, and native apps to generate verified organic or parametric printable solids (A-001, A-002, A-005, A-008)")

    System_Ext(registry, "Model Weight Registry", "Serves verified UK/EU-clean weight artefacts on demand with offline fallback when unreachable (A-014, A-024)")
    System_Ext(sensors, "Optional Native Capture Sensors", "Provides local depth maps or camera poses on equipped native hardware (A-004, A-011)")
    System_Ext(slicer, "3D Printer Slicer or CAD Tool", "Consumes verified watertight solids, printability reports, or optional B-rep CAD exports (A-009, A-010, A-012, A-013)")

    Rel(maker, i2p, "Submits photos, selects mode, enters scale measurement, inspects printability report")
    Rel(mlEng, i2p, "Publishes contract-compliant stage modules and provenance manifests")
    Rel(i2p, registry, "Downloads missing UK/EU-clean weight artefacts for local caching")
    Rel(sensors, i2p, "Supplies optional calibrated depth and pose priors on native hosts")
    Rel(i2p, slicer, "Exports verified watertight solid geometry, printability diagnostics, and optional B-rep CAD")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Technology-Specific Realisation

This section maps the implementation-agnostic claims above onto concrete languages, runtimes, kernels, packaging targets, and phased model choices. Replacing any choice below leaves `A-001` through `A-024` intact.

- A-025: The shared orchestration, calibration, geometry, and printability core is implemented as a modular Rust workspace compiling cleanly to both `wasm32` and native library targets with zero browser-only or OS-only types inside core crates.
  - rejected-alternatives: Implementing core logic purely in TypeScript/JavaScript (poor native SIMD/GPU performance and high GC churn on geometry); implementing core logic in Python (no practical client-side browser runtime without multi-tens-to-hundreds-of-megabyte Pyodide native extension bundles); writing the core in C++ compiled via Emscripten (links C++ geometry kernels such as `manifold`, `Clipper2`, and OCCT directly, but trades away memory safety across untrusted image/IR parsers, clean `wasm32-unknown-unknown` portability without Emscripten runtime glue, and Cargo-based dependency and licence transparency).
  - rationale: Rust compiles one memory-safe codebase to `wasm32` for browsers and native binaries for desktop/mobile while sharing binary formats, deterministic numerics, and licence transparency.
  - reopen-trigger: If a critical geometry or inference dependency cannot be bound or compiled cleanly from Rust on both `wasm32` and native mobile targets; a thin C++/WASM binding behind a Rust trait (such as `manifold-3d` or `Clipper2`) counts as bound, whereas JS/TS-only geometry or export logic outside the Rust workspace does not.
  - evidence: WebSfM `v1.2.0` (MIT, `updated-notes/Multi-View Object Reconstruction for 3D Printing.md`, [arXiv:2612.31255](https://arxiv.org/abs/2612.31255), [snapshot](https://web.archive.org/web/20261222154516/https://arxiv.org/abs/2612.31255)) demonstrates production photogrammetry in Rust compiled to WebAssembly and WebGPU in browser tabs.
- A-026: Portable GPU compute targets `wgpu` and WGSL with explicit WebGPU adapter limit negotiation and `shader-f16` detection while native builds dispatch heavy kernels through a narrow `ComputeBackend` trait to Metal/MPS/CoreML, CUDA/TensorRT, or Vulkan/DirectML.
  - rejected-alternatives: Relying strictly on ONNX Runtime Web default operators across all targets (missing sparse 3D conv, naive `Conv3d`, patchy `grid_sample`, 32-bit-only WASM after PR 25181); locking native builds solely to WebGPU translation overhead.
  - rationale: `wgpu`/WGSL gives one portable GPU floor on desktop and mobile browsers (with hand-written tiled attention and conv shaders), while native backends exploit matrix cores, FP16/INT4 fused kernels, and neural engines directly.
  - reopen-trigger: If ONNX Runtime Web ships full wasm64 plus performant fused sparse-3D and tiled-attention WebGPU kernels across iOS, Android, and desktop browsers.
  - evidence: [WebGPU specification](https://www.w3.org/TR/webgpu/) ([snapshot](https://web.archive.org/web/20261222154614/https://www.w3.org/TR/webgpu/)) sets defaults at `maxBufferSize` 256 MiB and `maxStorageBufferBindingSize` 128 MiB; [web3dsurvey `maxStorageBufferBindingSize`](https://web3dsurvey.com/webgpu/limits/maxStorageBufferBindingSize) ([snapshot](https://web.archive.org/web/20261222154704/https://web3dsurvey.com/webgpu/limits/maxStorageBufferBindingSize)) shows only 41% of Android reports reach 1 GiB (iOS 82%); [web3dsurvey `shader-f16`](https://web3dsurvey.com/webgpu/features/shader-f16) ([snapshot](https://web.archive.org/web/20261222160302/https://web3dsurvey.com/webgpu/features/shader-f16)) reports ~94% availability; [ONNX Runtime PR 25181](https://github.com/microsoft/onnxruntime/pull/25181) ([snapshot](https://web.archive.org/web/20261222155209/https://github.com/microsoft/onnxruntime/pull/25181)) removed incomplete wasm64 builds in June 2025; see also `updated-notes/Browser and On-Device 3D Models.md`.
  - fallback: Widen FP16 weights to FP32 with chunked tiling when `shader-f16` is absent, split intermediate tensors below 64 MiB on constrained mobile adapters, and fall back to portable `wgpu`/WGSL or Rust multi-core CPU SIMD kernels when a native accelerator backend (Metal/MPS/CoreML, CUDA/TensorRT, or Vulkan/DirectML) is unavailable, fails, or loses context.
- A-027: Browser hosts bind persistent artefact storage and stage isolation to the Origin Private File System (OPFS) plus disposable Web Workers terminated after each stage, while native hosts bind writes to preallocated error-returning file I/O (using `mmap` strictly for read-only committed artefacts to prevent `SIGBUS` write crashes) plus disposable helper subprocesses wherever the OS permits them, restricting in-process worker threads with cooperative cancellation strictly to the `A-006` degraded fallback on sandboxed mobile operating systems. Content-addressed digests under `A-018` use SHA-256 (`rejected-alternatives:` non-cryptographic hashes such as xxHash that lack collision resistance against corrupted or adversarial registry downloads, BLAKE3 for fewer built-in browser/audit primitives, and SHA-512 for unnecessary 64-byte digest size; `rationale:` universal hardware acceleration, Web Crypto API availability, standard audit tooling, and 32-byte manifest keys; `reopen-trigger:` if SHA-256 digest verification exceeds 2% of total stage I/O wall-clock time or if a cryptographic break invalidates SHA-256 collision resistance).
  - evidence: [ONNX Runtime Web large models guide](https://onnxruntime.ai/docs/tutorials/web/large-models.html) ([snapshot](https://web.archive.org/web/20261222154642/https://onnxruntime.ai/docs/tutorials/web/large-models.html)) confirms the 4 GiB wasm32 limit and ~2 GiB Chrome `ArrayBuffer`/protobuf caps requiring external data chunks; `updated-notes/Browser and On-Device 3D Models.md` documents `pixal3d.cpp` hitting `std::bad_alloc` inside wasm32's 4 GiB heap (`-sMAXIMUM_MEMORY=4294967296`) on large subjects.
  - fallback: Use chunked IndexedDB blob storage when OPFS synchronous access handles are unavailable in a browser context, and cap in-flight tensor allocations conservatively for mobile browsers without free-memory telemetry.
- A-028: Default solid Booleans, 2D contour processing, and printable mesh export use permissively licensed `manifold-3d` (Apache-2.0, `0.57 MiB` WASM / native `manifold`), `clipper2-wasm` (BSL-1.0, `0.20 MiB` WASM / native `Clipper2` or `countertype/clipper2-ts`), and `@jscad/3mf-serializer` plus `@jscad/stl-serializer` (MIT, ~57 KB combined), excluding GPL/AGPL tools (`esm-potrace-wasm`, CGAL Alpha Wrapping, `MeshFix`, `PyMeshLab`, `PyMaxflow`, `TetGen`, `OpenMVS`, `BiNI`) and browser Python `CadQuery`.
  - rejected-alternatives: `esm-potrace-wasm` (GPL-2.0 client distribution trap); `CGAL` Alpha Wrapping (GPL-3.0+); `fTetWild` default build (links AGPL-3.0 `TetGen` unless `-DGEOGRAM_WITH_TETGEN=OFF`); `ManifoldPlus` (README non-commercial only); Python `CadQuery` in Pyodide (`cadquery-ocp`, `casadi` LGPL-3.0+, `nlopt` `luksan` LGPL-2.1+, `numba`, `trame-vtk`).
  - rationale: The permissive default stack totals roughly 1 MB uncompressed in browsers, guarantees watertight manifold output on valid inputs, and carries zero copyleft or territory restrictions.
  - reopen-trigger: If an equally tiny, zero-copyleft Rust-native Boolean/offset/3MF crate matches `manifold-3d` robustness and eliminates the WASM boundary entirely.
  - evidence: Exact npm/jsDelivr sizes, repo activity, and raw licence audits in `audit/browser-cad-kernels-n2.md` (`manifold-3d` `4.0.0`, `clipper2-wasm` `0.4.0`, `imagetracerjs` `1.2.6` Unlicense `47,118 B`, `@jscad/stl-serializer` `2.1.23`, `@jscad/3mf-serializer` `2.1.17`) and `updated-notes/Printable Watertight Mesh Production.md`.
- A-029: Optional B-rep and STEP export lazily loads `replicad` (MIT) paired with `replicad-opencascadejs` (LGPL-2.1, `21.88 MiB` single-threaded WASM) or dynamically linked native OCCT (LGPL-2.1 plus Open CASCADE Exception 1.0) inside an isolated external worker that preserves separate replaceable library distribution.
  - rejected-alternatives: Bundling `donalffons/opencascade.js` (stale since August 2023, 47.97 to 62.81 MiB WASM); statically merging `replicad-opencascadejs` into the primary bundle; bundling `pythonocc-core` (LGPL-3.0).
  - rationale: `replicad-opencascadejs` `1.2.1` cuts OCCT WASM to 21.88 MiB (built from active `taucad/opencascade.js` OCCT `V8_0_1` which ships `LICENSE.OCCT-Exception`), while separate dynamic worker loading satisfies LGPL-2.1 replaceability and keeps default payloads small. Notice documentation must explicitly include LGPL-2.1 text and the OCCT Exception 1.0 notice because `replicad-opencascadejs` omits `OCCT_LGPL_EXCEPTION.txt` verbatim.
  - reopen-trigger: If a clean-room permissive B-rep kernel supports reliable STEP export and analytic fillets at comparable bundle size.
  - evidence: `audit/browser-cad-kernels-n2.md` (verified `replicad` `1.2.2`, `replicad-opencascadejs` `1.2.1` `22,942,327 B` single-threaded WASM, `taucad/opencascade.js` `3.1.0`, and missing `OCCT_LGPL_EXCEPTION.txt` omission).
  - fallback: When the optional B-rep worker is unavailable, disabled by policy, crashes, times out, or fails a fillet or Boolean operation at runtime, compile the typed parametric IR directly through `manifold-3d` to watertight 3MF and STL without STEP export.
- A-030: Phase 1 populates neural and photogrammetry stage slots with UK/EU-clean open components (`ormbg` Apache-2.0 `44 MB` int8 default matting plus click-guided `SAM 2.1 tiny` Apache-2.0, with `BiRefNet_lite` MIT `114.5 MB` fp16 selectable only after legal review clears its training-dataset provenance, `WebSfM` MIT photogrammetry, `TripoSR` MIT `485 MB` int8 and `TRELLIS v1` MIT `2.10 GB` plus `MDT-dist` Apache-2.0 `1.42 GB` organic generation, deterministic 2D contour CAD, optional `LINO-UniPS` MIT `354 MB` relief photometric stereo, and a Phase 1 small-photo-set fallback combining calibrated visual-hull silhouette carving or primary-view `TripoSR`/`TRELLIS v1` with secondary-view silhouette/scale checking and explicit `inferred` surface tags) while excluding territory-restricted or non-commercial checkpoints (Hunyuan, FlashVDM, TripoSG, Llama-3.2-Vision, RMBG, DUSt3R, MASt3R, CAD-Recode, cadrille, Pixal3D pending EU flag resolution, and Depth Anything 3 `DA3-LARGE-1.1`).
  - rejected-alternatives: Defaulting to TripoSG (embeds Hunyuan FlashVDM EU/UK/SK and HunyuanDiT EU provenance risk), Hunyuan3D 2.x/2mv (EU/UK/SK excluded incl. outputs), Pixal3D (unresolved `extra_gated_eu_disallowed: true` card flag), or non-commercial matting/geometry models (`RMBG`, `DUSt3R`, `MASt3R`, `CAD-Recode`, `cadrille`).
  - rationale: Phase 1 delivers immediate, legally clean single-photo, dense multi-photo, and deterministic 2D profile capabilities across desktop browsers, mobile browsers, and native apps without waiting on custom model training.
  - reopen-trigger: If upstream licence clarifications resolve EU/UK provenance on excluded checkpoints, or if `BiRefNet_lite` training-dataset commercial provenance requires switching the default masker strictly to `ormbg` (Apache-2.0) or a custom-trained clean masker.
  - evidence: `updated-notes/Image-to-3D Printing in the Browser.md`, `updated-notes/Browser and On-Device 3D Models.md` (noting `BiRefNet` December 2026 README non-commercial dataset caveat and `TRELLIS-webgpu` sizes), and `updated-notes/Non-Photogrammetric Alternatives for 3D Printing.md` (`LINO-UniPS` MIT `353.7 MB`).
  - fallback: Retain `ormbg` (Apache-2.0) and click-guided `SAM 2.1 tiny` (Apache-2.0) permanently if `BiRefNet_lite` dataset provenance is rejected by legal review; omit `MDT-dist` on mobile memory tiers while keeping single-image organic generation active via `TripoSR` (and calibrated visual-hull/2D contour routes where inputs permit).
- A-031: Phases 2 and 3 replace Phase 1 open neural modules behind identical stage contracts with custom-trained, commercially clean compact models (targeting sub-250 MB INT4 mobile tiers and higher-fidelity desktop/native tiers) for sparse-view grounded organic SDF reconstruction and single- or multi-view real-photo grammar-constrained parametric CAD decoding.
  - rejected-alternatives: Permanently depending on Phase 1 open models that lack a sub-1 GB UK/EU-clean sparse-view generator and lack a commercially clean real-photo Image-to-CAD checkpoint; retraining 7B+ vision encoders unusable in browsers.
  - rationale: Small-scale vision-language and non-LLM wireframe-transformer designs fit mobile memory when quantised to 4 bits, while training on permissive datasets (such as `ADSKAILab/Zero-To-CAD` Apache-2.0 plus captured real-photo datasets) with execution-feedback reinforcement learning closes the real-photo CAD invalidity gap.
  - reopen-trigger: If an open UK/EU-clean sub-250 MB sparse-view generator or real-photo parametric CAD model ships before Phase 2 training begins.
  - evidence: `CAD-Recode` `Qwen2-0.5B` ablation in `audit/arxiv-2412.14042.md` (~300 to 400 MB at 4-bit losing only 1.4 to 2.4 IoU versus `1.5B`); `ConCAD` clean Apache-2.0 stack (`Qwen/Qwen3-VL-2B-Instruct` `4.26 GB` bf16 plus `ADSKAILab/Zero-To-CAD` Apache-2.0) in `audit/arxiv-2609.34494.md`; compact non-LLM wireframe-transformer design in `audit/arxiv-2410.03417.md`.
  - fallback: Phase 1 deterministic `WebSfM`, deterministic 2D contour CAD, `TripoSR`, and `TRELLIS v1` remain operational at all times if custom Phase 2/3 compact tiers fail quality or convergence thresholds (mobile browser performance and INT4 accuracy are unmeasured until trained and benchmarked).
- A-032: Thin host applications wrap the compiled Rust core via a Progressive Web App shell in browsers, Tauri v2 on desktop operating systems, and UniFFI-generated Swift and Kotlin bindings on mobile operating systems.
  - rejected-alternatives: Separate native rewrites in Swift/Kotlin/C++ (triples geometry/orchestration maintenance and risks parity drift); heavy Electron bundling duplicating Chromium unnecessarily on desktop.
  - rationale: Thin shells keep UI, file pickers, platform storage adapters, and optional native sensor bridges small while reusing one Rust core binary for identical reconstruction semantics across web, desktop, and mobile.
  - reopen-trigger: If Tauri v2 desktop WebView GPU access or UniFFI mobile memory/threading limits block hardware-accelerated `ComputeBackend` integration.
  - evidence: Architecture derives from `A-004` and `A-025`, supported by `WebSfM` Rust-to-WASM proof and `manifold-rust` existence noted in `audit/browser-cad-kernels-n2.md` (runtime integration across Tauri v2 and UniFFI is not yet prototyped).
  - fallback: Deliver the browser Progressive Web App as the immediate baseline installation route on any desktop or mobile OS while platform-specific native packaging matures.

### C4 Container Diagram (Technology-Specific Realisation)

```mermaid
C4Container
    title Container diagram for Image-to-3D Printable Model System

    Person(maker, "Maker or Designer", "Provides 1+ photos, measurements, or fiducial targets")

    System_Boundary(i2p, "Image-to-3D Printable System") {
        Container(webShell, "Browser PWA Shell", "TypeScript / PWA", "Desktop and mobile UI, file input, and preview canvas (A-001, A-032)")
        Container(nativeShell, "Native Host Shell", "Tauri v2 / Swift / Kotlin via UniFFI", "Thin desktop and mobile shell exposing native sensors and filesystem (A-004, A-032)")
        Container(orchestrator, "Stage Orchestrator & Core", "Rust (wasm32 / native crate)", "DAG runner, performance governor, calibration, printability checks, and atomic manifest logic (A-003, A-005, A-011, A-013, A-018, A-025)")
        Container(stageWorker, "Disposable Stage Workers", "Web Workers (web) / Helper Subprocesses (desktop native) / Cooperative Threads fallback (sandboxed mobile)", "Isolated execution boundaries torn down after each heavy stage; cooperative threads only where OS forbids subprocesses (A-006, A-019, A-021, A-027)")
        Container(computeLayer, "Compute Backends", "wgpu / WGSL / CPU SIMD + native Metal, CUDA, Vulkan, CoreML", "Portable GPU compute floor with CPU fallback and native accelerator overrides (A-002, A-020, A-026)")
        Container(solidEngine, "Default Solid & Mesh Engine", "manifold-3d WASM / native, clipper2-wasm, @jscad serializers", "Permissive watertight Booleans, contour offsetting, and 3MF/STL export (A-009, A-012, A-028)")
        Container(cadWorker, "Optional B-rep CAD Worker", "replicad + replicad-opencascadejs (LGPL-2.1) / dynamic OCCT", "Lazily loaded external worker for analytic fillets and STEP export (A-010, A-016, A-023, A-029)")
        ContainerDb(store, "Local Artefact & Weight Store", "OPFS or IndexedDB (web) / mmap files (native)", "Content-addressed immutable stage artefacts and cached UK/EU-clean model weights (A-005, A-017, A-018, A-024, A-027)")
    }

    System_Ext(registry, "Model Weight Registry", "HTTPS static artefact CDN", "Hosts versioned UK/EU-clean model weights and provenance manifests (A-014, A-030, A-031)")
    System_Ext(sensors, "Native Depth / Pose APIs", "ARKit / ARCore / OS Camera", "Optional calibrated metric depth and camera poses on native hosts (A-004, A-011)")

    Rel(maker, webShell, "Interacts via browser tab", "HTTPS / DOM")
    Rel(maker, nativeShell, "Interacts via installed app", "Native UI")
    Rel(webShell, orchestrator, "Dispatches job commands and reads status", "wasm-bindgen / postMessage")
    Rel(nativeShell, orchestrator, "Dispatches job commands and passes sensor priors", "UniFFI / IPC")
    Rel(sensors, nativeShell, "Supplies optional metric depth and camera poses", "OS SDK")
    Rel(orchestrator, stageWorker, "Spawns, heartbeats, and terminates per stage", "postMessage / channels")
    Rel(stageWorker, computeLayer, "Submits tiled neural and photogrammetry kernels", "ComputeBackend trait")
    Rel(stageWorker, solidEngine, "Runs watertight Booleans, extraction, and 3MF/STL export", "WASM / Rust FFI")
    Rel(orchestrator, cadWorker, "Invokes lazily only for B-rep or STEP export", "Isolated Worker / dynamic lib")
    Rel(stageWorker, store, "Reads immutable inputs and atomically commits digests", "OPFS SyncAccessHandle / error-returning writes + read-only mmap")
    Rel(orchestrator, registry, "Fetches uncached UK/EU-clean weights and manifests", "HTTPS")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Assumptions and Open Evidence Gaps

- **No runtime benchmarks executed yet:** All latency, memory, and bundle-size figures come from upstream model cards, paper tables, and CDN metadata audited read-only on 22 December 2026; mobile WebGPU end-to-end execution remains unverified until `T-003`, `T-004`, and `T-010` run on physical devices.
- **`BiRefNet_lite` training-dataset commercial provenance:** Official December 2026 README acknowledges non-commercial/research-only training datasets with a non-binding UK/EU legal note; `T-002` and `T-008` retain `ormbg` (Apache-2.0) as the safe zero-caveat default if legal review flags `BiRefNet_lite`.
- **Custom Phase 2/3 model feasibility:** Sub-250 MB INT4 sparse-view organic SDF reconstruction and real-photo grammar-constrained CAD decoding are architecture targets backed by proxy ablations (`CAD-Recode` `Qwen2-0.5B`, `ConCAD` `Qwen3-VL-2B-Instruct`, `Img2CAD` wireframe transformer), not released checkpoints.
