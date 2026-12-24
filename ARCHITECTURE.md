# Image-to-3D Printable Model System Architecture

## Purpose and Scope

This document specifies a modular system that turns one or more photographs of an object into a solid, 3D-printable model (organic meshes, parametric mechanical parts, or both) in desktop browsers, mobile browsers, and native installed applications. It has two parts: an implementation-agnostic architecture and a technology-specific realisation of it.

Normative requirements are uniquely identified, falsifiable claims of the form `A-NNN`, each stating one assertion. Claims under the heading "Implementation-Agnostic Architecture" name no programming language, library, operating system, browser API, file-format brand, model product, or cloud vendor in the claim sentence, its decision record, or its fallback; `evidence:` items may. Claims under the heading "Technology-Specific Realisation" name the chosen technologies. `PLAN.md` pins this file's SHA-256 digest and traces every claim to a task that verifies it.

Conventions used throughout:

- Indented items below a claim qualify it. `definition:` fixes the meaning of its terms, `evidence:` supports its feasibility, `fallback:` states the conservative behaviour where that support is missing, and `decision:` names the claim that records the rejected alternatives, rationale, and reopen trigger it shares.
- Names in backticks such as `scale_error_max` are keys of the table under "Thresholds and Tolerances", which is the only place their values are stated.
- `notes/` abbreviates `updated-notes/` and `audit/` abbreviates `audit/`.

## Requirements and Constraints

The first seven items are the user's requirements for this system. The last records where the empirical figures come from.

- **Organic and parametric solids from 1 or more images:** The system generates both organic 3D-printable solids and parametric mechanical solids from either a single image or multiple images of an object. Relief reconstruction from several lightings of one viewpoint is an organic sub-route added by this design, not a separate user requirement.
- **Desktop and mobile in-browser execution:** The system executes inside desktop and mobile web browsers using GPU compute where available and CPU compute otherwise.
- **Native installed application leveraging native resources:** The system also ships as a native installed application able to exploit native memory, multi-core CPU, GPU matrix units, neural accelerators, and optional native capture hardware.
- **Performance gates speed versus quality, not capability:** Resource-constrained hosts may reduce speed or fidelity, never hide or drop user-facing capabilities.
- **Non-monolithic modularity:** Execution is decomposed into replaceable stages with isolated memory boundaries and narrow versioned contracts.
- **Unconstrained clean-slate scope:** No component is limited to existing libraries or models; custom-trained models, intermediate representations, runtimes, and geometry kernels are in scope alongside open components.
- **UK and EU clean licensing:** The user is likely located in the UK or EU. Three user decisions fix the policy. D1: commercial-use licences are enforced on code and model weights only, UK and EU territory exclusions are enforced on code, weights, and datasets, and dataset provenance is disclosed. D2: exact STEP export reaches every target with per-target LGPL-2.1 replaceability and a commercial or permissive kernel as fallback. D3: `MPL-2.0` is banned in default builds, and the mobile bindings are `swift-bridge` plus `diplomat` or JNI. Strong copyleft is banned from every distribution.
- **Empirical baseline:** Paper metrics, browser limits, bundle sizes, and licence findings come from read-only audits of 115 papers and live ecosystem metadata dated 22 December 2026, stored under `notes/` and `audit/`. Nothing was run on a device, so every unmeasured performance or platform statement carries a conservative fallback.

## Thresholds and Tolerances

This table is the only source of numeric thresholds. The implementation loads the same keys from `configs/limits.json`, and `T-001` tests that the file and this table agree. `D` is the diagonal of the object's axis-aligned bounding box, so geometric tolerances apply equally to calibrated and uncalibrated jobs. Basis is `sourced` where the cited material supplies the value and `default` where the value is an unvalidated design default that measurements may revise.

| Key | Value | Basis | Meaning |
| --- | --- | --- | --- |
| `scale_error_max` | 1% | default | Worst-case relative linear-dimension error over the acceptance fixtures (exclusive) |
| `scale_conflict_max` | 2% | default | Largest accepted disagreement between two scale signals (difference divided by the smaller factor), so two signals that each meet `scale_error_max` do not block each other |
| `measurement_span_min` | 80% | default | Share of the object's extent along the chosen major axis that a user measurement must span |
| `dense_views_min` | 30 views | sourced, heuristic in `notes/Image-to-3D Printing in the Browser.md` | Registered views needed for the measured route; never configurable below 3 |
| `dense_spread_min` | 120 degrees | default | Largest angle between any two registered viewing directions for the measured route |
| `dense_overlap_min` | 60% | default | Median share of a view's matched features also seen by its best neighbour for the measured route |
| `hull_views_min` | 4 views | default | Posed views needed for silhouette carving |
| `hull_spread_min` | 90 degrees | default | Largest angle between any two viewing directions for silhouette carving |
| `hull_reprojection_max` | 2 pixels | default | Largest per-view mean reprojection error for silhouette carving |
| `hull_silhouette_min` | 100% | default | Share of used views whose silhouette is closed and clear of the image border |
| `secondary_iou_min` | 0.85 | default | Silhouette intersection over union below which a secondary view is a mismatch |
| `support_views_min` | 3 views | default | Accepted views that must triangulate a surface region for it to be `measured` |
| `support_reprojection_max` | 2 pixels | default | Largest reprojection error for a supporting view |
| `support_depth_max` | 1% of `D` | default | Largest disagreement between a surface region and an accepted calibrated depth prior that supports it |
| `relief_images_min` | 4 images | sourced, `notes/Non-Photogrammetric Alternatives for 3D Printing.md` | Images of one fixed viewpoint under different lighting |
| `edge_min` | 1e-6 of `D` | default | Shortest non-degenerate edge, vertex-merge distance, and exact-kernel tolerance |
| `area_min` | 1e-12 of `D` squared | default | Smallest non-degenerate face area |
| `volume_min` | 1e-9 of `D` cubed | default | Smallest positive volume, and smallest symmetric-difference volume that counts as a geometric effect |
| `fold_angle_max` | 179.9 degrees | default | Largest turn between adjacent face normals before the pair counts as folded |
| `repair_deviation_max` | 0.2% of `D` | default | Largest surface deviation that solidifying repair may introduce, independent of quality tier |
| `tess_chord_max` | 0.01% of `D` | default | Chordal deflection for tessellating exact solids and for faceted fillets |
| `tess_angle_max` | 5 degrees | default | Angular deflection for the same tessellations |
| `contact_epsilon` | 0.01% of `D` | default | Height above the build plate within which a face counts as base contact |
| `wall_spacing_max` | half of `wall_min` | default | Widest wall-thickness sample spacing on any host |
| `wall_error_max` | 5% of `wall_min` | default | Largest wall-thickness error at a sample |
| `wall_min` | 0.8 mm | default, user-configurable | Printer threshold: minimum wall thickness |
| `overhang_max` | 45 degrees from vertical | default, user-configurable | Printer threshold: steepest unsupported overhang |
| `components_max` | 1 body | default, user-configurable | Printer threshold: separate solid bodies |
| `topple_min` | 10 degrees | default, user-configurable | Printer threshold: smallest toppling angle |
| `build_volume` | 220 x 220 x 250 mm | default, user-configurable | Printer threshold: largest part extents |
| `repair_retries_max` | 3 | default | Grammar-constrained repair retries per parametric compilation |
| `tile_min` | 16 MiB | default | Smallest storage binding the tiled kernels accept |
| `mobile_chunk_max` | 64 MiB | sourced, half the 128 MiB WebGPU default binding | Exclusive upper bound of one intermediate tensor chunk on a mobile adapter |
| `inflight_cap` | 512 MiB | default | Live compute allocations where a host reports no free-memory telemetry; a committed device record may raise it to at most half the lowest ceiling recorded |
| `export_buffer_max` | 64 MiB | default | Peak buffer of a streaming printable export |
| `store_chunk_max` | 4 MiB | default | Largest stored chunk of an artefact |
| `heartbeat_timeout` | 60 s | default | Silence allowed between completed work units of an instrumentable stage |
| `stage_deadline` | 30 min | default | Active time allowed for a stage attempt |
| `brep_timeout` | 120 s | default | Active time allowed for an exact boundary-representation export |
| `watchdog_tick` | 5 s | default | Watchdog interval, and the most time counted for any one gap between ticks |
| `cancel_interval_max` | 1 s | default | Longest gap between cooperative cancellation checkpoints |
| `download_timeout` | 30 min | default | Total time allowed for one weight download |
| `download_stall` | 30 s | default | Time without a received byte before a download fails |
| `override_ratio_max` | 1.0 | default | Native override time divided by same-machine portable time on its named workload |
| `multicore_ratio_min` | 1.5 | default | Throughput of four workers divided by one worker on the named workload |
| `dequant_ratio_min` | 0.5 | default | INT4 or INT8 per-tile throughput divided by the same device's FP16 (or widened FP32) throughput |
| `gpu_bundle_max` | 10,000,000 bytes | default | Uncompressed release size of the browser compute module |
| `kernel_payload_max` | 1,000,000 bytes | sourced, sizes in `audit/browser-cad-kernels-n2.md` | Uncompressed size of the default browser solid and offset kernels together |
| `serialise_share_max` | 15% | default | Share of benchmark-job time spent on inter-stage serialisation before `A-039` reopens |
| `hash_share_max` | 2% | default | Share of stage I/O time spent on digests before `A-059` reopens |
| `binding_copy_max` | 5% of peak stage memory | default | Mobile binding buffer copies on the benchmark job before `A-032` reopens |
| `binding_delay_max` | 100 ms | default | Mobile binding transfer time on the benchmark job before `A-032` reopens |
| `mobile_weight_max` | 250,000,000 bytes | default | Exclusive upper bound on a custom mobile checkpoint |
| `mobile_loss_max` | 5% | default | Relative metric loss of a custom mobile checkpoint against its FP16 parent |
| `encoder_params_max` | 7 billion | default | Exclusive upper bound on vision-encoder parameters in a custom tier |
| `field_error_max` | 1% of `D` | default | Mean surface error a promoted sparse-view generator may show |
| `field_closed_min` | 99% | default | Held-out generator outputs that are closed two-manifolds before repair |
| `cad_invalid_max` | 10% | default | First-decode compilation failures a promoted parametric decoder may show |
| `cad_iou_min` | 0.70 | default | Mean solid intersection over union a promoted parametric decoder must reach |
| `split_objects_min` | 100 objects | sourced, the roughly 118-object test split in `audit/arxiv-2608.30617.md` | Objects in each held-out split |
| `train_gain_min` | 5% | default | Relative drop in held-out distillation loss that shows distillation happened |
| `reward_gain_min` | 2 percentage points | default | Rise in held-out compile reward that shows reinforcement learning happened |
| `op_drop_max` | 20% | default | Share of training programs dropped for unsupported operations before `A-010` reopens |

The parity tolerance manifest is `configs/parity_tolerances.json`. It holds these per-artefact tolerances (all `default`) for comparing backends, instruction sets, and targets:

| Artefact | Tolerance |
| --- | --- |
| Tensor outputs, relative root-mean-square error | FP32 0.1%, FP16 1%, INT8 2%, INT4 5% |
| Masks | Intersection over union of at least 0.99 |
| Camera poses | 0.1 degrees rotation, 0.1% of `D` translation |
| Calibration scale factor | 0.1% relative |
| Fields and meshes | 95th-percentile surface deviation of 0.2% of `D` |
| Printability metric values | 1% relative |
| Verdicts, topology checks, provenance tags, routes, diagnostics, and job states | Exact match |

## Attempt Outcomes

Every stage attempt ends in one of the ways below. This table fixes the precedence between recovery claims: where a row applies, no other recovery claim overrides it. The attempt marker is a record in the job manifest (`A-019`). It names the fencing token, stage, step kind, last attempted step, memory tier, and backend. On relaunch the orchestrator acquires job ownership (`A-113`) and reconciles the committed manifest (`A-052`) before it acts on an unfinished marker.

| Row | How the attempt ends | Marker | Outcome |
| --- | --- | --- | --- |
| 1 | Its complete final output is committed | Cleared | Stage succeeds |
| 2 | It reports a diagnosed failure | Cleared | The diagnostic is shown and no tier changes |
| 3 | The user cancels | Cleared | Row 1 applies to the stage if its output was already committed, otherwise the stage is `cancelled`; the job is `cancelled` either way (`A-021`, `A-052`) |
| 4 | It times out, except as in rows 5 and 6 | Cleared | Row 1 if its output was already committed, otherwise stage and job are `timed-out` (`A-021`, `A-052`) |
| 5 | Exact boundary-representation export times out, fails, or loses its worker | Cleared | Only the attempt ends; stage and job await the user's choice under `A-064` |
| 6 | Parametric compilation times out or loses its worker | Cleared | `A-023` diagnostic |
| 7 | Storage rejects or loses data | Cleared | Job enters `storage-exhausted`, `storage-error`, or `artefact-evicted` and later resumes at the same tier (`A-017`, `A-101`, `A-045`) |
| 8 | The GPU or accelerator context is lost | Kept | Same attempt continues under `A-020` |
| 9 | The host reports an allocation failure, except in row 5 | Cleared | New attempt one memory tier lower (`A-106`) |
| 10 | Worker, tab, or process dies during any other step | Left unfinished | Resumes one memory tier lower (`A-106`) |
| 11 | Process dies during parametric compilation | Left unfinished | `A-023` diagnostic naming the last attempted step, with a retry only if the user confirms it (`A-109`) |
| 12 | Process dies during image decoding | Left unfinished, naming the image digest | That image alone is retried at the lowest tier and marked `rejected` if the process dies again (`A-109`) |
| 13 | Process dies during exact boundary-representation export | Left unfinished | Stage and job await the user's choice under `A-064` (`A-109`) |

## Implementation-Agnostic Architecture

This section defines behavioural invariants, architectural decisions, and failure contracts that hold whatever language, runtime, library, or model realises them.

### Capability Parity, Compute Backends, and Resource Governor

- A-001: Desktop browser, mobile browser, and native installed deployment targets expose the identical set of user-visible capabilities.
  - definition: The capabilities are image ingestion, click-guided masking, explicit scale calibration, organic reconstruction, parametric reconstruction, hybrid reconstruction, relief reconstruction, manual route override, solidifying repair, printability reporting, printable-solid export, and user-selectable exact boundary-representation export.
  - evidence: The user asked for desktop and mobile browsers plus a native application, with performance gating speed and quality rather than capability. Optional native depth and pose sensors are input signals, not capabilities: metric scale is available on every target through user calibration, while pose priors only assist routes that otherwise recover poses or use the small-set fallbacks.
- A-120: A deployment target, accelerator path, depth-sensor model, or store-signed weak-copyleft distribution is advertised as supported only when a committed evidence record for that class exists.
  - definition: An evidence record names the class, build digest, host, date, and passing checks. A deployment target needs a full parity-suite run on that class of device or operating system, an accelerator path needs a run that reports execution on the accelerator, a depth-sensor model needs an `A-089` accuracy run, and a store-signed weak-copyleft distribution needs a recorded licence clearance by a qualified person.
  - rejected-alternatives: Advertising support from emulator or simulator results alone (they do not reproduce device memory ceilings, drivers, or sensors); removing a capability until evidence exists (breaks `A-001`).
  - rationale: Some facts can only be established by a physical device or a person. Gating the advertisement keeps the capability in every build while making no unproven promise.
  - reopen-trigger: If emulated results are shown to predict device results for a class.
  - fallback: Without a record the class is labelled `unverified` in the application and release notes, its capabilities remain in the build, a depth sensor's signal is refused as a scale source (`A-090`), and a store-signed distribution is not published.
- A-002: Every deployment target completes the reconstruction pipeline on a CPU fallback backend whenever GPU compute is unavailable or unusable.
  - definition: Unusable means initialisation failure, a missing required operator, shader or pipeline creation failure, adapter buffer or binding limits below `tile_min`, or context loss that `A-020` does not recover.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` (WebSfM CPU depth fallback) and `notes/Browser and On-Device 3D Models.md` (single-stage CPU execution when GPU operators are absent) show CPU fallback for individual stages. Neither shows a complete neural pipeline on CPU, CPU fallback on mobile or native hosts, or fallback on the other triggers; `T-003` and `T-010` test those.
  - fallback: If the minimum tier exhausts host memory on the CPU backend, the job ends in the `A-108` clean halt. The baseline single-photo organic job in `configs/benchmark.json` must complete without that halt on every target at its named minimum memory.
- A-071: For identical inputs, build, and host, the CPU fallback backend produces byte-identical canonically serialised stage artefacts whatever the worker count or scheduling order.
  - evidence: Design requirement with no cited demonstration; `T-003` tests it with differing worker counts and forced scheduling orders.
  - fallback: A kernel that cannot be made order-independent runs single-threaded.
- A-072: CPU fallback outputs agree across instruction sets within the parity tolerance manifest.
  - evidence: Design requirement with no cited demonstration; `T-003` tests it on each supported instruction set.
  - fallback: A vector kernel outside tolerance is replaced by the scalar kernel on that instruction set.
- A-073: CPU fallback after a GPU failure runs at the performance governor's lowest resolution and precision tier.
  - evidence: Design choice that bounds the time of an unplanned fallback; the user may choose a higher tier and rerun.
- A-074: A stage running on the CPU fallback backend emits progress reports whose completed fraction never decreases and whose estimated remaining duration is finite.
  - evidence: Progress is counted per completed tile, view, or stage step, which every stage contract exposes (`T-001`).
- A-003: The performance governor responds to a measured host memory or compute budget by selecting runtime quality parameters, never by withdrawing a capability.
  - definition: The parameters are grid resolution, numerical precision, sampling step count, tile size, and model weight tier. The compute budget and every configuration's cost are expressed in the same estimated work count.
  - rejected-alternatives: Disabling multi-view, parametric, or high-detail reconstruction on mobile hosts; one fixed desktop memory profile (crashes constrained devices); static device-class presets (cannot follow background memory pressure or differing adapters within a class); stepping down only after running out of memory (wastes compute and risks the host ending the process first).
  - rationale: Capability parity requires scaling fidelity and latency in graduated steps inside the available limits rather than gating features by device class.
  - reopen-trigger: If the minimum tier fails to produce a valid closed solid on the baseline job inside a recorded device memory ceiling, or if measured budgets neither reduce out-of-memory failures nor raise the achieved tier relative to static presets.
  - evidence: `notes/Browser and On-Device 3D Models.md` documents mobile storage-binding limits, 32-bit address ceilings, FP32 widening when half precision is absent, quantised weight sizes, and reduced-step distilled checkpoints (separate weights; reducing steps on unmodified weights is not benchmarked). No source shows that hosts expose a usable memory budget, storage-binding limits are not memory budgets, and browsers do not report free GPU memory.
  - fallback: Where a host exposes no memory or compute telemetry, use the documented conservative bound for the missing budget (`inflight_cap` for memory, the slowest supported host's work rate for compute) and keep adapting in graduated steps within it.
- A-075: The selected configuration's estimated peak allocation never exceeds the memory budget.
  - decision: Recorded under `A-003`.
  - evidence: Checked by construction, since the governor rejects any configuration whose estimate exceeds the budget.
- A-078: The selected configuration's estimated work count stays within the compute budget whenever some configuration at or above the minimum tier meets it.
  - decision: Recorded under `A-003`.
  - evidence: Checked by construction. When no configuration meets the budget the minimum tier runs and its longer estimated duration is reported.
- A-076: Tightening a budget never raises the selected configuration's estimated use of the resource that budget limits.
  - decision: Recorded under `A-003`.
  - evidence: Property of the selection function, tested over generated budget pairs in `T-003`.
- A-079: An executed configuration's measured peak allocation never exceeds its estimate.
  - definition: The estimate counts weights, activations, scratch, precision-widening buffers, and memory not confirmed reclaimed from earlier stages.
  - evidence: Unmeasured until `T-003` and `T-008` compare estimates with allocator records.
  - fallback: An overrun raises that kernel's recorded estimate to the measured peak before the next selection.
- A-121: Where a host reports no free-memory telemetry, live compute allocations never exceed `inflight_cap`.
  - evidence: No device ceiling has been measured, so the cap is a fixed conservative default rather than a derived figure.
  - fallback: Weights larger than the remaining headroom are streamed from the artefact store block by block instead of being held whole.
- A-004: Native installed hosts execute the same versioned core stage contracts as browser hosts.
  - rejected-alternatives: Separate browser and native codebases; limiting native applications to the browser compute ceiling.
  - rationale: One core contract prevents semantic drift while letting installed applications use dedicated resources behind narrow override seams.
  - reopen-trigger: If a native-only capability cannot be expressed as an equivalent slower or user-calibrated browser stage under `A-001`.
  - evidence: The user asked for a native application that uses resources better, not for a different product.
- A-077: Matched inputs, calibration, and quality configuration produce matching results on every target.
  - definition: Stage order, routes, verdicts, provenance tags, diagnostics, and job states match exactly; numeric outputs match within the parity tolerance manifest.
  - decision: Recorded under `A-004`.
  - evidence: Unmeasured until `T-010` compares every target with the CPU reference backend at one forced configuration.
- A-037: Optional native hardware-acceleration and memory-mapping overrides keep stage outputs within the parity tolerance manifest of the portable and CPU reference backends.
  - rejected-alternatives: Native-only pipeline forks that bypass stage contracts; vendor-specific numerics without a shared tolerance check.
  - rationale: Checking against fixed tolerances guarantees that acceleration never silently changes geometry, calibration, or printability results.
  - reopen-trigger: If no accelerator on a supported platform can keep stage outputs within the manifest.
  - evidence: No accelerator parity has been measured; `T-003` and `T-010` measure it against the tolerances fixed in this document.
  - fallback: An override that breaches tolerance for a stage on a host is disabled for that stage, which runs on the portable or CPU reference backend instead.
- A-080: Each enabled native override completes its named benchmark workload within `override_ratio_max` of the same-machine portable baseline.
  - decision: Recorded under `A-037`.
  - evidence: Unmeasured until `T-003` (compute) and `T-004` (memory mapping) record the ratios.
  - fallback: An override that is slower than the baseline on a host is disabled there.
- A-038: Optional local depth and camera-pose sensors supply external input priors outside the with-and-without override parity requirement.
  - rejected-alternatives: Making depth or pose sensors mandatory (breaks `A-001`); treating camera-pose priors as a scale signal (the metric-pose results cited under `A-011` still show 1% to 2% scale error, which does not meet its accuracy bar).
  - rationale: Sensors add capture data rather than compute acceleration, so they change inputs, not backends. Under `A-011`'s exclusive list a qualified depth prior can set scale and a camera-pose prior never can.
  - reopen-trigger: Never for browser parity; revisit the pose-only rule if camera-pose priors alone meet `scale_error_max` on the `A-089` fixtures.
  - evidence: `notes/Printable Watertight Mesh Production.md` records one phone depth-sensor accuracy study (about 1 cm absolute error, about 5 cm detection limit). Native depth and pose capture is otherwise unverified.
  - fallback: When a sensor is absent, fails, or is refused, the job uses user calibration and image-derived camera poses.

### Modular Stage Pipeline, Isolation, and Replaceable Contracts

- A-005: Execution is decomposed into five discrete pipeline stages: ingestion and masking, camera and scale calibration, geometry reconstruction, solidifying and printability verification, and export.
  - definition: The first four are the heavy stages.
  - rejected-alternatives: One monolithic process holding every intermediate tensor, point cloud, and mesh; per-operator process boundaries (multiply serialisation without isolating the heavy peaks); fewer, merged stages (combine incompatible memory peaks in one worker).
  - rationale: Stage decomposition isolates peak memory across incompatible workloads and lets models and kernels be replaced independently.
  - reopen-trigger: If a benchmark shows that a stage must keep two model weights resident together to meet its accuracy gate.
  - evidence: `notes/Browser and On-Device 3D Models.md` infers, without a benchmark, that multi-stage pipelines above 4 GB fit a 32-bit browser runtime only by releasing one session per stage.
- A-081: A stage that uses more than one model releases each model before it loads the next.
  - decision: Recorded under `A-005`.
  - evidence: The same inference as `A-005`; `T-001` tests the rule with mock models and `T-008` with real multi-model stages.
- A-039: Stages exchange data exclusively as versioned, immutable, content-addressed artefacts persisted in a local artefact store.
  - rejected-alternatives: In-memory hand-offs (prevent crash recovery and tier step-down from completed checkpoints); a mutable path-keyed store (risks stale reads and silent partial overwrites).
  - rationale: Persistent immutable hand-offs enable crash resumption, deterministic replay, and tier step-down from the last committed checkpoint.
  - reopen-trigger: If inter-stage serialisation (manifest access, hashing, encoding, and storage I/O) exceeds `serialise_share_max` of the benchmark multi-view job in `configs/benchmark.json`. A breach reopens only the persistence mechanism, not stage isolation.
  - evidence: Storage capability and its sources are recorded under `A-018`, `A-027`, and `A-131`; hand-off overhead is unmeasured until `T-010` records it.
  - fallback: Storage rejection, write errors, and eviction follow `A-017`, `A-101`, and `A-045`.
- A-006: Each heavy stage executes in a dedicated disposable memory boundary that has ended before the next heavy stage or retry allocates working memory, however the stage exited.
  - rejected-alternatives: Persistent warm worker pools; a shared allocator reset between heavy stages.
  - rationale: Destroying the boundary reclaims the retained and fragmented memory that sequential stages sharing one allocator accumulate until constrained heaps are exhausted.
  - reopen-trigger: If a reusable boundary returns to its pre-stage memory footprint after every heavy stage on the most constrained supported hosts.
  - evidence: `notes/Browser and On-Device 3D Models.md` reports post-processing exhausting a 4 GiB heap on large subjects. Allocator retention across sequential stages is a design assumption, not measured there.
  - fallback: Where a host cannot isolate heavy stages, run them in process, destroy the allocator and release native-library and accelerator allocations between stages and before any retry, and lower the governor by one memory tier. Memory not confirmed reclaimed is deducted from the next stage's budget, and `A-106` step-down follows if allocation still fails.
- A-082: Printable-solid export holds a peak buffer within `export_buffer_max` whatever the mesh or output size.
  - decision: Recorded under `A-006`; this bound is why export needs no disposable boundary of its own.
  - evidence: Unmeasured until `T-006` exports meshes of increasing size.
  - fallback: For a sink that cannot seek or accept a stream, export writes to the artefact store in bounded chunks and then copies the finished file out in chunks.
- A-083: Optional exact boundary-representation export runs in its own isolated worker.
  - decision: Recorded under `A-006`.
  - evidence: Realised and tested under `A-029` and `A-144`.
  - fallback: Hosts without isolated workers follow the `A-006` fallback and row 13 of the attempt-outcome table.
- A-007: A custom-trained or clean-room component that conforms to the same major contract version replaces any pipeline component without changes to adjacent stages.
  - definition: The nine component contracts are segmenter, calibration solver, reconstruction model, inference runtime, parametric compiler, solid kernel, printability analyser, exporter, and compute backend. A component that reads or writes a persisted inter-stage artefact also conforms to that artefact's versioned schema.
  - rejected-alternatives: Coupling orchestration to one model family or geometry library; loading arbitrary plugins discovered at run time (larger security surface and cross-target verification cost than versioned compile-time contracts plus isolated optional workers).
  - rationale: Custom components are in scope by requirement, and audited models change often in quality, size, and licence terms.
  - reopen-trigger: If a conforming component cannot be expressed without changing an adjacent stage.
  - evidence: `notes/Image-to-3D Printing in the Browser.md` documents licence conflicts, exclusions, and replacement choices across matting, multi-view, generative, parametric, and solid-kernel layers.

### Geometry Reconstruction, Parametric IR, Scale, and Printability

- A-033: The job dispatcher routes every job with at least one accepted image to the user-selected organic, parametric, or hybrid reconstruction mode.
  - definition: A hybrid job carries the user's marking of which regions are parametric. A hybrid job with no marked region is diagnosed and not dispatched.
  - rejected-alternatives: Limiting parametric reconstruction to one front view; handling hybrid parts by exporting and re-importing separate models outside the pipeline.
  - rationale: The requirement covers organic and parametric solids from one or more images, so the mode is a dispatcher contract rather than a special case.
  - reopen-trigger: If a joint organic and parametric model replaces the separate sub-routes.
  - evidence: User requirement, with organic routing described in `notes/Multi-View Object Reconstruction for 3D Printing.md`.
- A-093: A hybrid job's organic and parametric sub-route outputs are composed into one solid in one shared calibrated frame.
  - decision: Recorded under `A-033`.
  - evidence: Design choice with no cited feasibility evidence in the audits; realised and tested under `A-152`.
- A-008: For organic reconstruction, the dispatcher automatically selects the measured, sparse-view, or single-image route from the number and registered coverage of the accepted photos.
  - definition: One accepted photo selects single-image generation. Two or more select measurement-first reconstruction when they meet `dense_views_min`, `dense_spread_min`, and `dense_overlap_min` together, and sparse-view conditioned generation otherwise, whatever their number.
  - rejected-alternatives: Treating every multi-image input as single-view hallucination; manual selection only (users cannot judge registered coverage); refusing small photo sets; permanent silhouette carving for small sets.
  - rationale: Measured reconstruction preserves dimensional truth, whereas generative completion invents unseen regions, so the route should match the evidence in the photos.
  - reopen-trigger: If one learned model shows dimensional error below `scale_error_max` and 95th-percentile surface deviation on measured regions below `support_depth_max` for both dense and single-photo captures, on a benchmark named before the comparison.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` distinguishes measuring methods, grounded sparse-view generation, and single-image methods that ignore extra user photos. Its WebSfM evaluation does not cover small tabletop objects, and checking single-view output against secondary views is a design choice with no cited feasibility evidence.
  - fallback: When measurement-first registration fails or its coverage proves insufficient, the system diagnoses it and offers the sparse-view route, which starts only if the user accepts and then follows the sparse-view rules whatever the photo count. When no sparse-view model is available, the job uses silhouette carving if it meets `hull_views_min`, `hull_spread_min`, `hull_reprojection_max`, and `hull_silhouette_min`, warning that concavities stay filled. Otherwise it generates from the primary view and checks every registered secondary view for scale within `scale_conflict_max` and silhouette overlap of at least `secondary_iou_min`, reporting each mismatch and each view that cannot be registered.
- A-084: An explicit user selection of relief reconstruction dispatches a fixed-view, multi-lighting photo set to the relief component, bypassing the automatic route selection.
  - definition: Relief is an organic sub-route. A set below `relief_images_min` is refused with a diagnostic, and a relief set is never dispatched to the measured or sparse-view routes.
  - rejected-alternatives: Detecting lighting stacks automatically (indistinguishable from failed multi-view captures without user intent).
  - rationale: Several images of one viewpoint carry no parallax, so count-based dispatch would choose a route that must fail.
  - reopen-trigger: If a lighting-stack detector separates the two cases without error on a named fixture set.
  - evidence: `notes/Non-Photogrammetric Alternatives for 3D Printing.md` describes photometric stereo as needing at least four stationary images and yielding only a single-view normal map.
- A-041: A user's manual route selection replaces the dispatcher's automatically selected route on any job.
  - definition: Provenance tagging, the topological gate, and the printability report apply to an overridden route unchanged. A route whose minimum inputs are missing is refused with a diagnostic.
  - evidence: Handles reflective, thin, or ambiguous captures that coverage heuristics misclassify.
- A-051: The dispatcher forwards every accepted view to the selected route without pruning any at dispatch.
  - rejected-alternatives: Keyframe selection at dispatch (discards features visible only in secondary views).
  - rationale: Routes may downsample or batch for memory, but forwarding every view prevents silent loss of user-supplied evidence.
  - reopen-trigger: If the minimum tier cannot retain all supplied views even when they are batched and downsampled.
  - evidence: The user asked for reconstruction from multiple images. Holding every view at the minimum tier is unmeasured until `T-008`.
  - fallback: When a tier cannot hold every view at once, the route processes them in sequential batches or at reduced resolution, and follows `A-106` if allocation still fails.
- A-094: Every job reports, per accepted view digest, whether the view was `conditioned`, `checked`, or `unused`.
  - definition: `conditioned` means the view was an input to the reconstruction, `checked` means it was compared with the result, and `unused` means it could not be registered and carries a diagnostic.
  - decision: Recorded under `A-051`.
  - evidence: Bookkeeping over view digests that the dispatcher already holds.
- A-040: Every output surface region is tagged `measured` only where it passes the support test, and `inferred` everywhere else.
  - definition: Tags are held per triangle or face group on the output of every reconstruction, repair, remesh, composition, and export stage. The support test passes where at least `support_views_min` accepted photos triangulate the region within `support_reprojection_max`, or an accepted calibrated depth prior agrees with it within `support_depth_max`. Generated geometry is `inferred` even where a photo shows it.
  - rejected-alternatives: Mixing invented and measured surfaces without labels; dropping tags during repair or export.
  - rationale: Makers printing functional parts must know which faces rest on measurement.
  - reopen-trigger: Only if no surface region is ever inferred.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` separates measured from hallucinated regions. Deriving support per triangle and carrying it through re-extraction is unverified until `T-011`, `T-006`, and `T-008`.
  - fallback: A region whose support cannot be established, or is lost in repair, re-extraction, or export, is tagged `inferred`.
- A-009: Organic solids are represented canonically as a closed volumetric signed-distance or occupancy field from which the exported mesh is extracted.
  - rejected-alternatives: Open surface meshes, unstructured triangle soups, or view-dependent radiance or splat clouds as the printable representation; a directly generated closed mesh as the canonical form.
  - rationale: Slicers need closed oriented solids, and one canonical field gives a single solidifying and extraction path however a generator emits its surfaces.
  - reopen-trigger: If printing toolchains accept volumetric fields or spline-based organic input directly.
  - evidence: `notes/Printable Watertight Mesh Production.md` documents that flexible dual-grid outputs carry no watertight or manifold guarantee and contain small holes, and that such triangle soups need winding-number or flood-fill re-voxelisation. Some field extractors also leave non-manifold edges or self-intersections, so every extraction is checked under `A-012`.
- A-010: Parametric parts are represented canonically as a typed, grammar-constrained intermediate representation compiled by a solid kernel, never as executable script.
  - definition: The representation covers sketch profiles, extrusions, Boolean operations, analytic fillets and chamfers, and feature dimensions.
  - rejected-alternatives: Evaluating general-purpose scripts in the client; unstructured token sequences; pure primitive trees (cannot express sketches or analytic fillets cleanly); direct boundary-representation topology prediction and constraint-solver graphs (design judgements, not evaluated in the audits); extending the operation set with lofts, sweeps, shells, and patterns (each adds kernel cases that the default mesh compiler cannot reproduce faithfully, for operations that simple printed parts seldom need).
  - rationale: Scripts bring remote-code-execution and resource-exhaustion hazards, unconstrained decoding often fails to compile on real photographs, and a sketch-and-Boolean schema maps directly onto deterministic kernels and manufacturing edits.
  - reopen-trigger: If a sandboxed scripting runtime shows no arbitrary-code exposure and a compilation failure rate no higher than the grammar-constrained route on the same real-photo benchmark; if direct boundary-representation prediction beats it on validity and on editability (the fraction of compiled faces changed outside the edited feature); or if dropped training programs exceed `op_drop_max` in the `T-009` data report.
  - evidence: `audit/arxiv-2410.03417.md` reports 34.7% invalid sequences on real photos and 9.27 times worse Chamfer distance than on synthetic renders, `audit/arxiv-2608.30617.md` reports 48.72% invalidity on real photos, `audit/arxiv-2412.14042.md` documents script-execution risks and kernel memory leaks, and `audit/browser-cad-kernels-n2.md` confirms that analytic fillets need a boundary-representation kernel.
- A-085: Any learned decoder that emits the parametric representation enforces its grammar at decode time.
  - decision: Recorded under `A-010`.
  - evidence: The invalidity rates cited under `A-010` come from decoders without grammar enforcement. The effect of enforcement on real photos is unmeasured until `T-009`.
- A-086: Structurally equal parametric representations serialise to byte-identical canonical form.
  - definition: Structural equality is judged after the schema normalises numerics, defaults, and ordering. It is not geometric equivalence.
  - decision: Recorded under `A-010`.
  - evidence: Property of the schema's normal form, tested in `T-007`.
- A-087: Equal parametric representations compile to identical geometry and topology on the same target and build.
  - definition: Export metadata that carries no geometry, such as timestamps, is excluded.
  - decision: Recorded under `A-010`.
  - evidence: Unverified for either kernel until `T-007`.
  - fallback: A kernel that varies between runs is run single-threaded.
- A-088: Equal parametric representations compile across targets within the geometric tolerances of the parity tolerance manifest.
  - decision: Recorded under `A-010`.
  - evidence: Unverified until `T-007` and `T-010` compare targets.
- A-095: A parametric route that extrudes a single-view profile takes its extrusion depth from a user-entered dimension.
  - definition: Export is blocked and the dimension requested until it is supplied. Side and rear faces of the extrusion are tagged `inferred`.
  - rejected-alternatives: Estimating depth from one image (uncalibrated monocular depth is ruled out by `A-011`); a silent default thickness.
  - rationale: One silhouette contains no out-of-plane dimension, so any automatic value would be invented.
  - reopen-trigger: If a promoted parametric decoder predicts out-of-plane dimensions within `scale_error_max` on real photos.
  - evidence: Follows from projective geometry; no device or model capability is assumed.
- A-011: Absolute millimetre scale is established exclusively from an explicit calibration signal.
  - definition: The signals are a user-entered linear measurement spanning at least `measurement_span_min` of a major object axis, a detected printed scale target with declared physical size, and a calibrated native depth prior that `A-090` accepts.
  - rejected-alternatives: Using uncalibrated monocular depth predictions as millimetres.
  - rationale: Audited learned depth and multi-view models show 13% to 31% relative error without external metric priors, which is centimetres on a 100 mm part.
  - reopen-trigger: If a commercially clean monocular scale estimator meets `scale_error_max` on independent close-range rigid-object benchmarks.
  - evidence: `notes/Printable Watertight Mesh Production.md` cites MoGe-2 unaligned metric depth error of 15.7% overall and 26.9% on close-range data, about 1 cm absolute error for one phone depth sensor, a 1.68 mm width outlier after manual scaling, and volume bias above 1% for marker-scaled phone stills but within it for video. `notes/Multi-View Object Reconstruction for 3D Printing.md` and `audit/arxiv-2509.13414.md` cite 13% images-only scale error and 22% to 31% unposed depth error for MapAnything, falling to 1% to 2% only with external metric poses or depth.
- A-089: Every accepted calibration signal type keeps worst-case linear-dimension error below `scale_error_max` on the versioned acceptance fixtures.
  - definition: The fixture manifest states each fixture's object size, capture conditions, sample count, and whether it is a photograph or a render. Error is judged on a known dimension other than the one used for calibration.
  - decision: Recorded under `A-011`.
  - evidence: Unmeasured until `T-005`. The marker and manual-scaling results cited under `A-011` show that the bar is demanding.
  - fallback: A signal type that misses the bar in some capture condition is refused in that condition with guidance to recapture or measure by hand.
- A-090: A native depth prior is refused as a scale signal unless its sensor model's qualified error bound at the capture range is below `scale_error_max` of the object's size.
  - definition: Qualification is a recorded accuracy run for that sensor model at stated ranges and surfaces, held as an evidence record under `A-120`.
  - decision: Recorded under `A-011`.
  - evidence: The one audited sensor study would fail this bar on small parts (`notes/Printable Watertight Mesh Production.md`).
  - fallback: No sensor model is qualified until a record exists. Its depth still guides reconstruction, and scale comes from user calibration.
- A-091: Scale calibration refuses every invalid signal with a diagnostic.
  - definition: Invalid means non-finite or non-positive values, degenerate endpoints or marker corners, a measurement shorter than `measurement_span_min`, a missing marker size, or missing depth calibration metadata.
  - decision: Recorded under `A-036`.
  - evidence: Such values otherwise produce silently mis-scaled parts.
- A-036: Export stays blocked while two accepted calibration signals disagree by more than `scale_conflict_max`, until the user resolves the conflict.
  - definition: Every pair of signals is compared, of the same or different types. A measurement is compared through endpoints marked on a posed view before reconstruction, or through the reconstructed major axis before export.
  - rejected-alternatives: Automatic precedence between signal types (silently picks one of two conflicting scales); averaging (yields a scale neither signal supports).
  - rationale: Only the user can tell which measurement is wrong.
  - reopen-trigger: If paired-signal benchmarks show that the default tolerance blocks valid pairs or passes mis-scaled ones.
  - evidence: Conflicting or mistyped measurements otherwise yield mis-scaled parts; the tolerance is unvalidated.
- A-049: A job is `uncalibrated` if and only if it has no accepted `A-011` calibration signal, whatever its images' metadata says.
  - evidence: Stripped image metadata does not invalidate an explicit measurement, and complete lens metadata alone gives no millimetre scale.
- A-050: Uncalibrated jobs are blocked from every printable-solid and exact boundary-representation export.
  - evidence: Prevents arbitrary-scale geometry from being shipped as dimensionally accurate parts.
- A-012: Every exported printable solid and exact boundary-representation solid has passed the topological gate.
  - definition: The gate requires a solid that is watertight, a two-manifold, consistently outward-oriented, free of self-intersection, free of degenerate elements, and of positive volume. Degenerate means an edge below `edge_min`, a face below `area_min`, duplicate vertices within `edge_min`, or adjacent faces folded beyond `fold_angle_max`. Positive volume means above `volume_min`. Coincident faces with zero clearance count as self-intersection. Predicates are decided exhaustively with exact arithmetic on the exported coordinates, never by sampling. The orchestrator runs the gate before it invokes any exporter, so a replacement exporter cannot bypass it.
  - rejected-alternatives: Leaving the check to slicers (each repairs differently and silently); sampling self-intersection on constrained hosts (can miss a defect).
  - rationale: A solid that fails any predicate has no well-defined interior, so it cannot be printed predictably.
  - reopen-trigger: If printing toolchains define a different validity contract for solid input.
  - evidence: `notes/Printable Watertight Mesh Production.md` documents generators and extractors that emit open boundaries, non-manifold edges, or self-intersections, and `notes/Multi-View Object Reconstruction for 3D Printing.md` notes that photos of an object on a table say nothing about its base. Evaluating the predicates on exact solids and the cost of the exhaustive self-intersection check on dense meshes are both unmeasured until `T-006` and `T-007`.
  - fallback: An exact solid is checked by the kernel's validity test at tolerance `edge_min` and by the full gate on its tessellation at `tess_chord_max` and `tess_angle_max`. A check that fails or cannot complete blocks that export, and a blocked exact export proceeds to `A-064`.
- A-042: An organic or other repairable solid that fails the topological gate is repaired automatically and must pass the gate again before export.
  - rejected-alternatives: Local surface repair that preserves untouched facets (no closure guarantee on open or tangled input); asking the user before every repair (interrupts the common case without giving a better choice).
  - rationale: Re-voxelising to a closed field is deterministic and always yields a closed result, and the deviation check catches the detail it can lose.
  - reopen-trigger: If a permissively licensed local repair passes the same fixtures with lower surface deviation.
  - evidence: `notes/Printable Watertight Mesh Production.md` describes winding-number and flood-fill re-voxelisation as standard routes, with winding numbers needing consistent triangle orientation. The realisation is `A-139`.
  - fallback: If orientation cannot be made consistent, use flood fill. If repair moves the surface by more than `repair_deviation_max` or still fails the gate, block printable export, show the defect report, and offer a thickened-shell rebuild that runs only if the user confirms it, warns that openings, clearances, and small parts may close or vanish, and must itself pass the gate.
- A-013: Every exported printable solid and exact boundary-representation solid is accompanied by a geometric printability report.
  - definition: The report gives minimum wall thickness, unsupported overhang zones against the declared build orientation, separate solid bodies, and static base stability as a toppling angle at uniform density, each with a verdict against the user-configured thresholds. Faces within `contact_epsilon` of the build plate are contact, not overhang. Enclosed voids are listed separately from solid bodies. A solid whose centre of mass lies outside its base, or whose base contact has no area, reports a toppling angle of zero; with several bodies, stability is reported per body. An exact solid is measured on its gate tessellation. Export fails if its report cannot be produced.
  - rejected-alternatives: Relying on the topological gate alone; leaving printability to slicers; neural printability estimation.
  - rationale: Closed solids can still be unprintable, and these four properties follow from geometry without a neural model.
  - reopen-trigger: If representative print failures show a defect class that the four metrics cannot detect.
  - evidence: `notes/Printable Watertight Mesh Production.md` notes that closure does not guarantee printability and that all four checks are plain geometry (design inference).
- A-092: The printability analyser returns exactly identical reports for repeat runs on the same solid, build, and host.
  - decision: Recorded under `A-013`.
  - evidence: Sample positions are derived from the geometry with no random source; tested in `T-006`.
- A-043: On an uncalibrated job, the printability report differs from a calibrated job's report only in marking every millimetre-based verdict `blocked (uncalibrated)`.
  - definition: Wall thickness and build-volume fit are millimetre-based. Overhang, body count, and stability are not.
  - evidence: Keeping one schema lets interfaces stay uniform while refusing meaningless millimetre verdicts.

### Licensing and Compliance Boundaries

- A-014: Every distributed code module and model weight, and every dataset, base checkpoint, and teacher used directly or transitively to produce a distributed weight, carries zero UK or EU territory exclusions.
  - definition: Distributed means bundled, optional, or fetched on demand. An exclusion that reaches outputs or derivatives counts.
  - rejected-alternatives: Bundling excluded models behind geolocation flags (still distributes them); separate regional builds or geo-fenced downloads (split compliance and testing across variants).
  - rationale: The user is likely in the UK or EU, and an excluded ancestor can taint outputs even when it is never shipped.
  - reopen-trigger: Only if the user opts into a build target outside the UK and EU or buys a licence that removes the restriction.
  - evidence: `notes/Image-to-3D Printing in the Browser.md` lists UK- and EU-excluded code and models, and `notes/Browser and On-Device 3D Models.md` and `audit/arxiv-2611.34141.md` record output and derivative restrictions. None of these files audits the territory terms of the training datasets behind any Phase 1 neural checkpoint.
  - fallback: Unknown, unaudited, unresolved, or conflicting territory terms count as excluded. An item is cleared only when the published terms of it and of every ancestor are pinned by URL, retrieval date, and digest in the manifest and contain no exclusion. Until then the weight is not distributed and its slot follows `A-122`.
- A-034: Every default code module and model weight carries a commercially usable licence.
  - definition: Default means bundled, or fetched and used without an explicit opt-in to a non-commercial component. Commercially usable means irrevocable worldwide commercial use, redistribution, modification, and unrestricted output use, with no revenue, user-count, or usage cap. This gate does not apply to training datasets in any phase (user decision D1).
  - rejected-alternatives: Shipping research-only components by default; banning optional non-commercial components outright (blocks a user's own research use); requiring commercial licences of upstream training datasets (ruled out by D1, since some default model weights derive from non-commercial or research-only datasets).
  - rationale: Commercially usable defaults preserve open distribution and downstream manufacturing use.
  - reopen-trigger: Only if the user selects a non-commercial research build, buys a licence for a restricted component, or reinstates dataset licence gating.
  - evidence: `notes/Image-to-3D Printing in the Browser.md` lists the non-commercial checkpoints excluded from default builds. Model cards show permissive weights with restricted ancestors: [`schirrmacher/ormbg`](https://huggingface.co/schirrmacher/ormbg) ([snapshot](http://web.archive.org/web/20260919044248/https://huggingface.co/schirrmacher/ormbg)) lists `P3M-10K`, `AIM-500`, and `PPM-100`, whose mattes are CC BY-NC-SA 4.0 ([`ZHKKKe/PPM`](https://github.com/ZHKKKe/PPM), [snapshot](http://web.archive.org/web/20251124112016/https://github.com/ZHKKKe/PPM)); [`PramaLLC/BEN2`](https://huggingface.co/PramaLLC/BEN2) ([snapshot](http://web.archive.org/web/20261214133305/https://huggingface.co/PramaLLC/BEN2)) lists `DIS5k` and a proprietary set; and [`facebook/sam2.1-hiera-tiny`](https://huggingface.co/facebook/sam2.1-hiera-tiny) (no snapshot available) derives from the research-only [`SA-1B`](https://ai.meta.com/datasets/segment-anything/) ([snapshot](http://web.archive.org/web/20261222191519/https://ai.meta.com/datasets/segment-anything/)).
  - fallback: Missing, unknown, pending, or conflicting commercial terms fail closed.
- A-096: The provenance manifest names every base checkpoint, teacher, and training dataset behind each distributed weight, with its licence and territory terms.
  - definition: A weight with no base or teacher declares `none` and the basis for it. An omitted field is an error.
  - decision: Recorded under `A-034`; disclosure replaces dataset licence gating.
  - evidence: The cards cited under `A-034` publish dataset lists for the default weights.
  - fallback: A weight whose ancestry is not published in full is not distributed.
- A-122: Every Phase 1 neural slot has a deterministic, weight-free component that fills it whenever no candidate weight for the slot is cleared for distribution.
  - definition: The choice is made at build time. A weight that is cleared but not yet downloaded leads to `A-119` instead, so quality never drops silently.
  - rejected-alternatives: Leaving the slot empty until a weight is cleared (drops a capability); shipping uncleared weights with a warning (breaks `A-014`).
  - rationale: The licence gate fails closed, so a capability that depended only on neural weights could disappear for reasons no engineering can fix.
  - reopen-trigger: If every slot has held at least two cleared weights across a full release cycle.
  - evidence: The methods are textbook algorithms named under "Phase 1 Components"; their quality on real photos is unmeasured until `T-011`.
- A-015: No distribution contains a strong-copyleft component.
  - definition: Strong copyleft means `GPL-1.0`, `GPL-2.0`, `GPL-3.0`, `AGPL-1.0`, and `AGPL-3.0`, in their `-only` and `-or-later` forms, whether bundled, optional, or fetched on demand. In a licence expression, `AND` passes only if every operand passes. `OR` passes if at least one operand passes and the manifest records that operand as elected. `WITH` passes only for an allowlisted licence and exception pair and otherwise takes its base licence's class. No GPL or AGPL exception pair is allowlisted.
  - rejected-alternatives: Isolating strong-copyleft tools in optional workers or on-demand downloads; running them on a server; licensing the whole application as strong copyleft; rejecting every `OR` expression (refuses a permission the licensor grants); accepting linking exceptions on strong-copyleft licences (their scope varies and needs legal judgement).
  - rationale: Client delivery distributes executables to end users and triggers source-disclosure duties across combined works.
  - reopen-trigger: Only if the whole application adopts a compatible strong-copyleft licence, a commercial alternative is bought, or a required component exists solely under such an exception pair.
  - evidence: `audit/browser-cad-kernels-n2.md` documents a GPL-2.0 client-side trigger for contour vectorisers, and `notes/Printable Watertight Mesh Production.md` records GPL-3.0 and AGPL-3.0 licences on repair and photogrammetry libraries. Licence texts: [GPL-2.0](https://www.gnu.org/licenses/old-licenses/gpl-2.0.txt) ([snapshot](http://web.archive.org/web/20261221152820/http://www.gnu.org/licenses/old-licenses/gpl-2.0.txt)), [GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.txt) ([snapshot](http://web.archive.org/web/20261221152303/http://www.gnu.org/licenses/gpl-3.0.txt)), and [AGPL-3.0](https://www.gnu.org/licenses/agpl-3.0.txt) ([snapshot](http://web.archive.org/web/20261219083306/https://www.gnu.org/licenses/agpl-3.0.txt)).
  - fallback: Any licence identifier outside the allowlist fails.
- A-016: Every distributed weak-copyleft component is an external module that the user can replace without rebuilding the core application.
  - definition: Weak copyleft means any LGPL version or `MPL-2.0`. Replaceable means, in a browser, swapping the module behind its pinned wrapper; on a native desktop, swapping the dynamic library in place, with local re-signing where the operating system enforces signatures; and on native mobile, a shipped kit that rebuilds, relinks, and re-signs a modified module with the user's own identity and runs it without core source or vendor keys.
  - rejected-alternatives: Linking weak-copyleft kernels statically into the core or merging them into the primary bundle; static linking with relinkable object files (cannot be replaced in a running browser distribution or loaded only when needed); omitting weak-copyleft kernels (forfeits exact boundary-representation export, for which the audit found no permissive equivalent).
  - rationale: Separation and replaceability are conditions of weak-copyleft compliance, alongside the notices and source duties of `A-044`.
  - reopen-trigger: If a permissively licensed analytic kernel reaches equivalent coverage, or a commercial grant or relicensing removes the obligations.
  - evidence: [LGPL-2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt) ([snapshot](http://web.archive.org/web/20261114143951/https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt)), [LGPL-2.0](https://www.gnu.org/licenses/old-licenses/lgpl-2.0.txt) ([snapshot](http://web.archive.org/web/20261219151347/http://www.gnu.org/licenses/old-licenses/lgpl-2.0.txt)), [LGPL-3.0](https://www.gnu.org/licenses/lgpl-3.0.txt) ([snapshot](http://web.archive.org/web/20261215005817/http://www.gnu.org/licenses/lgpl-3.0.txt)), and [MPL-2.0](https://www.mozilla.org/en-US/MPL/2.0/) ([snapshot](http://web.archive.org/web/20261222232631/https://www.mozilla.org/en-US/MPL/2.0/)). Signing: [macOS distribution signing](https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac) ([snapshot](http://web.archive.org/web/20261017213312/https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac/)), [Windows signing tools](https://learn.microsoft.com/en-us/windows/win32/seccrypto/cryptography-tools) (no snapshot available), [iOS provisioning profiles](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles) ([snapshot](http://web.archive.org/web/20261217022358/https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles)), and [Play App Signing](https://support.google.com/googleplay/android-developer/answer/9842756) ([snapshot](http://web.archive.org/web/20261223120646/https://support.google.com/googleplay/android-developer/answer/9842756)). Whether a relink kit satisfies LGPL-2.1 section 6 on a store-signed platform is a legal question that no source here settles.
  - fallback: A store-signed distribution that carries a weak-copyleft module is not published until `A-120` holds a licence clearance for it. If clearance is refused, or an operating system blocks a re-signed swap, that target uses a commercial licence for the kernel or a permissive exact kernel, keeping exact export.
- A-097: No weak-copyleft module is fetched or loaded by a job that does not use it.
  - decision: Recorded under `A-016`; eager loading was rejected because it imposes a multi-megabyte download on organic jobs.
  - evidence: The exact kernel's browser size is recorded under `A-029`.
- A-098: `MPL-2.0` components are absent from every default build, including as separate external modules.
  - definition: The rule covers code that is linked into, packaged with, or fetched by a shipped artefact, resolved per target. Build-time tools whose code reaches no shipped artefact are disclosed in the manifest and not banned.
  - decision: User decision D3.
  - evidence: The crates.io record for [`uniffi` 0.33.0](https://crates.io/api/v1/crates/uniffi/0.33.0) (no snapshot available) lists `MPL-2.0`, which is why the mobile bindings do not use it.
  - fallback: A dependency that cannot be freed of a shipped `MPL-2.0` component is replaced.
- A-044: Every distributed weak-copyleft component ships with a complete compliance bundle.
  - definition: The bundle holds the licence text, the text of any linking or runtime exception its licence carries, the corresponding source with pinned commit, patches, and build scripts, and terms that permit modification for the user's own use and reverse engineering for debugging those modifications. A written offer may stand in for the source except on native mobile, where the source and build scripts are packaged.
  - evidence: `audit/browser-cad-kernels-n2.md` confirms that `replicad-opencascadejs` 1.2.1 ships the LGPL-2.1 text but omits the Open CASCADE exception text, so the bundle must add it. The licence texts are cited under `A-016`.
  - fallback: A component whose bundle is incomplete is not distributed.

### Failure Modes and Recovery Contracts

- A-017: When persistent storage rejects a write for lack of capacity, the job enters a recoverable `storage-exhausted` state that names every rejected artefact, input, or weight.
  - definition: Metadata space for the state record is reserved before each stage launches. The job resumes from the last committed checkpoint at the same tier once capacity returns.
  - rejected-alternatives: Failing the job; evicting older artefacts automatically (destroys user data without consent).
  - rationale: Capacity is a condition the user can fix, so the job must survive it and say what it needs.
  - reopen-trigger: If hosts offer guaranteed storage reservations of the size a job needs.
  - evidence: [WHATWG Storage Standard](https://storage.spec.whatwg.org/) ([snapshot](http://web.archive.org/web/20261221140553/https://storage.spec.whatwg.org/)) and [MDN storage quotas](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria) ([snapshot](http://web.archive.org/web/20261220200156/https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria)) document browser quota rejection. Out-of-space behaviour on native hosts and the usability of reserved metadata space on each backend are unproven until `T-004`.
  - fallback: In this state the system offers the `A-100` reclaim list. If the state record itself cannot be written, relaunch probes free capacity before it treats an unfinished marker as memory exhaustion.
- A-099: A rejected or failed persistent write leaves every previously committed artefact intact.
  - decision: Recorded under `A-017`.
  - evidence: Follows from staged publication (`A-018`) and non-overwrite (`A-104`); tested by fault injection in `T-004`.
- A-100: The system lists stored jobs, cached weights, and unreferenced blobs with their sizes and deletes the items the user selects.
  - definition: Unreferenced blobs are also collected automatically. No artefact referenced by a retained job is removed without the user's confirmation.
  - decision: Recorded under `A-017`.
  - evidence: Sizes and references come from the job manifests that the store already holds.
- A-101: A persistent-storage write error other than lack of capacity ends in a recoverable `storage-error` state that names the affected item and the error.
  - decision: Recorded under `A-017`.
  - evidence: Device, permission, and backend errors are distinct from quota errors in the storage interfaces cited under `A-018`; tested by fault injection in `T-004`.
- A-045: When a stored artefact, input, or weight is missing or unreadable and its job manifest is intact, the job enters a recoverable `artefact-evicted` state that names every missing item.
  - definition: Unreadable includes bytes rejected under `A-103`, which are quarantined and removed from their address first.
  - evidence: [WebKit storage policy](https://webkit.org/blog/14403/updates-to-storage-policy/) ([snapshot](http://web.archive.org/web/20261210125746/https://webkit.org/blog/14403/updates-to-storage-policy/)) and the quota pages cited under `A-017` document eviction of script-writable storage. Removal of native application caches under storage pressure is an unverified assumption checked in `T-004`.
  - fallback: Browsers may evict a whole origin at once, which removes the manifest too and cannot be told apart from a first launch. The application then starts with an empty job store and offers job-bundle import and fresh input.
- A-102: An `artefact-evicted` job resumes, once capacity allows, by re-running or re-requesting every missing item from the earliest affected stage.
  - definition: Artefacts are recomputed, and inputs and weights are requested again.
  - evidence: The manifest records each artefact's producing stage and inputs (`A-039`).
- A-018: Every persistent write becomes visible only through one atomic publication step.
  - definition: Persistent writes cover stage artefacts, inputs, cached weights, and the job manifest, which holds the attempt markers. Data is staged under an unpublished name, and publication is an atomic rename or a single-transaction manifest swap.
  - rejected-alternatives: Writing in place with a completion flag (a reader can observe a torn file whose flag survived).
  - rationale: Interrupted writes from closed tabs, killed processes, or power loss must never look complete.
  - reopen-trigger: If a supported storage backend offers neither atomic rename nor transactions.
  - evidence: [MDN IndexedDB](https://developer.mozilla.org/en-US/docs/Web/API/IndexedDB_API) ([snapshot](http://web.archive.org/web/20261221054017/https://developer.mozilla.org/en-US/docs/Web/API/IndexedDB_API)), [MDN `IDBTransaction.durability`](https://developer.mozilla.org/en-US/docs/Web/API/IDBTransaction/durability) ([snapshot](http://web.archive.org/web/20261202122058/https://developer.mozilla.org/en-US/docs/Web/API/IDBTransaction/durability)), [POSIX `rename`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/rename.html) ([snapshot](http://web.archive.org/web/20261219223247/https://pubs.opengroup.org/onlinepubs/9799919799/functions/rename.html)), and [Windows `MoveFileEx`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexa) ([snapshot](http://web.archive.org/web/20261222012800/https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexa)). Atomic visibility after power loss is not evidenced for any native file system here.
  - fallback: Writers flush data before publishing and request the strictest durability the backend offers. Retention of the very last commit after power loss is not promised, and anything torn is rejected on read by `A-103`.
- A-104: No persistent write changes the bytes at a committed address.
  - definition: A committed address is a content-addressed blob key. The manifest head is not one, since it is replaced atomically. Writing digest-valid bytes to an address vacated by quarantine or eviction is not an overwrite.
  - decision: Recorded under `A-039`.
  - evidence: Property of content addressing; tested in `T-001` and `T-004`.
- A-105: A persistent write is committed only after its stored bytes match their reference digest.
  - definition: A blob's reference digest is its address, or the per-chunk digests in the manifest. The manifest carries its own embedded digest, which also covers its attempt markers. A weight's reference digest comes from the trust anchor shipped with the application.
  - decision: Recorded under `A-059`.
  - evidence: Tested by bit-flip injection in `T-001` and `T-004`.
- A-103: Every read of persistent data verifies its reference digest and returns no byte that fails it.
  - decision: Recorded under `A-059`.
  - evidence: Tested by bit-flip injection on every storage path in `T-001`, `T-004`, and `T-008`.
  - fallback: A rejected blob is handled under `A-045`. The previous manifest generation is kept until the next commit succeeds, so a rejected manifest falls back to it; if both fail, the job is reported lost and its inputs are requested again.
- A-019: The orchestrator persists an in-flight attempt marker before it launches any heavy stage or exact boundary-representation export.
  - definition: The marker's contents and clearing rules are those of the attempt-outcome table. The last attempted step is updated before each parametric compile step, image decode, and exact export.
  - rejected-alternatives: Classifying the cause of termination first (hosts do not reliably report why a tab or process ended); retrying once at the same tier (risks repeating the same out-of-memory kill).
  - rationale: Treating an unexplained death as memory exhaustion guarantees progress towards a tier that fits, at the cost of an occasional unnecessary quality step-down.
  - reopen-trigger: If hosts expose a reliable termination cause, or if deaths unrelated to memory are shown to cause most step-downs.
  - evidence: `notes/Browser and On-Device 3D Models.md` reports allocation failure inside a 4 GiB heap on large subjects. Tab and operating-system kills, marker durability across them, and the benefit of stepping down are design assumptions tested by injected kills in `T-004`.
  - fallback: If the marker cannot be written, the stage does not launch and `A-017` or `A-101` applies.
- A-106: An attempt that ran out of memory, or died with its marker unfinished, resumes from the last committed checkpoint at the next lower memory tier.
  - definition: Applies to rows 9 and 10 of the attempt-outcome table and repeats until the stage completes or the minimum tier is reached.
  - decision: Recorded under `A-019`.
  - evidence: As for `A-019`.
- A-109: An unfinished marker whose step is parametric compilation, image decoding, or exact boundary-representation export leads to that step's own outcome instead of a memory step-down.
  - definition: Rows 11 to 13 of the attempt-outcome table give the outcomes.
  - rejected-alternatives: Applying the memory rule to every death (hides compiler and decoder faults behind quality loss and retries the same bad input).
  - rationale: These steps run third-party parsers and kernels whose crashes are input-dependent, so a lower memory tier would not help.
  - reopen-trigger: If injected-fault tests show that most such deaths are memory exhaustion.
  - evidence: `audit/arxiv-2412.14042.md` documents kernel crashes and leaks during parametric compilation.
- A-107: A stage that exhausts memory at the minimum tier is retried once on the CPU backend at that tier before the job halts.
  - decision: Recorded under `A-019`.
  - evidence: The CPU backend uses host memory rather than adapter memory, so it can succeed where the GPU attempt could not. The benefit is unmeasured until `T-004` and `T-010`.
- A-108: A job that still exhausts memory halts cleanly with its last committed checkpoint retained and a report of what the failed stage needs.
  - definition: The report gives the failed stage's estimated peak at the minimum tier in bytes and how it was derived. The user is offered export of completed intermediate geometry, labelled as non-printable diagnostic data and unitless on uncalibrated jobs, and export of the job bundle (committed manifest plus artefacts) for a host with more memory. A clean halt never relaunches itself.
  - evidence: Every stage contract declares its estimate (`T-001`); halt and transfer are tested in `T-004`.
- A-020: After GPU or neural-accelerator context loss, the stage resumes from its last committed checkpoint on a device re-acquired by a single attempt, or on the CPU backend if that attempt fails or the context is lost again.
  - definition: The single attempt is counted per stage. Completed tiles or views are reused only if they were durably committed at the same tier and precision with valid digest and fencing token.
  - rejected-alternatives: Unlimited re-acquisition (can loop on a faulty driver); immediate CPU fallback (slow after a transient reset).
  - rationale: One retry covers transient resets while bounding the work lost to a faulty device.
  - reopen-trigger: If recorded losses show that a second re-acquisition usually succeeds.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` records a browser device-loss bug that skipped remaining depth maps until a fix. It gives no evidence on native accelerators, submission abort, or re-acquisition.
  - fallback: An opaque error (one the backend adapter cannot classify as context loss) or a dispatch that the backend cannot abort ends the worker and continues on the CPU backend. A host without a terminable boundary retires the affected thread as in `A-021` and runs the CPU fallback outside it.
- A-110: No output of a submission that was in flight at context loss is ever committed.
  - decision: Recorded under `A-020`.
  - evidence: Commits are fenced and digest-checked (`A-035`, `A-105`); tested by injected loss in `T-003`.
- A-021: On user cancellation or stage timeout, the active worker boundary has ended and its uncommitted buffers, handles, and scratch files are reclaimed before the stage and then its job are marked terminal.
  - definition: A boundary has ended when its exit is observed, or when termination was issued on a host that cannot observe exit. Rows 3 to 6 of the attempt-outcome table give the resulting states.
  - rejected-alternatives: Marking the job terminal at once and reclaiming later (starves the next job of memory); cooperative cancellation everywhere (a hung kernel never reaches a checkpoint).
  - rationale: Hangs in optimisation, decoding, or tessellation can be ended only by destroying the boundary.
  - reopen-trigger: If a host guarantees reclamation without ending the boundary.
  - evidence: [MDN `Worker.terminate()`](https://developer.mozilla.org/en-US/docs/Web/API/Worker/terminate) ([snapshot](http://web.archive.org/web/20261202035434/https://developer.mozilla.org/en-US/docs/Web/API/Worker/terminate)) states that a worker is stopped at once, and browsers give no exit event. Native process exit is observable by the parent; reclamation timing on each host is tested in `T-004`.
  - fallback: A scratch file that cannot be deleted is quarantined and deleted once exit is observed or on restart. Where a stage runs in a thread that cannot be ended, it checks for cancellation between work units at least every `cancel_interval_max`. Its attempt's commits are rejected at once and the terminal state is set, while the thread is retired: it accepts no further work, no other attempt reads its buffers or scratch files, and both are reclaimed when the thread returns or the process restarts.
- A-111: An orchestrator-side watchdog outside the worker times out a stage that sends no progress heartbeat within `heartbeat_timeout` or runs past `stage_deadline`.
  - definition: A heartbeat is sent only when completed work advances. A stage that cannot report completed work units is governed by the deadline alone. An exact boundary-representation export uses `brep_timeout` as its deadline. All limits are configurable.
  - decision: Recorded under `A-021`.
  - evidence: Tested with instrumented and uninstrumented mock stages in `T-004`; the default limits are unvalidated.
- A-112: Time during which the host is suspended or the application is backgrounded does not count towards a stage timeout.
  - decision: Recorded under `A-021`.
  - evidence: [MDN Page Visibility API](https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API) ([snapshot](http://web.archive.org/web/20261222235545/https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API)) documents visibility events and timer throttling in background tabs. Suspension signals on native hosts are unverified until `T-004`.
  - fallback: Where suspension cannot be detected, any gap between two watchdog ticks counts as at most one `watchdog_tick`.
- A-035: A reply or commit that carries a superseded, cancelled, or timed-out attempt's fencing token is rejected.
  - definition: Tokens increase strictly per job and are persisted before each attempt starts, including every export attempt.
  - rejected-alternatives: Timestamps (clocks can repeat or go backwards); trusting worker termination alone (replies already queued still arrive).
  - rationale: Delayed replies race with cancellation, retries, and backgrounding, and only a durable monotonic token orders them.
  - reopen-trigger: If a supported host cannot persist the token before launch.
  - evidence: Tested with delayed, dropped, and post-relaunch replies in `T-001` and `T-004`.
- A-113: At most one orchestrator instance owns a job at a time.
  - definition: Ownership is an exclusive lock that the host releases when the instance ends. Another instance opens the job read-only and acts on an unfinished marker only after acquiring the lock.
  - rejected-alternatives: Lease files with expiry times (a suspended owner can wake after its lease expired).
  - rationale: Without ownership, a second tab or application instance would treat a live attempt as a crashed one.
  - reopen-trigger: If a supported host offers no lock that is released on process death.
  - evidence: [MDN Web Locks API](https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API) ([snapshot](http://web.archive.org/web/20261221131644/https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API)) gives origin-wide exclusive locks. Release on tab or process death is tested in `T-004`.
  - fallback: Where no such lock exists, a second instance stays read-only until the user confirms that the first has closed.
- A-052: Before it marks a stage `timed-out` or `cancelled`, the orchestrator adopts any digest-valid commit of the stage's complete final output made under the active attempt's token.
  - definition: Adoption and token retirement are one atomic manifest update. A partial commit of tiles or views does not complete a stage.
  - evidence: Prevents discarding a stage whose output was committed just before its reply was lost.
- A-022: The ingestion stage marks every unreadable, unsupported, or over-bound image `rejected` before allocating its pixel buffer.
  - definition: The supported encodings and the byte and pixel bounds are declared in `T-005`. Corruption that shows only during decoding also marks the image `rejected` and releases its buffer.
  - evidence: User photo sets mix corrupt files, unsupported encodings, and oversized images, and headers state dimensions before decoding.
- A-114: No rejected, crashing, or metadata-poor image causes another valid image in its batch to be dropped.
  - evidence: Decoder isolation is unverified until `T-005`.
  - fallback: Each image is decoded in an isolated decoder that is restarted after a fault. Where the host cannot isolate a decoder, row 12 of the attempt-outcome table retries the suspect image alone and rejects it only if the process dies again.
- A-046: The ingestion stage marks an accepted image that lacks lens or scale metadata `uncalibrated`.
  - evidence: Messaging and social applications routinely strip lens metadata from usable photographs.
- A-047: A batch with no valid image ends in a diagnosed failure that names every submitted input with its own rejection reason.
  - evidence: Continuing without an accepted image would only produce misleading downstream errors.
- A-023: Every failed parametric compilation surfaces a diagnostic that states the failure reason.
  - definition: Failure means an error, crash, or timeout; an empty solid; a volume below `volume_min`; a non-finite coordinate; extents beyond `build_volume` on a calibrated job; a failed topological gate; or a partial solid, in which any declared feature failed, is missing, or had no geometric effect above `volume_min`. When the compiler reports an error on a declared feature, or the per-feature check flags one, the diagnostic names that feature and its operation. Otherwise it names the last attempted step.
  - rejected-alternatives: Exporting a partial solid with a warning (functional parts would silently miss features).
  - rationale: Parametric output is used for parts that must fit, so a user needs to know which feature failed.
  - reopen-trigger: If real-photo compilation failure falls below `cad_invalid_max` on every route.
  - evidence: `audit/arxiv-2410.03417.md` (34.7% real-photo invalidity), `audit/arxiv-2608.30617.md` (48.72%), and `audit/arxiv-2609.34494.md` (23% even on synthetic input after reinforcement learning).
- A-115: The parametric stage makes at most `repair_retries_max` grammar-constrained repair retries per compilation before it reports failure.
  - decision: Recorded under `A-023`.
  - evidence: `audit/arxiv-2609.34494.md` supports retry loops in principle; the limit is an unvalidated default until `T-007` records retry outcomes.
- A-116: The result of a failed parametric compilation is never exported or repaired as geometry.
  - decision: Recorded under `A-023`.
  - evidence: Solidifying repair would erase the exact features that make the part functional.
- A-048: After a parametric failure diagnostic, the system offers a handoff to organic reconstruction that preserves views, masks, poses, calibration signals, and calibration status.
  - evidence: All of these are committed artefacts that both routes read through the same schemas.
- A-117: The system never substitutes an organic mesh for a parametric part without the user's explicit selection.
  - evidence: Functional parts need exact dimensions, so a silent organic approximation risks an unusable print.
- A-024: Every weight download that fails or does not match its expected digest is rejected without leaving a byte in the artefact store or any platform network cache.
  - definition: Failure covers protocol errors, connection or transport-security errors, `download_timeout`, `download_stall`, and a media type outside the configured accepted set, including a missing media-type header. A download with no expected digest in the trust anchor shipped with the application is refused.
  - rejected-alternatives: Trusting digests served by the registry (a compromised registry can serve a matching pair); caching first and verifying later.
  - rationale: Captive networks and outages are common in workshops, and a poisoned cache would outlive them.
  - reopen-trigger: If the application adopts signed registry metadata whose key is part of the trust anchor.
  - evidence: [MDN `Request.cache`](https://developer.mozilla.org/en-US/docs/Web/API/Request/cache) ([snapshot](http://web.archive.org/web/20261216223020/https://developer.mozilla.org/en-US/docs/Web/API/Request/cache)) documents that `no-store` neither reads nor updates the browser cache. Native client cache behaviour is unverified until `T-008`.
  - fallback: Where a platform cache cannot be bypassed, downloads use an HTTP client that has no cache.
- A-118: A failed weight download is retried only on the user's action, from a queue that survives relaunch.
  - decision: Recorded under `A-024`; automatic retry loops were rejected because they waste metered connections and hide outages.
  - evidence: The queue is stored in the job store.
  - fallback: Queue writes follow `A-018`, `A-017`, and `A-045`.
- A-053: Without network access, every route whose own weights and inputs are stored locally still completes.
  - evidence: Stages read only stored artefacts (`A-039`), so they need no connection once their inputs are present; tested with networking disabled in `T-008`.
  - fallback: A cached weight that proves unreadable or evicted while offline counts as missing.
- A-119: A job that no locally available route can serve because weights are missing ends in a resumable `missing-weights` state.
  - evidence: Tested with empty and partly filled weight stores in `T-008`.
- A-054: Whenever required weights are missing or a download is rejected, the application shows the exact identifier of each affected weight.
  - evidence: Users need identifiers to retry or to provision weights before going offline.

### C4 System Context Diagram (Implementation-Agnostic)

```mermaid
C4Context
    title System Context diagram for Image-to-3D Printable Model System

    Person(maker, "Maker or Designer", "Supplies 1+ object photos, optional scale targets or measurements, and printer thresholds (A-001, A-011)")
    Person(mlEng, "Model and Kernel Author", "Supplies custom-trained or clean-room stage modules behind versioned contracts (A-007, A-014)")

    System(i2p, "Image-to-3D Printable System", "Runs identically in desktop browsers, mobile browsers, and native apps to generate verified organic or parametric printable solids (A-001, A-002, A-005, A-008)")

    System_Ext(registry, "Model Weight Registry", "Serves verified UK/EU-clean weight artefacts on demand with offline fallback when unreachable (A-014, A-024)")
    System_Ext(sensors, "Optional Native Capture Sensors", "Provides optional calibrated local depth maps (scale signal) or pose-only camera poses on equipped native hardware (A-038, A-011)")
    System_Ext(slicer, "3D Printer Slicer or CAD Tool", "Consumes verified watertight solids, printability reports, or optional B-rep CAD exports (A-009, A-010, A-012, A-013)")

    Rel(maker, i2p, "Submits photos, selects mode, enters scale measurement, inspects printability report")
    Rel(mlEng, i2p, "Publishes contract-compliant stage modules and provenance manifests")
    Rel(i2p, registry, "Downloads missing UK/EU-clean weight artefacts for local caching")
    Rel(sensors, i2p, "Supplies optional calibrated depth priors (A-011) and pose-only camera poses (A-038)")
    Rel(i2p, slicer, "Exports verified watertight solid geometry, printability diagnostics, and optional B-rep CAD")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Technology-Specific Realisation

This section maps the claims above onto concrete languages, runtimes, kernels, packaging targets, and phased model choices. Replacing any choice below leaves the implementation-agnostic claims intact.

### Core, Compute, and Storage

- A-025: Orchestration, calibration, geometry, and printability logic is implemented exclusively in one modular Rust workspace.
  - definition: A thin binding satisfies this when it only marshals calls to an existing third-party C or C++ library behind a Rust trait. MIT `replicad` inside the optional `A-029` worker, with its loader and pinned bridge glue, is the only JavaScript geometry exception. Any other geometry, calibration, printability, or export logic in JavaScript, TypeScript, Swift, or Kotlin breaks the claim.
  - rejected-alternatives: TypeScript or JavaScript core (poor SIMD and GPU access, garbage-collection churn on geometry); Python core (no practical browser runtime without very large native extension bundles); C++ through Emscripten (links geometry kernels directly but gives up memory safety on untrusted input, `wasm32-unknown-unknown` portability, and Cargo's licence transparency).
  - rationale: One memory-safe codebase shares formats and numerics across web, desktop, and mobile without duplicated logic.
  - reopen-trigger: If a critical geometry or inference dependency cannot be bound or compiled from Rust on both `wasm32` and mobile targets.
  - evidence: WebSfM `v1.0.0` ([arXiv:2612.31255](https://arxiv.org/abs/2612.31255), [snapshot](https://web.archive.org/web/20261222154516/https://arxiv.org/abs/2612.31255)) and `v1.2.0` ([`fdahle/websfm`](https://github.com/fdahle/websfm), [snapshot](http://web.archive.org/web/20261222154540/https://github.com/fdahle/websfm)) show Rust photogrammetry compiled to WebAssembly and WebGPU. WebSfM keeps track building, filtering and fusion, georeferencing, and exporters in JavaScript, so it is not precedent for a Rust-only logic boundary; `A-150` covers the port. No mobile build evidence exists yet.
  - fallback: Where a C++ binding fails a target build, a Rust implementation behind the same `A-007` contract replaces it. `manifold-rust` is one candidate whose version, licence, and target builds are unaudited and must pass `T-002` first.
- A-055: Core workspace crates compile for `wasm32-unknown-unknown`, `aarch64-apple-ios`, `aarch64-linux-android`, and every host desktop target.
  - definition: The core crates are `core-contracts`, `artefact-store`, `orchestrator`, `ingestion-calibration`, `fiducial`, `solid-engine`, `cad-ir`, and `measured-recon`. Every other crate is an adapter crate.
  - rejected-alternatives: Platform code inside core crates behind conditional compilation (hides platform leaks until packaging).
  - rationale: Keeping foreign interfaces, host bindings, and native backends in adapter crates makes every core invariant compile identically everywhere.
  - reopen-trigger: If a core dependency needs a target-specific wrapper that cannot live in an adapter crate.
  - evidence: No Rust source exists yet, so this is a requirement that `T-001` and each later crate-owning task check per target.
  - fallback: Code that fails a target moves to an adapter crate behind its `A-007` contract, or is replaced by a target-neutral Rust implementation.
- A-123: Core workspace crates contain no platform-specific construct.
  - definition: The constructs are browser-only or operating-system-only types, the banned `std` items listed in the workspace lint configuration, target-specific Cargo dependency tables, and `cfg` gates on operating system, `target_arch`, or `target_family`.
  - decision: Recorded under `A-055`.
  - evidence: Checked by `scripts/check_purity.sh`, whose rules are proven by injected violations in `T-001`.
- A-026: Portable GPU compute runs WGSL kernels through `wgpu` 31.0.1.
  - rejected-alternatives: ONNX Runtime Web default operators on every target (no sparse 3D convolution, naive `Conv3d`, patchy `grid_sample`, 32-bit WebAssembly only); direct WebGPU bindings (duplicate the native abstraction that `wgpu` provides); WebGL2 (no general compute shaders or storage buffers); WebNN (uneven browser availability for sparse 3D and custom attention); Burn or Candle unmodified (design judgement, not evaluated: no evidence yet that either supports the fused sparse-3D and tiled INT4 kernels needed here).
  - rationale: One portable GPU floor serves desktop and mobile browsers and native hosts without a separate shader pipeline per platform.
  - reopen-trigger: If ONNX Runtime Web ships 64-bit WebAssembly plus fused sparse-3D and tiled-attention kernels that run the `T-003` workload at least as fast as these on every browser engine; if Burn or Candle runs those kernels within the parity tolerances; or if the browser compute module exceeds `gpu_bundle_max`.
  - evidence: The crates.io record for [`wgpu` 31.0.1](https://crates.io/api/v1/crates/wgpu/31.0.1) (no snapshot available) gives its MIT OR Apache-2.0 licence; see also its [documentation](https://docs.rs/wgpu/31.0.1/wgpu/) (no snapshot available). [ONNX Runtime PR 25181](https://github.com/microsoft/onnxruntime/pull/25181) ([snapshot](https://web.archive.org/web/20261222155209/https://github.com/microsoft/onnxruntime/pull/25181)) removed incomplete 64-bit builds. [WebNN implementation status](https://webmachinelearning.github.io/webnn-status/) ([snapshot](http://web.archive.org/web/20261205214301/https://webmachinelearning.github.io/webnn-status/)) shows its browser coverage. Bundle size and mobile browser behaviour are unmeasured until `T-003`.
  - fallback: Where WebAssembly SIMD or shared-memory threads are missing, CPU kernels run scalar and single-threaded.
- A-124: Before dispatch, the portable backend requests the adapter's buffer and binding limits and plans every allocation within the granted values.
  - decision: Recorded under `A-026`.
  - evidence: The [WebGPU specification](https://www.w3.org/TR/webgpu/) ([snapshot](https://web.archive.org/web/20261222154614/https://www.w3.org/TR/webgpu/)) defaults `maxBufferSize` to 256 MiB and `maxStorageBufferBindingSize` to 128 MiB, and [web3dsurvey](https://web3dsurvey.com/webgpu/limits/maxStorageBufferBindingSize) ([snapshot](https://web.archive.org/web/20261222154704/https://web3dsurvey.com/webgpu/limits/maxStorageBufferBindingSize)) shows 41% of Android and 82% of iOS reports reaching 1 GiB.
  - fallback: An adapter whose limits fall below `tile_min` is unusable under `A-002`.
- A-125: The portable backend widens FP16 weights to FP32 per tile whenever the adapter lacks `shader-f16`.
  - decision: Recorded under `A-026`.
  - evidence: [web3dsurvey](https://web3dsurvey.com/webgpu/features/shader-f16) ([snapshot](https://web.archive.org/web/20261222160302/https://web3dsurvey.com/webgpu/features/shader-f16)) reports about 94% availability.
- A-126: Every intermediate tensor chunk on a mobile adapter is smaller than `mobile_chunk_max`.
  - definition: A mobile adapter is one on an iOS, iPadOS, or Android host, detected without relying on a user agent that may request desktop sites. A host whose class cannot be determined counts as mobile. The rule holds whether or not `shader-f16` is present.
  - decision: Recorded under `A-026`.
  - evidence: The bound is half the default binding limit cited under `A-124`, so several tile buffers fit beside runtime overhead. Device measurements that contradict it revise the value.
- A-056: Native builds dispatch every kernel that the selected native backend implements through the shared `ComputeBackend` trait.
  - rejected-alternatives: Running native builds only through `wgpu`; separate per-vendor inference paths (break stage replaceability under `A-007`).
  - rationale: Native backends can use matrix units and neural accelerators directly while one contract keeps results comparable under `A-037`.
  - reopen-trigger: If `wgpu` on native hosts matches native kernels on the `T-003` workload.
  - evidence: The vendor interfaces are documented under `A-128` and `A-129`. No dispatch has been built.
  - fallback: Where a native backend is unavailable or fails to initialise, use `wgpu`, then the CPU backend.
- A-127: `ComputeBackend` signatures expose no vendor-specific type.
  - decision: Recorded under `A-056`.
  - evidence: Checked over all Cargo features by a source rule proven with an injected violation in `T-003`.
- A-128: Every native platform family ships its required native GPU backend.
  - definition: The required backends are Metal with MPS on Apple platforms, CUDA or Vulkan on desktop Linux and Windows, and Vulkan on Android. Vulkan is bound through `ash`. TensorRT is deferred until profiling shows that CUDA misses its workload targets.
  - decision: Recorded under `A-056`.
  - evidence: [Apple Metal](https://developer.apple.com/metal/) ([snapshot](http://web.archive.org/web/20261222091141/https://developer.apple.com/metal/)), [CUDA Toolkit EULA](https://docs.nvidia.com/cuda/eula/index.html) ([snapshot](http://web.archive.org/web/20261221183010/https://docs.nvidia.com/cuda/eula/index.html)), [`ash`](https://github.com/ash-rs/ash) (`0.38.0+1.3.281`, MIT OR Apache-2.0, [snapshot](http://web.archive.org/web/20260629180204/https://github.com/ash-rs/ash)), and [Vulkan](https://www.vulkan.org/) ([snapshot](http://web.archive.org/web/20261221144205/https://www.vulkan.org/)).
- A-129: Every native platform family ships one neural-accelerator execution path, used where the host exposes such an accelerator.
  - definition: The paths are Core ML on Apple platforms, LiteRT delegates on Android, Windows ML on Windows, and OpenVINO on Linux. Each implements `ComputeBackend` and passes the same contract tests as the GPU backends.
  - rejected-alternatives: Deferring neural accelerators outside Apple platforms (the user's native requirement names them); NNAPI (deprecated in Android 15) and DirectML (in sustained engineering, with new work moved to Windows ML) as the long-term paths.
  - rationale: The native requirement names neural accelerators, so a GPU-only minimum on Android, Windows, and Linux would silently narrow it.
  - reopen-trigger: If a vendor retires one of these runtimes or a licence change makes it undistributable.
  - evidence: [Core ML](https://developer.apple.com/documentation/coreml) ([snapshot](http://web.archive.org/web/20261216214612/https://developer.apple.com/documentation/coreml)); [NNAPI migration guide](https://developer.android.com/ndk/guides/neuralnetworks/migration-guide) ([snapshot](http://web.archive.org/web/20261221144725/https://developer.android.com/ndk/guides/neuralnetworks/migration-guide)); [LiteRT](https://github.com/google-ai-edge/LiteRT) (Apache-2.0, [snapshot](http://web.archive.org/web/20261212043434/https://github.com/google-ai-edge/LiteRT)); [DirectML status](https://learn.microsoft.com/en-us/windows/ai/directml/dml) ([snapshot](http://web.archive.org/web/20261213181138/https://learn.microsoft.com/en-us/windows/ai/directml/dml)); [Windows ML](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/overview) ([snapshot](http://web.archive.org/web/20261222055436/https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/overview)); [OpenVINO](https://github.com/openvinotoolkit/openvino) (Apache-2.0, [snapshot](http://web.archive.org/web/20261208121107/https://github.com/openvinotoolkit/openvino)). None has been run here.
  - fallback: Where no accelerator hardware is available to test, the path runs on its runtime's CPU device and stays unadvertised under `A-120`. A kernel that the accelerator lacks runs on the GPU or CPU backend.
- A-057: The `wgpu` and CPU SIMD backends execute versioned block-wise INT4 and INT8 weights and FP16 weights tile by tile, without widening a whole model.
  - rejected-alternatives: Widening INT4 or INT8 weights to FP32 at load (exceeds mobile memory); leaving INT8 Phase 1 checkpoints unsupported.
  - rationale: Per-tile dequantisation fits compact custom tiers and INT8 Phase 1 checkpoints inside mobile memory without separate format converters.
  - reopen-trigger: If per-tile dequantisation falls below `dequant_ratio_min` or breaches the parity tolerances on a mobile adapter class.
  - evidence: INT4 and INT8 per-tile kernels are unmeasured here. `notes/Browser and On-Device 3D Models.md` reports naive int8 and int4 quality failures in a native-runtime ONNX port of TripoSG, and slower weight-only quantisation of Step1X-3D on a desktop GPU; neither was measured in a browser.
  - fallback: Where an INT4 or INT8 kernel fails its gate on a backend, the same model runs from FP16 weights, widened per tile where needed, at a lower governor tier.
- A-130: Every backend rejects a weight file with an incompatible format version before executing it.
  - decision: Recorded under `A-057`.
  - evidence: The format header carries its version; tested in `T-003`.
- A-027: Browser hosts store artefact data through Origin Private File System synchronous access handles, or as chunked IndexedDB blobs where those handles are unavailable.
  - definition: In both cases the job manifest lives in IndexedDB, and one strict-durability transaction publishes staged data. Unavailable means that the interface is absent or that creating a handle is refused.
  - rejected-alternatives: `localStorage` or whole in-memory blobs (too small, or exhaust tab memory).
  - rationale: Synchronous handles give fast seekable storage inside a dedicated worker, and IndexedDB covers every other browser context.
  - reopen-trigger: If a supported browser drops synchronous handles, or IndexedDB quotas prove too small for balanced-tier jobs.
  - evidence: [MDN `FileSystemSyncAccessHandle`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemSyncAccessHandle) ([snapshot](http://web.archive.org/web/20261212140229/https://developer.mozilla.org/en-US/docs/Web/API/FileSystemSyncAccessHandle)) documents the dedicated-worker and secure-context conditions. [ONNX Runtime large models](https://onnxruntime.ai/docs/tutorials/web/large-models.html) ([snapshot](https://web.archive.org/web/20261222154642/https://onnxruntime.ai/docs/tutorials/web/large-models.html)) documents the 4 GiB WebAssembly and roughly 2 GiB `ArrayBuffer` limits that force chunking. [MDN `StorageManager.persist()`](https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/persist) ([snapshot](http://web.archive.org/web/20261220195925/https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/persist)) notes that browsers may refuse persistence.
  - fallback: The application requests persistent storage before the first job, tells the user when it is refused, and then relies on `A-045`.
- A-131: Native hosts write artefacts through error-returning file calls into physically preallocated files.
  - rejected-alternatives: Writable memory mapping (a full disk or truncated file kills the process instead of returning an error).
  - rationale: Capacity failure must surface as an error that `A-017` can handle.
  - reopen-trigger: If a supported platform offers mapped writes that report capacity errors.
  - evidence: [`posix_fallocate`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/posix_fallocate.html) ([snapshot](http://web.archive.org/web/20260730161535/https://pubs.opengroup.org/onlinepubs/9799919799/functions/posix_fallocate.html)), [Apple `fcntl` preallocation](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html) ([snapshot](http://web.archive.org/web/20261214213519/https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html)), and [Windows `SetFileInformationByHandle`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle) ([snapshot](http://web.archive.org/web/20261206120654/https://learn.microsoft.com/en-us/windows/win32/api/FileAPI/nf-fileapi-setfileinformationbyhandle)).
  - fallback: Where a file system cannot preallocate, writes still return capacity errors and `A-017` applies.
- A-132: Native hosts memory-map only committed artefacts, read-only, in application-private storage that no other process can truncate.
  - definition: A committed artefact on removable, networked, or user-visible storage, or one whose job this instance does not own, is read through error-returning calls and never mapped. The choice is made before mapping; recovery from truncation under a live mapping is not attempted.
  - rejected-alternatives: Mapping any file and recovering from the fault (needs process-wide signal or exception handlers that differ per platform).
  - rationale: Access beyond the end of a truncated file raises a fatal fault, so the safe rule is never to map a file that can shrink.
  - reopen-trigger: If mapped reads miss `override_ratio_max` against error-returning reads.
  - evidence: [Linux `mmap`](https://man7.org/linux/man-pages/man2/mmap.2.html) ([snapshot](http://web.archive.org/web/20261220235223/https://man7.org/linux/man-pages/man2/mmap.2.html)) documents `SIGBUS` beyond the end of a file, and [Windows file views](https://learn.microsoft.com/en-us/windows/win32/memory/reading-and-writing-from-a-file-view) ([snapshot](http://web.archive.org/web/20260903030141/https://learn.microsoft.com/en-us/windows/win32/memory/reading-and-writing-from-a-file-view)) document `EXCEPTION_IN_PAGE_ERROR` when the backing store fails.
- A-058: Browser hosts run each heavy stage in a disposable Web Worker that is terminated when the stage exits.
  - rejected-alternatives: One long-lived worker for all stages (retains fragmented heaps).
  - rationale: Ending the worker is the only heap reclamation a browser page can request.
  - reopen-trigger: If browsers ship a memory-reclaiming worker reset.
  - evidence: The termination semantics are cited under `A-021`. How soon each engine returns the memory is unmeasured until `T-004`.
  - fallback: Memory not yet reclaimed counts against the next stage's budget (`A-006`).
- A-133: Native hosts run each heavy stage in a disposable helper process wherever the host sandbox permits one.
  - definition: A host whose sandbox forbids helper processes uses in-process threads under the `A-006` fallback. A host that permits them never does.
  - rejected-alternatives: Requiring helper processes on every host (some mobile sandboxes forbid them).
  - rationale: Process exit reclaims memory and contains native crashes.
  - reopen-trigger: If mobile platforms permit helper processes for stage isolation.
  - evidence: [Apple App Sandbox](https://developer.apple.com/documentation/security/app-sandbox) ([snapshot](http://web.archive.org/web/20261205143127/https://developer.apple.com/documentation/security/app-sandbox)), [Android services](https://developer.android.com/guide/components/services) ([snapshot](http://web.archive.org/web/20231202231927/https://developer.android.com/guide/components/services)), and [Android SELinux](https://source.android.com/docs/security/features/selinux) ([snapshot](http://web.archive.org/web/20261220215156/https://source.android.com/docs/security/features/selinux)).
- A-059: Every persistent-data digest is SHA-256.
  - definition: Browser hosts compute it with Web Crypto `SubtleCrypto.digest()` and native hosts with a native implementation, behind one digest trait.
  - rejected-alternatives: Non-cryptographic hashes such as xxHash (no collision resistance against hostile downloads); BLAKE3 (no Web Crypto support); SHA-512 (longer keys without need).
  - rationale: SHA-256 is built into every target and standard audit tooling.
  - reopen-trigger: If digest work exceeds `hash_share_max` of stage I/O time, or SHA-256 collision resistance is broken.
  - evidence: [MDN `SubtleCrypto.digest()`](https://developer.mozilla.org/en-US/docs/Web/API/SubtleCrypto/digest) ([snapshot](http://web.archive.org/web/20261221081131/https://developer.mozilla.org/en-US/docs/Web/API/SubtleCrypto/digest)) documents SHA-256 support, the secure-context condition, and the lack of streaming input.
- A-134: Every payload larger than `store_chunk_max` is stored in chunks no larger than it, each with its own digest in the manifest.
  - decision: Recorded under `A-059`; one-shot hashing would hold a whole payload in memory.
  - evidence: Follows from the lack of streaming input cited under `A-059`.

### Solid Geometry, Parametric Kernels, and Export

- A-028: Default solid Booleans use `manifold-3d` 4.0.0 (Apache-2.0) through adapter crates outside the pure core.
  - definition: Browsers load its 0.57 MiB WebAssembly module and native builds link the upstream `manifold` C++ library. Together with the `A-135` offset module, the uncompressed browser payload stays within `kernel_payload_max`.
  - rejected-alternatives: `@jscad/modeling` (pure JavaScript, less robust on complex meshes, and outside Rust under `A-025`); `manifold-rust` (not yet shown to pass the same fixtures, kept as a build fallback).
  - rationale: It is the smallest audited permissive kernel that guarantees manifold Boolean output, and it runs on every target.
  - reopen-trigger: If a Rust kernel with no copyleft obligation passes the same fixtures at no larger size.
  - evidence: `audit/browser-cad-kernels-n2.md`, [`elalish/manifold`](https://github.com/elalish/manifold) ([snapshot](http://web.archive.org/web/20261222154920/https://github.com/elalish/manifold)), and the [`manifold-3d` package](https://www.npmjs.com/package/manifold-3d) ([snapshot](http://web.archive.org/web/20261222155738/https://www.npmjs.com/package/manifold-3d)). Mobile C++ builds are unproven until `T-006`.
  - fallback: If the C++ library fails a target build, that target uses `manifold-rust` once it passes `T-002` and the same fixtures, or a clean-room Rust kernel.
- A-135: Default 2D offsetting and polygon Booleans use `Clipper2` (`BSL-1.0`) through adapter crates outside the pure core.
  - definition: Browsers load `clipper2z.wasm` (0.20 MiB, excluding its loader) from `clipper2-wasm` 0.4.0. Native builds vendor the final upstream release `Clipper2_2.0.1`, since upstream is archived.
  - rejected-alternatives: `clipper2-ts` 3.0.1 (duplicates geometry outside Rust under `A-025`).
  - rationale: It is small and permissive, and the archived release is complete enough to vendor and patch.
  - reopen-trigger: If a defect in the vendored release cannot be patched locally, or a Rust offsetter passes the same fixtures.
  - evidence: `audit/browser-cad-kernels-n2.md`, [`Clipper2_2.0.1`](https://github.com/AngusJohnson/Clipper2/releases/tag/Clipper2_2.0.1) ([snapshot](http://web.archive.org/web/20260807122432/https://github.com/AngusJohnson/Clipper2/releases/tag/Clipper2_2.0.1)), the archived [repository](https://github.com/AngusJohnson/Clipper2) (its latest snapshot predates the archiving), and the [`clipper2-wasm` 0.4.0 registry record](https://registry.npmjs.org/clipper2-wasm/0.4.0) (no snapshot available).
  - fallback: No Rust 2D offsetter has been identified, so a clean-room one would be new work if a target cannot build the C++ library.
- A-060: 2D contour vectorisation uses a clean-room Rust Marching Squares tracer in `crates/cad-ir`.
  - definition: Clean-room means that a committed provenance record names the sources consulted and confirms that none was copyleft code.
  - rejected-alternatives: `esm-potrace-wasm` (GPL-2.0); `imagetracerjs` 1.2.6 (JavaScript only, outside Rust under `A-025`); OpenCV.js `findContours` (Apache-2.0, but a 12.68 MiB payload for contour extraction alone).
  - rationale: The algorithm is small, and owning it avoids both copyleft and a disproportionate payload.
  - reopen-trigger: If the tracer fails a contour fixture that `imagetracerjs` passes.
  - evidence: `audit/browser-cad-kernels-n2.md` records the GPL-2.0 trap and suggests a small custom Marching Squares or Moore-Neighbour tracer as a permissive option.
- A-136: The contour tracer's output for one raster is byte-identical across repeat runs, `wasm32`, and native builds.
  - decision: Recorded under `A-060`.
  - evidence: The tracer works on integer pixel coordinates with fixed-point interpolation, so no instruction-set difference applies; unverified until `T-007`.
- A-061: Printable 3MF and binary STL files are written by Rust code in `crates/solid-engine` using `zip` 9.10.1 and `quick-xml` 0.43.0.
  - rejected-alternatives: `@jscad/3mf-serializer` and `@jscad/stl-serializer` (JavaScript only, outside Rust under `A-025`).
  - rationale: One writer gives the same files on every target.
  - reopen-trigger: If either crate gains a disallowed dependency, or a smaller permissive crate passes the same round-trip fixtures.
  - evidence: [3MF specification](https://3mf.io/specification/) ([snapshot](http://web.archive.org/web/20260114103806/https://3mf.io/specification/)), [3MF core](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md) ([snapshot](http://web.archive.org/web/20261116001140/https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md)), [STL format](https://www.loc.gov/preservation/digital/formats/fdd/fdd000504.shtml) ([snapshot](http://web.archive.org/web/20261213055303/https://www.loc.gov/preservation/digital/formats/fdd/fdd000504.shtml)), and the crates.io records for [`zip` 9.10.1](https://crates.io/api/v1/crates/zip/9.10.1) and [`quick-xml` 0.43.0](https://crates.io/api/v1/crates/quick-xml/0.43.0) (no snapshots available). No `wasm32`, iOS, or Android build of either crate has been run.
  - fallback: If either crate fails a target build, a clean-room Rust writer emits uncompressed stored-entry 3MF containers and their XML.
- A-142: Serialising the same mesh yields byte-identical 3MF and STL files across repeat runs and targets.
  - definition: Archive timestamps, entry order, and number formatting are fixed. Geometry computed separately on two targets need only agree within the parity tolerance manifest.
  - decision: Recorded under `A-061`.
  - evidence: Unverified until `T-006`.
- A-141: Every printable export carries its `A-040` tags in a sidecar provenance manifest keyed by facet index and bound to the exported file's digest.
  - rejected-alternatives: Encoding tags in STL attribute bytes (no standard meaning, and slicers discard them).
  - rationale: Binary STL has no provenance field, so one sidecar serves both formats alike.
  - reopen-trigger: If a printable format gains a standard provenance field.
  - evidence: The STL format page cited under `A-061` shows its fixed per-facet record.
- A-137: Self-intersection detection is an exhaustive clean-room Rust test in `crates/solid-engine`.
  - definition: Every pair of facets whose bounds overlap is tested with exact predicates. Constrained hosts process pairs in smaller batches and never sample.
  - decision: Recorded under `A-012`.
  - evidence: Cost on dense meshes is unmeasured until `T-006`.
  - fallback: A check that cannot finish blocks export under `A-012`.
- A-138: Wall thickness is measured by clean-room Rust ray casting at sample spacings no wider than `wall_spacing_max`, with error within `wall_error_max` at each sample.
  - definition: The report states the sample count and spacing. Constrained hosts process samples in smaller batches, never at wider spacing.
  - decision: Recorded under `A-013`.
  - evidence: `notes/Printable Watertight Mesh Production.md` describes inward ray casting as a design inference.
  - fallback: If sampling cannot finish, the wall-thickness verdict is `incomplete`, never a pass.
- A-139: Solidifying repair re-voxelises the input into a closed field by winding number or flood fill, using clean-room Rust code in `crates/solid-engine`.
  - rejected-alternatives: Third-party C++ repair tools (copyleft, see `A-062`).
  - rationale: Field extraction is already the canonical path under `A-009`, so repair reuses it.
  - reopen-trigger: As for `A-042`.
  - evidence: The methods are described in `notes/Printable Watertight Mesh Production.md`.
- A-140: Relief normal maps become closed canonical fields through clean-room Rust, discontinuity-preserving normal integration and closure onto a flat backplane slab in `crates/solid-engine`.
  - definition: Undercuts, side walls, and the back are not recovered, so the slab and side walls are tagged `inferred` and the user is told.
  - rejected-alternatives: `BiNI` (GPL-3.0); exporting an open height field (fails `A-012`).
  - rationale: Photometric stereo yields a 2.5D normal map, which is not a solid until it is integrated and closed.
  - reopen-trigger: If a permissive integrator passes the same relief fixtures with lower height error.
  - evidence: `notes/Non-Photogrammetric Alternatives for 3D Printing.md` states that integration plus backplane closure is required. The clean-room integrator is unverified until `T-006`.
- A-062: Default and optional solid and CAD bundles contain none of the excluded tools.
  - definition: Excluded for strong copyleft: `esm-potrace-wasm`, CGAL Alpha Wrapping, `MeshFix`, `PyMeshLab`, `PyMaxflow`, `TetGen` (including an `fTetWild` build without `-DGEOGRAM_WITH_TETGEN=OFF`), `OpenMVS`, and `BiNI`. Excluded as non-commercial: `ManifoldPlus`. Excluded for weak copyleft and size: browser Python `CadQuery` with `cadquery-ocp`, `casadi`, `nlopt`, `numba`, and `trame-vtk`. Excluded as JavaScript geometry outside Rust: `imagetracerjs`, `clipper2-ts`, `@jscad/3mf-serializer`, and `@jscad/stl-serializer`.
  - rejected-alternatives: Running strong-copyleft binaries in isolated workers (forbidden by `A-015`).
  - rationale: One testable list keeps licence, link-flag, and dependency checks aligned.
  - reopen-trigger: If a listed tool is relicensed permissively or a commercial licence is bought.
  - evidence: `audit/browser-cad-kernels-n2.md`, `audit/arxiv-2412.14042.md`, `notes/Image-to-3D Printing in the Browser.md`, `notes/Printable Watertight Mesh Production.md`, and `notes/Non-Photogrammetric Alternatives for 3D Printing.md`.
- A-029: Browser shells export exact boundary representations and STEP through a lazily loaded Web Worker running `replicad` 1.2.2 (MIT) with the replaceable `replicad-opencascadejs` 1.2.1 module.
  - definition: The kernel is the single-threaded build: 22,942,327 bytes of WebAssembly and a 60,483-byte loader. No `replicad_multi` file is shipped. The Rust-to-JavaScript bridge contract is versioned in `crates/cad-ir`, and a mismatched version is rejected before execution.
  - rejected-alternatives: `donalffons/opencascade.js` (stale since 2023, 47.97 to 62.81 MiB); `pythonocc-core` (LGPL-3.0 Python, outside `A-025`); multi-threaded OCCT (needs cross-origin isolation that some hosts cannot provide); binding raw `taucad/opencascade.js` (rebuilds the sketch, fillet, and STEP helpers that `replicad` already offers).
  - rationale: This build is the smallest audited exact kernel for browsers and can be swapped beneath the MIT wrapper.
  - reopen-trigger: If a permissive exact kernel passes every `T-007` STEP and fillet fixture in a payload no larger than this one, or a target browser cannot run the worker.
  - evidence: `audit/browser-cad-kernels-n2.md` gives the sizes and `notes/Image-to-CAD and Parametric Reconstruction in the Browser.md` the `pythonocc-core` licence. The npm package declares `LGPL-2.1-only` and omits the Open CASCADE exception text, which upstream `taucad/opencascade.js` 3.1.0 ships (see `A-044`). Swapping the module at run time and loading it in a worker without a DOM are unverified until `T-007`, as are peak memory and cold start on mobile browsers.
  - fallback: Where the worker exceeds a browser's memory or `brep_timeout`, `A-064` applies.
- A-143: Browser STEP export runs without cross-origin isolation headers.
  - definition: No `SharedArrayBuffer` is created and no COOP or COEP header is required.
  - decision: Recorded under `A-029`.
  - evidence: [MDN `crossOriginIsolated`](https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated) ([snapshot](http://web.archive.org/web/20261218021739/https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated)) ties shared memory to isolation. That the single-threaded build avoids it is unverified until `T-007`.
- A-063: Native desktop and mobile shells export exact boundary representations and STEP through lazily loaded, dynamically linked native OCCT.
  - definition: OCCT is LGPL-2.1 with the Open CASCADE Exception 1.0.
  - rejected-alternatives: Running the WebAssembly kernel on every native target (translation overhead); static linking (cannot be loaded only when needed or replaced as `A-016` requires); omitting STEP on signed mobile applications (breaks `A-001` and user decision D2).
  - rationale: Dynamic libraries match operating-system packaging and keep the kernel replaceable.
  - reopen-trigger: If a permissive exact kernel passes the same fixtures, or native OCCT cannot be built for a target.
  - evidence: [OCCT licensing](https://dev.opencascade.org/resources/licensing/) ([snapshot](http://web.archive.org/web/20260726180504/https://dev.opencascade.org/resources/licensing)). The native release, library sizes, and Rust bindings are an open gap until `T-007`.
  - fallback: A target for which OCCT cannot be built, linked, or bound runs the `A-029` worker inside its system WebView under the same replaceability terms, so STEP export remains.
- A-144: Native OCCT runs in an isolated helper process wherever the host sandbox permits one.
  - definition: Desktop hosts and Android use a helper process with an in-place library or `.so` swap. iOS forbids helper processes, so OCCT runs there as a dynamic framework in a worker thread, with row 13 of the attempt-outcome table covering a crash.
  - decision: Recorded under `A-133`.
  - evidence: The sandbox sources are cited under `A-133`. Store rules restrict downloaded code rather than bundled libraries: [Apple guideline 2.5.2](https://developer.apple.com/app-store/review/guidelines/) ([snapshot](http://web.archive.org/web/20261221220357/https://developer.apple.com/app-store/review/guidelines/)) and [Google Play device and network abuse](https://support.google.com/googleplay/android-developer/answer/9888379) ([snapshot](http://web.archive.org/web/20250618152731/https://support.google.com/googleplay/android-developer/answer/9888379)).
- A-145: After an OCCT crash that ends the iOS host process, relaunch shows the `A-064` diagnostic and waits for the user's choice.
  - decision: Recorded under `A-109`.
  - evidence: Simulated by an injected host-ending crash in `T-010`; the simulator shares the process model but not device memory limits.
- A-146: The browser and native exact kernels implement one shared Rust boundary-representation trait.
  - rejected-alternatives: Separate browser and native export code (allows feature drift).
  - rationale: One conformance fixture can then judge both.
  - reopen-trigger: If a kernel capability cannot be expressed in the shared trait.
  - evidence: Both kernels wrap OCCT, so they share one feature set.
- A-064: When exact export fails at run time, the application names the failure and the features that would be lost, and exports a faceted mesh only after the user confirms it.
  - definition: Failure means a crash, a timeout, a failed fillet, chamfer, or Boolean, or a solid that does not pass the topological gate. The prompt names the failing feature. The faceted export has no STEP file and no analytic surfaces. Declining exports nothing and leaves the job open.
  - rejected-alternatives: Falling back silently (hides lost features); failing the job (discards a usable mesh).
  - rationale: Only the user can judge whether a faceted part is good enough.
  - reopen-trigger: If users accept the faceted export in nearly every recorded case.
  - evidence: `audit/browser-cad-kernels-n2.md` confirms that `manifold-3d` gives closed meshes without analytic fillets or STEP.
  - fallback: If the mesh compile also fails, the `A-023` diagnostic is shown.
- A-147: When the exact worker is unavailable or disabled by the user, the application reports that STEP is omitted and compiles directly to 3MF or STL without a confirmation prompt.
  - definition: Unavailable means that the module is not cached and cannot be fetched. Every target still ships or offers the worker.
  - decision: Recorded under `A-064`; a prompt adds nothing when the user has already chosen or cannot change the outcome.
  - evidence: The default mesh compiler needs no network connection.
- A-148: The `manifold-3d` compiler realises fillet and chamfer features as faceted approximations within `tess_chord_max` and `tess_angle_max` and reports the loss of analytic surfaces.
  - decision: Recorded under `A-064`.
  - evidence: Unverified until `T-007`.
  - fallback: A feature that cannot be approximated within tolerance fails compilation under `A-023`.

### Phase 1 Components and Custom Models

- A-030: Phase 1 populates neural and photogrammetry stage slots with commercially usable, UK/EU-clean open components (`ormbg` Apache-2.0 `44 MB` int8 default matting, `BiRefNet_lite` MIT `114.5 MB` fp16 optional higher-fidelity matting, click-guided `SAM 2.1 tiny` Apache-2.0 `78.0 MB` fp16 / `62.0 MB` int8 / `33.7 MB` q4f16 ONNX encoder+decoder, `WebSfM` `v1.2.0` MIT photogrammetry, `TripoSR` MIT `485 MB` int8, `TRELLIS v1` MIT `2.10 GB` plus optional `MDT-dist` Apache-2.0 `1.42 GB` high-tier refinement, and user-selectable `LINO-UniPS` MIT `354 MB` relief photometric stereo); sizes are approximate decimal download sizes, with exact versions, precisions, digests, and upstream dataset provenance pinned in `manifests/deps.json` per user decision D1.
  - rejected-alternatives: Per-slot clean alternatives rejected in Phase 1: photogrammetry (`DA3-SMALL`/`DA3-BASE` unposed weak `AUC@3` and open dataset query `#203` plus `evo` dep; revisit once browser multi-view fusion and provenance clear); single-image organic (multi-view diffusion ports exceeding mobile memory budgets; note `InstantMesh` is also rejected for CC BY-NC 4.0 Zero123++ derivative weights and non-commercial `nvdiffrast`); relief (`Depth Pro` README vs HF licence conflict; replace if resolved and beats `LINO-UniPS`).
  - rationale: Phase 1 delivers immediate, commercially usable, UK/EU-clean single-photo, dense multi-photo, and relief capabilities without waiting on custom model training; the governor selects `TripoSR` where measured memory cannot hold `TRELLIS v1`, enables `MDT-dist` only on sufficient-memory tiers when selected, and routes to `LINO-UniPS` on explicit multi-lighting relief jobs.
  - reopen-trigger: Whenever a smaller or higher-quality UK/EU-clean, commercially usable open component beats an incumbent slot on `T-008` benchmarks without breaching budget or licence gates.
  - evidence: `updated-notes/Image-to-3D Printing in the Browser.md`, `updated-notes/Browser and On-Device 3D Models.md` (`TRELLIS-webgpu` sizes), `updated-notes/Multi-View Object Reconstruction for 3D Printing.md` (`InstantMesh` NC caveats and `WebSfM`), `updated-notes/Non-Photogrammetric Alternatives for 3D Printing.md` (`LINO-UniPS` MIT `353.7 MB`), [`onnx-community/sam2.1-hiera-tiny-ONNX`](https://huggingface.co/onnx-community/sam2.1-hiera-tiny-ONNX) ([snapshot](http://web.archive.org/web/20261116143803/https://huggingface.co/onnx-community/sam2.1-hiera-tiny-ONNX); live HF API totals `78,004,244 B` fp16, `61,965,412 B` int8, `33,667,410 B` q4f16), [`onnx-community/ormbg-ONNX`](https://huggingface.co/onnx-community/ormbg-ONNX) ([snapshot](http://web.archive.org/web/20261222160010/https://huggingface.co/onnx-community/ormbg-ONNX)).
  - fallback: Omit `MDT-dist` on mobile memory tiers and substitute `TripoSR` whenever measured memory cannot hold `TRELLIS v1` under `A-003`.
- A-065: Phase 1 populates parametric and hybrid routes with deterministic geometry: single-view 2D contour CAD, multi-view parametric per-view contour extrusions intersected in `manifold-3d` (when calibrated camera poses or user-assigned orthographic view axes are available; otherwise primary-view extrusion with secondary views checked for scale/contour and unverified surfaces tagged `inferred`), and hybrid `manifold-3d` Boolean composition in one shared calibrated frame preserving per-region `measured`/`inferred` provenance tags.
  - rejected-alternatives: Relying on non-commercial or EU-excluded Phase 1 CAD models before Phase 3 ships.
  - rationale: Deterministic contour intersection and Boolean composition keep parametric and hybrid capabilities live in Phase 1 under clean licences.
  - reopen-trigger: Replaced by Phase 3 custom real-photo CAD decoder only upon passing `T-009` promotion gates under `A-068`.
  - evidence: No commercially usable, UK/EU-clean Phase 1 multi-view parametric/hybrid neural model exists in the 115 audited papers.
- A-066: Phase 1 handles small photo sets with a deterministic fallback: calibrated visual-hull silhouette carving when configurable minimum view count, angular spread, pose reprojection error, and silhouette completeness permit (branch selection and carving are deterministic), or otherwise primary-view `TripoSR`/`TRELLIS v1` (pinned seed, repeatable within tolerance across backends) using a documented primary-view selection rule and secondary-view silhouette/scale check against a configurable tolerance reporting mismatches with explicit `inferred` surface tags.
  - rejected-alternatives: Refusing small photo sets or discarding secondary views silently.
  - rationale: Provides immediate grounded small-set reconstruction until Phase 2 custom sparse-view weights pass `T-009` gates.
  - reopen-trigger: Replaced by Phase 2 custom sparse-view organic SDF model only upon passing `T-009` promotion gates under `A-031`.
  - evidence: `updated-notes/Multi-View Object Reconstruction for 3D Printing.md`.
- A-067: Default, optional, and on-demand registries exclude territory-restricted or non-commercial checkpoints (Hunyuan, FlashVDM, TripoSG, Llama-3.2-Vision, RMBG, DUSt3R, MASt3R, CAD-Recode, cadrille, Pixal3D pending EU flag resolution, `DA3-LARGE-1.1`, UltraShape 1.0, and Spe3DUp).
  - rejected-alternatives: Exposing excluded checkpoints behind opt-in flags or geo-fenced downloads.
  - rationale: Prevents accidental UK/EU territory or non-commercial licence violations across every Phase 1 distribution path.
  - reopen-trigger: Only if upstream licence clarifications resolve EU/UK provenance and non-commercial restrictions, subject to `T-002`.
  - evidence: `updated-notes/Image-to-3D Printing in the Browser.md`, `updated-notes/Multi-View Object Reconstruction for 3D Printing.md` (`DA3-LARGE-1.1` HF vs GitHub conflict and `evo` GPL-3.0), and `audit/arxiv-2611.34141.md` (`Spe3DUp` teachers and unreleased weights).
- A-031: Phase 2 replaces the `A-066` Phase 1 sparse-view fallback behind identical stage contracts with a custom-trained, commercially usable, UK/EU-clean compact sparse-view grounded organic SDF generator only upon passing the pre-registered `T-009` promotion gate (otherwise retaining `A-066` active).
  - rejected-alternatives: Permanently depending on single-view encoders that discard secondary photographs; refining only visual-hull carving; shipping sub-threshold checkpoints before beating the Phase 1 fallback.
  - rationale: Audited open models lack a sub-1 GB UK/EU-clean sparse-view generator; conditional replacement guarantees Phase 1 never regresses if Phase 2 fails promotion thresholds.
  - reopen-trigger: Whenever an open, commercially usable, UK/EU-clean sparse-view generator (under 1 GB for mobile, any fitting desktop/native tiers) passes the same `T-009` validity gates, or if Phase 2 fails convergence or size gates.
  - evidence: Single-view vs sparse-view gaps in `updated-notes/Multi-View Object Reconstruction for 3D Printing.md`; Phase 2 has no named base checkpoint, dataset, or size proxy yet (`T-009` selects and clears them through `T-002`).
  - fallback: Retain `A-066` visual-hull/primary-view+secondary-check fallback permanently whenever candidate checkpoints fail promotion gates.
- A-068: Phase 3 replaces the `A-065` Phase 1 deterministic parametric CAD routes behind identical stage contracts with a custom-trained, commercially usable, UK/EU-clean compact single- and multi-view real-photo grammar-constrained parametric CAD decoder (using decode-time grammar masking and execution-feedback reinforcement learning) only upon passing the pre-registered `T-009` promotion gate (otherwise retaining `A-065` active).
  - rejected-alternatives: Supervised fine-tuning without execution feedback; synthetic-only training data; unconstrained token decoding; permanently depending on deterministic contour extrusion when real-photo CAD validity beats it.
  - rationale: Training on commercially usable datasets (such as `ADSKAILab/Zero-To-CAD` Apache-2.0 plus owned real-photo captures) with execution-feedback RL aims to reduce the real-photo CAD invalidity gap; conditional replacement protects Phase 1 reliability.
  - reopen-trigger: Whenever an open, commercially usable, UK/EU-clean grammar-constrained non-script real-photo CAD model passes the same `T-009` gates, or if RL validity plateaus below the gate or real-photo capture stalls (the VLM vs wireframe-transformer choice is benchmarked in `T-009`).
  - evidence: `CAD-Recode` `Qwen2-0.5B` ablation in `audit/arxiv-2412.14042.md` (~300 to 400 MB at 4-bit losing only 1.4 to 2.4 IoU versus `1.5B`), `ConCAD` clean Apache-2.0 stack (`Qwen/Qwen3-VL-2B-Instruct` `4.26 GB` bf16 plus `ADSKAILab/Zero-To-CAD` Apache-2.0) in `audit/arxiv-2609.34494.md` (note: RL on Zero2CAD leaves synthetic invalidity at 23% and tests no real photos), compact non-LLM wireframe-transformer design in `audit/arxiv-2410.03417.md`, and `Zero-to-CAD` CadQuery operations including lofts/sweeps/shells/patterns outside `A-010` ([arXiv:2604.24479v1](https://arxiv.org/html/2604.24479v1), cited in verifier check).
  - fallback: Retain `A-065` deterministic 2D/multi-view contour CAD and hybrid Boolean composition permanently if Phase 3 fails promotion thresholds.
- A-069: Mobile custom tiers under `A-031` and `A-068` use the `A-057` block-wise INT4 weight format, stay below `250,000,000 bytes`, stay within a pre-registered peak-memory ceiling in `configs/eval.json`, and cap accuracy degradation versus FP16 by a pre-registered ceiling.
  - rejected-alternatives: A 300 to 500 MB mobile cap; INT8 or FP16 mobile weights (larger download and memory footprint on constrained mobile hosts).
  - rationale: Sub-250 MB block-wise INT4 fits constrained mobile browser and app budgets while gating quality loss against FP16.
  - reopen-trigger: If no sub-`250,000,000`-byte INT4 candidate passes the geometry, CAD validity, peak-memory, or FP16-delta gates in `T-009`.
  - evidence: Both sized CAD proxy ablations (`CAD-Recode` `Qwen2-0.5B` ~300 to 400 MB 4-bit; `Qwen3-VL-2B` ~1.2 to 1.5 GB 4-bit) exceed 250 MB and `Img2CAD` publishes no size, so this target is unsubstantiated until `T-009` measures a candidate.
- A-070: Desktop and native custom tiers under `A-031` and `A-068` exclude 7B+ vision encoders on every tier and must beat the corresponding mobile INT4 tier on named metrics evaluated separately across single-view and multi-view held-out splits.
  - rejected-alternatives: Retraining 7B+ vision encoders unusable in browsers or compact local installs; shipping a desktop/native tier that does not measurably improve on mobile INT4.
  - rationale: Separate tiers let desktop/native hosts trade size for fidelity while keeping every tier within one compact local-first architecture.
  - reopen-trigger: If one compact checkpoint meets both mobile and desktop/native quality gates without needing separate tiers.
  - evidence: Same proxy ablations cited in `A-068` and `A-069`; promotion thresholds are pre-registered in `configs/eval.json` before training.
- **Printed fiducial scale-bar realisation (`A-011`):** Concrete fiducial detection accepts both `ArUco` ([OpenCV ArUco docs](https://docs.opencv.org/4.x/d5/dae/tutorial_aruco_detection.html), [snapshot](http://web.archive.org/web/20260208114436/https://docs.opencv.org/4.x/d5/dae/tutorial_aruco_detection.html)) and `AprilTag` `tag36h11` ([`AprilRobotics/apriltag`](https://github.com/AprilRobotics/apriltag), BSD 2-Clause License, [snapshot](http://web.archive.org/web/20261118132926/https://github.com/AprilRobotics/apriltag)) printed scale bars.
  - rejected-alternatives: QR codes (poor sub-pixel corner localisation under oblique perspective); plain checkerboards (high print area and orientation ambiguity on partial crops); `ChArUco`-only targets (larger marker sheet footprint unsuitable for small tabletop parts).
  - rationale: `tag36h11` balances compact 6x6 bit layout, strong minimum Hamming distance (11) against false positives in cluttered photos, and broad open-source detector support alongside `ArUco`.
  - reopen-trigger: If close-range oblique perspective tests show false-positive detections or fail the sub-1% dimensional error bar on printed `tag36h11` or `ArUco` targets.
- A-032: Thin host applications wrap the compiled Rust core via a TypeScript Progressive Web App shell in browsers, Tauri v2 (`2.13.1`, Apache-2.0 OR MIT) on desktop operating systems, and permissive MIT/Apache-2.0 mobile bindings (`swift-bridge` `0.1.59` Apache-2.0/MIT for iOS Swift, and `diplomat` `0.18.1` MIT OR Apache-2.0 or thin JNI glue for Android Kotlin, keeping `MPL-2.0` out of default builds per user decision D3).
  - rejected-alternatives: Separate native rewrites in Swift/Kotlin/C++ (design judgement, not benchmarked: triples geometry/orchestration maintenance and risks parity drift); `uniffi` / `uniffi_core` `0.33.0` (rejected by user decision D3 because crates.io lists `MPL-2.0`, violating `T-002`'s default-bundle ban on weak copyleft); heavy Electron bundling ([process model](https://www.electronjs.org/docs/latest/tutorial/process-model), [snapshot](http://web.archive.org/web/20261212130245/https://www.electronjs.org/docs/latest/tutorial/process-model): pinned Chromium improves rendering parity, outweighed by duplicating Chromium inside every desktop install); pure-Rust GUIs such as [`egui`](https://github.com/emilk/egui) (Apache-2.0, [snapshot](http://web.archive.org/web/20261222052143/https://github.com/emilk/egui)) or [`slint`](https://github.com/slint-ui/slint) (multi-licence `NOASSERTION`, [snapshot](http://web.archive.org/web/20261222013834/https://github.com/slint-ui/slint)) (unverified design judgement: less mature mobile camera/file-picker and DOM accessibility ergonomics); Tauri v2 Mobile (unverified design judgement: adds WebView bridge complexity over native camera/AR SDKs); non-installable web app (loses offline launch); server-assisted delivery (violates local-first execution and breaks offline workshops); Rust/WASM-only browser UI (unverified design judgement: larger bundle and weaker DOM accessibility).
  - rationale: Thin shells keep UI, file pickers, storage adapters, and optional native sensor bridges small while reusing one Rust core workspace with zero `MPL-2.0` runtime crates; TypeScript PWA delivers installable offline browser use with zero app-store gate, and permissive mobile bindings preserve clean-licence compliance.
  - reopen-trigger: If Tauri v2 native IPC or packaging limits block hardware-accelerated `ComputeBackend` integration; if a Tauri system WebView cannot support preview and host UI, or a browser host cannot support OPFS or its IndexedDB fallback, Web Workers, or the isolated B-rep worker; if `swift-bridge`/`diplomat`/JNI buffer-copy overhead exceeds 5% of peak stage memory or 100 ms on a 12-megapixel 12-photo transfer, or breaks cancellation/threading; or if PWA storage eviction or service-worker limits break offline use.
  - evidence: Rust-core evidence only: `WebSfM` `v1.0.0` ([arXiv:2612.31255](https://arxiv.org/abs/2612.31255), [snapshot](https://web.archive.org/web/20261222154516/https://arxiv.org/abs/2612.31255)) and `v1.2.0` ([`fdahle/websfm`](https://github.com/fdahle/websfm), [snapshot](http://web.archive.org/web/20261222154540/https://github.com/fdahle/websfm)) plus `manifold-rust` (`audit/browser-cad-kernels-n2.md`). Shell docs: [Tauri v2](https://v2.tauri.app/) ([snapshot](http://web.archive.org/web/20261220155635/https://v2.tauri.app/); architecture/repo pages returned no Wayback snapshot), [MDN Progressive web apps](https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps) ([snapshot](http://web.archive.org/web/20261220225416/https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps)), [MDN Service Worker API](https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API) ([snapshot](http://web.archive.org/web/20261221152933/https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API)), [Diplomat book](https://rust-diplomat.github.io/diplomat/) ([snapshot](http://web.archive.org/web/20261207191936/https://rust-diplomat.github.io/diplomat/)), [`rust-diplomat/diplomat`](https://github.com/rust-diplomat/diplomat) (no Wayback snapshot available), and [`chinedufn/swift-bridge`](https://github.com/chinedufn/swift-bridge) (no Wayback snapshot available). Runtime integration across Tauri v2, `swift-bridge`, `diplomat`, and PWA eviction is not yet prototyped.
  - fallback: Deliver the browser Progressive Web App as the immediate baseline installation route while native packaging matures; if PWA eviction breaks offline use, require explicit user re-provisioning with `A-045` recovery guidance and prioritise native desktop/mobile installs.

### C4 Container Diagram (Technology-Specific Realisation)

```mermaid
C4Container
    title Container diagram for Image-to-3D Printable Model System

    Person(maker, "Maker or Designer", "Provides 1+ photos, measurements, or fiducial targets")

    System_Boundary(i2p, "Image-to-3D Printable System") {
        Container(webShell, "Browser PWA Shell", "TypeScript / PWA", "Desktop and mobile UI, file input, and preview canvas (A-001, A-032)")
        Container(nativeShell, "Native Host Shell", "Tauri v2 / Swift (swift-bridge) / Kotlin (diplomat or thin JNI)", "Thin desktop and mobile shell exposing native sensors and filesystem with zero MPL-2.0 crates (A-004, A-032, A-038)")
        Container(orchestrator, "Stage Orchestrator & Core", "Rust (wasm32 / native libraries)", "DAG runner, performance governor, calibration, recovery state machine, and sole manifest writer fenced by tokens (A-003, A-005, A-011, A-017, A-018, A-019, A-021, A-025, A-035, A-039, A-052, A-055)")
        Container(stageWorker, "Disposable Stage Workers", "Web Workers (web) / Helper Subprocesses (desktop native) / Cooperative Threads fallback (sandboxed hosts)", "Isolated execution boundaries torn down after each heavy stage (A-006, A-019, A-021, A-058)")
        Container(computeLayer, "Compute Backends", "wgpu / WGSL / CPU SIMD + Metal/MPS/CoreML, CUDA/Vulkan (TensorRT, DirectML, NNAPI deferred)", "Portable GPU compute floor, INT4/INT8/FP16 per-tile kernels, CPU fallback, and native overrides (A-002, A-020, A-026, A-037, A-056, A-057)")
        Container(solidEngine, "Default Solid & Mesh Engine", "Rust 3MF/STL serialisers, BVH/repair, manifold-3d WASM/native, Clipper2 WASM/native", "Permissive watertight Booleans, contour offsetting, printability checks, and 3MF/STL export (A-009, A-012, A-013, A-028, A-042, A-043, A-060, A-061, A-062)")
        Container(cadWorker, "Optional B-rep CAD Worker", "replicad + replicad-opencascadejs (LGPL-2.1 plus Open CASCADE Exception 1.0) / dynamic native OCCT", "Lazily loaded external worker for analytic fillets, chamfers, and STEP export (A-010, A-016, A-023, A-029, A-044, A-048, A-063, A-064)")
        ContainerDb(store, "Local Artefact & Weight Store", "OPFS or IndexedDB (web) / preallocated writes + read-only mmap (native)", "Chunked SHA-256 content-addressed blobs and cached UK/EU-clean weights (A-005, A-017, A-018, A-024, A-027, A-045, A-053, A-059)")
    }

    System_Ext(registry, "Model Weight Registry", "HTTPS static artefact CDN", "Hosts versioned UK/EU-clean model weights and provenance manifests (A-014, A-030, A-031, A-067)")
    System_Ext(sensors, "Native Depth / Pose APIs", "ARKit / ARCore / OS Camera", "Optional calibrated metric depth (scale) and pose-only camera poses on native hosts (A-011, A-038)")

    Rel(maker, webShell, "Interacts via browser tab", "HTTPS / DOM")
    Rel(maker, nativeShell, "Interacts via installed app", "Native UI")
    Rel(webShell, orchestrator, "Dispatches job commands and reads status", "wasm-bindgen / postMessage")
    Rel(nativeShell, orchestrator, "Dispatches job commands and passes sensor priors", "swift-bridge / diplomat / JNI / IPC")
    Rel(sensors, nativeShell, "Supplies optional calibrated depth and pose-only priors", "OS SDK")
    Rel(orchestrator, stageWorker, "Spawns, heartbeats, and terminates per heavy stage", "postMessage / channels")
    Rel(stageWorker, computeLayer, "Submits tiled neural and photogrammetry kernels", "ComputeBackend trait")
    Rel(stageWorker, solidEngine, "Runs watertight Booleans, extraction, and 3MF/STL export", "WASM / Rust FFI")
    Rel(orchestrator, cadWorker, "Invokes lazily only for B-rep or STEP export", "Isolated Worker / dynamic lib")
    Rel(stageWorker, store, "Reads immutable inputs and writes content-addressed blobs", "OPFS SyncAccessHandle or IndexedDB / error-returning writes + read-only mmap")
    Rel(orchestrator, store, "Checks fencing tokens and atomically commits manifests", "Manifest swap / rename")
    Rel(orchestrator, registry, "Fetches uncached UK/EU-clean weights and manifests", "HTTPS")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Assumptions and Open Evidence Gaps

- **No runtime benchmarks executed yet:** All latency, memory, and bundle-size figures come from upstream model cards, paper tables, and CDN metadata audited read-only on 22 December 2026; mobile WebGPU, `wgpu` bundle size, INT4/INT8 per-tile dequantisation, and `replicad-opencascadejs` peak mobile memory and cold-start timings remain unverified until `T-003`, `T-004`, `T-007`, and `T-010` run on physical devices.
- **Phase 1 upstream training-dataset provenance (user decision D1):** Live model cards confirm `schirrmacher/ormbg` (`apache-2.0`) lists `P3M-10K`, `AIM-500`, and `PPM-100` (alpha mattes `CC BY-NC-SA 4.0`), `PramaLLC/BEN2` (`mit`) lists `DIS5k` and a proprietary 22K set, `SAM 2.1 tiny` (`apache-2.0`) derives from `SA-1B` (research-only), and `BiRefNet` carries a non-binding December 2026 commercial-use note. Per user decision D1, `A-034` enforces commercial licences on code and model weights only while disclosing upstream dataset provenance in `manifests/deps.json`; `A-014` territory checks continue covering code, weights, and training datasets.
- **Native OCCT packaging and App Store LGPL-2.1 review (user decision D2):** Native OCCT release version, per-target library sizes, Rust FFI bindings, and mobile cross-compilation have no verified build evidence yet; legal review must confirm whether shipping a dynamic OCCT framework with corresponding source, build scripts, and relinkable/re-sign kit satisfies LGPL-2.1 section 6(b) on signed iOS App Store distributions (otherwise `A-016` falls back to a commercial OCCT licence or permissive B-rep kernel).
- **Host shell, binding, and PWA integration gaps (user decision D3):** Runtime integration across Tauri v2 system WebViews, permissive mobile bindings (`swift-bridge` `0.1.59` for iOS Swift, `diplomat` `0.18.1` or thin JNI for Android Kotlin, replacing `MPL-2.0` `uniffi`), cancellation/threading/large-buffer copying, and PWA service-worker/quota/iOS eviction limits has not been prototyped yet and is verified in `T-010`.
- **C++/fiducial cross-compilation and clean-room gaps:** No Rust source exists yet; cross-building `manifold-3d`, `Clipper2`, `ArUco`, and `AprilTag` `tag36h11` bindings on `wasm32-unknown-unknown`, iOS, and Android is verified in `T-005`/`T-006` with pure-Rust fallbacks noted under `A-025`/`A-028`.
- **Custom Phase 2/3 model feasibility:** Phase 3 CAD decoder targets are backed by proxy ablations (`CAD-Recode` `Qwen2-0.5B` ~300 to 400 MB 4-bit, `ConCAD` `Qwen3-VL-2B-Instruct` ~1.2 to 1.5 GB 4-bit, `Img2CAD` wireframe transformer with no published size). Both sized proxies exceed the 250 MB mobile target and the third publishes no size, so that target is unsubstantiated until `T-009` measures a candidate. Phase 2 sparse-view SDF has no base checkpoint, dataset, or size proxy yet; `T-009` must select them and clear them through `T-002`.
