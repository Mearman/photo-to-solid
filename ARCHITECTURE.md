# Image-to-3D Printable Model System Architecture

## Purpose and Scope

This document specifies a modular system that turns one or more photographs of an object into a solid, 3D-printable model (organic, parametric, or both) in desktop and mobile browsers and in native installed applications.

Normative requirements are uniquely identified, falsifiable claims of the form `A-NNN`, each stating one assertion. Claims under the heading "Implementation-Agnostic Architecture" name no programming language, library, operating system, browser API, file-format brand, model product, or cloud vendor in the claim sentence, its decision record, or its fallback; `evidence:` items may. Claims under the heading "Technology-Specific Realisation" name the chosen technologies. `PLAN.md` pins this file's SHA-256 digest and traces every claim to a task that verifies it.

Conventions used throughout:

- Indented items below a claim qualify it. `definition:` fixes the meaning of its terms, `evidence:` supports its feasibility, `fallback:` states the conservative behaviour where that support is missing, `decision:` names the claim whose rejected alternatives, reasons, and reopen trigger it shares, and `rationale:` appears only where the reasons given with the rejected alternatives do not already justify the choice.
- Names in backticks such as `scale_error_max` are keys of the table under "Thresholds and Tolerances", which is the only place their values are stated. A row cited by number is one of the table under "Attempt Outcomes".
- "The X note", "the browser kernel audit", and "the audit of arXiv N" name the maintainer's own unpublished research records. They are not in this repository, so a reader can check the linked papers and web sources but not those records. A web link's snapshot is `http://web.archive.org/web/<timestamp>/<link>`, given as its 14-digit timestamp, or in full where the archived address differs; a link without one had none available.

## Requirements and Constraints

The first seven items are the user's requirements; the last gives the source of the empirical figures.

- **Organic and parametric solids from 1 or more images:** The system generates both organic and parametric 3D-printable solids from one or more images of an object. Relief reconstruction is an organic sub-route added by this design.
- **Desktop and mobile in-browser execution:** The system runs in desktop and mobile web browsers, on the GPU where available and on the CPU otherwise.
- **Native installed application leveraging native resources:** A native installed application can exploit native memory, multi-core CPU, GPU matrix units, neural accelerators, and optional native capture hardware.
- **Performance gates speed versus quality, not capability:** Resource-constrained hosts may reduce speed or fidelity, never hide or drop user-facing capabilities.
- **Non-monolithic modularity:** Execution is decomposed into replaceable stages with isolated memory boundaries and narrow versioned contracts.
- **Unconstrained clean-slate scope:** Custom-trained models, intermediate representations, runtimes, and geometry kernels are in scope alongside open components.
- **UK and EU clean licensing:** The user is likely located in the UK or EU. Three user decisions fix the policy. D1: commercial-use licences are enforced on code and model weights only, UK and EU territory exclusions are enforced on code, weights, and datasets, and dataset provenance is disclosed. D2: exact STEP export reaches every target with per-target LGPL-2.1 replaceability and a commercial or permissive kernel as fallback. D3: `MPL-2.0` is banned in default builds, and the mobile bindings are `swift-bridge` plus `diplomat` or JNI. Strong copyleft is banned from every distribution.
- **Empirical baseline:** Paper metrics, browser limits, bundle sizes, and licence findings come from read-only audits of 115 papers and live ecosystem metadata dated 22 December 2026, kept as the unpublished notes and audits named above. Nothing was run on a device.

## Thresholds and Tolerances

This table is the only source of numeric thresholds. The implementation loads the same keys from `configs/limits.json`, and `T-001` tests that the file and this table agree. The accuracy ranges that `A-089` and `A-090` apply are measured results and are stored with their measurements. `D` is the diagonal of the object's axis-aligned bounding box, so geometric tolerances apply equally to calibrated and uncalibrated jobs. Basis is `sourced` where the cited material supplies the value and `default` where the value is an unvalidated design default that measurements may revise.

| Key | Value | Basis | Meaning |
| --- | --- | --- | --- |
| `image_bytes_max` | 100 MB | default, configurable | Largest encoded image accepted before decoding |
| `image_pixels_max` | 100 megapixels | default, configurable | Largest header width times height accepted before decoding |
| `scale_error_max` | 1% | default | Worst-case relative linear-dimension error over the acceptance fixtures (exclusive) |
| `scale_conflict_max` | 2% | default | Largest accepted disagreement between two scale signals (difference divided by the mean of the two factors), so two signals that each meet `scale_error_max` do not block each other |
| `measurement_span_min` | 80% | default | Share of the object's extent along a user measurement's own direction that the measurement must span |
| `capture_span_floor` | 1,000 pixels | default | Length in the photo of a printed target's side, or between marked endpoints, or between picked ones in the view of the object where they are picked, from which its signal may not be refused for its capture condition (`A-089`) |
| `capture_angle_floor` | 45 degrees | default | Tilt of a printed target, or of the line between picked endpoints against the image plane, up to which, and angle between the two posed views that hold marked endpoints or see a printed target from which, the same holds |
| `capture_contrast_floor` | 50% | default | Contrast of a printed target in the photo, the difference between the mean brightness of its white and of its black cells divided by their sum, from which the same holds |
| `corner_error_max` | 0.5 pixels | default | Largest distance between a detected scale-target corner and the same corner from the reference detector or the render |
| `mark_error_max` | 2 pixels | default | Error that the acceptance fixtures put into each user-marked endpoint, in the view where it is marked |
| `focal_error_max` | 2% | default | Largest relative error of a focal length recovered from one view of a scale target |
| `dense_views_min` | 30 views | sourced, heuristic in the Image-to-3D note | Registered views needed to choose the measured route automatically; never configurable below 3 |
| `dense_spread_min` | 120 degrees | default | Largest angle between any two registered viewing directions to choose the measured route automatically |
| `dense_overlap_min` | 60% | default | Median share of a view's matched features also seen by its best neighbour to choose the measured route automatically |
| `hull_views_min` | 4 views | default | Posed views needed for silhouette carving |
| `hull_spread_min` | 90 degrees | default | Largest angle between any two viewing directions for silhouette carving |
| `hull_reprojection_max` | 2 pixels | default | Largest per-view mean reprojection error for silhouette carving |
| `hull_silhouette_min` | 100% | default | Share of used views whose silhouette is closed and clear of the image border |
| `view_angle_min` | 30 degrees | default | Smallest angle between the lines of two viewing directions that are not parallel (`A-151`) |
| `secondary_iou_min` | 0.85 | default | Silhouette intersection over union below which a secondary view, or part of a hybrid, is a mismatch |
| `support_views_min` | 3 views | default | Accepted views that must triangulate a surface region for it to be `measured` |
| `support_reprojection_max` | 2 pixels | default | Largest reprojection error for a supporting view |
| `support_depth_max` | 1% of `D` | default | Largest distance of a surface point from its support, and spacing of the points tested (`A-040`); largest disagreement of a depth prior with what checks it (`A-038`) |
| `relief_images_min` | 4 images | sourced, the Non-Photogrammetric note | Images of one fixed viewpoint under different lighting |
| `normal_error_max` | 10 degrees | default | Mean angular error of the weight-free relief component on rendered matt objects with known normals |
| `light_spread_max` | 5% | default | Largest difference between the light strengths that a relief shape implies for its images, divided by their mean |
| `relief_error_max` | 1% of `D` | default | Largest height error of relief integration on rendered normal maps with known height |
| `mask_iou_min` | 0.90 | default | Overlap with the known mask that the weight-free segmenter must reach on plain-background fixtures |
| `edge_min` | 1e-6 of `D` | default | Shortest non-degenerate edge, vertex-merge distance, and exact-kernel tolerance |
| `area_min` | 1e-12 of `D` squared | default | Smallest non-degenerate face area |
| `volume_min` | 1e-9 of `D` cubed | default | Smallest positive volume, and smallest symmetric-difference volume that counts as a geometric effect |
| `fold_angle_max` | 179.9 degrees | default | Largest turn between adjacent face normals before the pair counts as folded |
| `repair_deviation_max` | 0.2% of `D` | default | Largest distance that solidifying repair may move a surface (`A-042`) or a tag be carried (`A-040`), independent of quality tier |
| `tess_chord_max` | 0.01% of `D` | default | Chordal deflection for tessellating exact solids and for faceted curved features |
| `tess_angle_max` | 5 degrees | default | Angular deflection for the same tessellations |
| `contact_epsilon` | 0.01% of `D` | default | Height above the build plate within which a face counts as base contact |
| `wall_spacing_max` | half of `wall_min` | default | Widest wall-thickness sample spacing on any host |
| `wall_error_max` | 5% of `wall_min` | default | Largest wall-thickness error at a sample |
| `wall_min` | 0.8 mm | default, user-configurable | Printer threshold: minimum wall thickness |
| `overhang_max` | 45 degrees from vertical | default, user-configurable | Printer threshold: steepest unsupported overhang |
| `components_max` | 1 body | default, user-configurable | Printer threshold: separate solid bodies |
| `topple_min` | 10 degrees | default, user-configurable | Printer threshold: smallest toppling angle |
| `build_volume` | 220 x 220 x 250 mm | default, user-configurable | Printer threshold: largest part extents |
| `features_max` | 1,000 features | default | Declared features of one parametric representation, sketch curves counted singly |
| `repair_retries_max` | 3 | default | Grammar-constrained repair retries per parametric compilation |
| `tile_min` | 16 MiB | default | Smallest storage binding the tiled kernels accept |
| `mobile_chunk_max` | 64 MiB | default | Exclusive upper bound of one intermediate tensor chunk in a mobile browser |
| `inflight_cap` | 512 MiB | default | Live compute allocations on a mobile host that reports no free-memory telemetry; a committed device record may raise it to at most half the lowest ceiling recorded |
| `memory_share_max` | 75% | default | Share of the free memory that a host reports which a stage may plan for |
| `desktop_memory_bound` | 4 GiB | default | Memory budget assumed on any other host that reports no free-memory telemetry |
| `stage_time_target` | 10 min | default | Time per heavy stage that turns measured compute throughput into the compute budget |
| `work_budget_default` | 10^13 multiply-accumulates | default | Compute budget per heavy stage assumed on a host that reports no compute telemetry |
| `export_buffer_max` | 64 MiB | default | Peak buffer of a streaming printable export |
| `store_chunk_max` | 4 MiB | default | Largest stored chunk of an artefact |
| `heartbeat_timeout` | 60 s | default | Active time without completed work allowed to a heavy stage, and to one image decode |
| `stage_deadline` | 30 min | default | Active time allowed for an attempt of a printable export |
| `brep_timeout` | 120 s | default | Active time allowed for an exact boundary-representation export before the user is asked how to proceed |
| `watchdog_tick` | 5 s | default | Watchdog interval, and the most time counted for any one gap between ticks |
| `cancel_interval_max` | 1 s | default | Longest gap between cooperative cancellation checkpoints |
| `download_timeout` | 30 min | default | Time allowed for each `store_chunk_max` of a weight download, so that a slow but steady connection can finish |
| `download_stall` | 30 s | default | Time without a received byte before a download fails |
| `override_ratio_max` | 1.0 | default | Native backend or mapped-read time divided by same-machine portable time on its named workload |
| `multicore_ratio_min` | 1.5 | default | Throughput of four CPU workers divided by one worker on the compute workload |
| `dequant_ratio_min` | 0.5 | default | INT4 or INT8 per-tile throughput divided by the same device's FP16 (or widened FP32) throughput |
| `gpu_bundle_max` | 10,000,000 bytes | default | Uncompressed release size of the browser compute module |
| `kernel_payload_max` | 1,000,000 bytes | sourced, sizes in the browser kernel audit | Uncompressed size of the default browser solid and offset kernels together |
| `serialise_share_max` | 15% | default | Share of benchmark-job time spent on inter-stage serialisation before `A-039` reopens |
| `hash_share_max` | 2% | default | Share of benchmark-job time spent on digests before `A-059` reopens |
| `binding_copy_max` | 5% of peak stage memory | default | Mobile binding buffer copies on the benchmark job before `A-032` reopens |
| `binding_delay_max` | 100 ms | default | Mobile binding transfer time on the benchmark job before `A-032` reopens |
| `mobile_weight_max` | 250,000,000 bytes | default | Exclusive upper bound on a custom mobile checkpoint |
| `mobile_loss_max` | 5% | default | Relative metric loss of a custom mobile checkpoint against its FP16 parent |
| `encoder_params_max` | 6 billion | default | Exclusive upper bound on vision-encoder parameters in a custom tier |
| `field_error_max` | 1% of `D` | default | Mean surface error a promoted sparse-view generator may show |
| `field_closed_min` | 99% | default | Held-out generator outputs that are closed two-manifolds before repair |
| `cad_invalid_max` | 10% | default | First-decode compilation failures a promoted parametric decoder may show |
| `cad_iou_min` | 0.70 | default | Mean solid intersection over union a promoted parametric decoder must reach |
| `split_objects_min` | 100 objects | sourced, the roughly 118-object test split in the audit of [arXiv 2608.30617](https://arxiv.org/abs/2608.30617) | Objects in each held-out split |
| `train_gain_min` | 5% | default | Relative drop in held-out distillation loss that shows distillation happened |
| `reward_gain_min` | 2 percentage points | default | Rise in held-out compile reward that shows reinforcement learning happened |
| `op_drop_max` | 20% | default | Share of training programs dropped for unsupported operations before `A-010` reopens |

The parity tolerance manifest is `configs/parity_tolerances.json`. It holds these per-artefact tolerances (all `default`) for comparing backends, instruction sets, and targets:

| Artefact | Tolerance |
| --- | --- |
| Tensor outputs, relative root-mean-square error | FP32 0.1%, FP16 1%, INT8 2%, INT4 5% |
| Masks | Intersection over union of at least 0.99 |
| Normal maps | Mean angular error of 1 degree |
| Camera poses | 0.1 degrees rotation, 0.1% of `D` translation |
| Calibration scale factor | 0.1% relative |
| Fields and meshes | 95th-percentile surface deviation of 0.2% of `D` |
| Parametric representations | Equal features, references, and choices in equal order; dimensions 0.1% relative |
| Printability metric values | 1% relative |
| Evaluation metrics (errors, losses, overlaps, rates, and rewards) | 1% relative |
| Stage order, verdicts, topology checks, provenance tags, routes, diagnostics, and job states | Exact match, except where the deciding number lies within its tolerance of the threshold, or a tagged point within the mesh tolerance of a tag boundary |

## Attempt Outcomes

Every stage attempt ends in one of the ways below. This table fixes the precedence between recovery claims: where a row applies, no other recovery claim overrides it. The attempt marker is a record in the job manifest (`A-019`). It names the fencing token, stage, step kind, last attempted step, memory tier, backend, and component. On relaunch the orchestrator acquires job ownership (`A-113`) and reconciles the committed manifest (`A-052`) before it acts on an unfinished marker. A printable export or a delivery keeps no marker: one that dies, or whose memory request the host refuses, ends with the job as it stood before, at the same tiers, since its buffer depends on neither tier, and can be started again. Cancelling an export attempt, exact or printable, likewise ends only that attempt.

| Row | How the attempt ends | Marker | Outcome |
| --- | --- | --- | --- |
| 1 | Its complete final output is committed | Cleared | Stage succeeds |
| 2 | It reports a diagnosed failure | Cleared | The diagnostic is shown and no tier changes |
| 3 | The user cancels, an export attempt aside | Cleared | Row 1 applies to the stage if its output was already committed, otherwise the stage is `cancelled`; the job is `cancelled` either way (`A-021`, `A-052`) |
| 4 | It times out, except as in rows 5, 6, 8, and 14 | Cleared | Row 1 if its output was already committed, otherwise stage and job are `timed-out` (`A-021`, `A-052`) |
| 5 | Exact boundary-representation export times out, fails, or loses its worker | Cleared | Only the attempt ends; stage and job await the user's choice under `A-064` |
| 6 | Parametric compilation times out or loses its worker | Cleared | `A-023` diagnostic |
| 7 | Storage rejects or loses data | Cleared | Job enters `storage-exhausted`, `storage-error`, or `artefact-evicted` and later resumes at the same tier (`A-017`, `A-101`, `A-045`) |
| 8 | The GPU or accelerator context is lost, or work submitted to it does not finish within `heartbeat_timeout` | Kept | Same attempt continues under `A-020` |
| 9 | The host reports an allocation failure, except in rows 5 and 14 and in a printable export, or the minimum tier's estimate exceeds the memory budget | Cleared | New attempt one memory tier lower (`A-106`); at the minimum tier, the retries of `A-107`, then the clean halt (`A-108`) |
| 10 | Worker, tab, or process dies during a step not covered by rows 5, 6, and 11 to 14, printable export aside | Left unfinished | Resumes one memory tier lower (`A-106`); at the minimum tier, as row 9 |
| 11 | Process dies during parametric compilation | Left unfinished | `A-023` diagnostic naming the last attempted step, with a retry only if the user confirms it (`A-109`) |
| 12 | Process dies during image decoding | Left unfinished, naming the image digest | That image alone is retried at the lowest tier and marked `rejected` if the process dies again (`A-109`) |
| 13 | Process dies during exact boundary-representation export | Left unfinished | Stage and job await the user's choice under `A-064` (`A-109`) |
| 14 | An image decoder traps, dies, reports exhausted memory, or finishes no image within `heartbeat_timeout`, while the orchestrator survives | Returned to the stage's own step kind (`A-019`) | That image is `rejected` with that reason, or kept for a restart where `A-114` says so, the decoder restarts, and the batch continues at the same tier (`A-114`) |

## Implementation-Agnostic Architecture

### Capability Parity, Compute Backends, and Resource Governor

- A-001: Desktop browser, mobile browser, and native installed deployment targets expose the identical set of user-visible capabilities.
  - definition: The capabilities are image ingestion, click-guided masking, explicit scale calibration, organic reconstruction, parametric reconstruction, hybrid reconstruction, relief reconstruction, manual route override, solidifying repair, printability reporting, printable-solid export, and user-selectable exact boundary-representation export. Exact export covers what has a parametric representation (`A-010`): a parametric solid, or the parametric part of a hybrid by itself. For an organic or relief solid, and for a hybrid as a whole, the application tells the user that it has no exact surfaces and offers printable export.
  - rejected-alternatives: Dropping hybrid, relief, or exact export from the smallest targets (the user ruled out gating capability by device).
  - reopen-trigger: Only if the user accepts a reduced target.
  - evidence: User requirement. Optional native depth and pose sensors are input signals, not capabilities, since every target can calibrate and recover poses without them.
- A-120: A deployment target, accelerator path, depth-sensor model, or store-signed weak-copyleft distribution is advertised as supported only when a committed evidence record for that class exists.
  - definition: An evidence record names the class, build digest, host, date, and passing checks, and counts only once a maintainer has approved the change that adds it, and for a build with the same digest. The build digest covers every file that the release build reads, pinned dependencies included, except the support matrix and release notes. A test build of the same files has the same digest, and adding a record does not change it. A deployment target needs a full parity-suite run on that class of device or operating system, an accelerator path needs a run that reports execution on the accelerator, a depth-sensor model needs an `A-089` accuracy run, and a store-signed weak-copyleft distribution needs a legal-review record, in which a qualified person states that its licence duties are met. That record is not the clearance of a single item under `A-014`.
  - rejected-alternatives: Advertising support from emulator or simulator results alone (they do not reproduce device memory, drivers, or sensors); removing a capability until evidence exists (breaks `A-001`).
  - reopen-trigger: If emulated results are shown to predict device results for a class.
  - fallback: Without a record the class is labelled `unverified` in the application and release notes, its capabilities remain in the build, a depth sensor's signal is refused as a scale source (`A-090`), and a store-signed distribution that carries a weak-copyleft module is not published.
- A-002: Every deployment target completes the reconstruction pipeline on a CPU fallback backend whenever GPU compute is unavailable or unusable.
  - definition: Unusable means initialisation failure, a missing required operator, shader or pipeline creation failure, a device validation error, adapter buffer or binding limits below `tile_min`, or context loss that `A-020` does not recover.
  - rejected-alternatives: Requiring a GPU (excludes hosts without one, and strands a job whose GPU fails); sending work to a server (uploads the user's photographs and needs a connection).
  - reopen-trigger: If every supported host exposes a GPU that never fails the conditions above.
  - evidence: The Multi-View note (WebSfM CPU depth fallback) and the Browser note (single-stage CPU execution when GPU operators are absent) show CPU fallback for individual stages. Neither shows a complete neural pipeline, mobile or native hosts, or the other triggers (tested in `T-003` and `T-010`).
  - fallback: If the minimum tier still exhausts host memory after the retries of `A-107`, the job ends in the `A-108` clean halt. `configs/benchmark.json` gives one baseline job, with its photo count and pixels, for each reconstruction route and mode and for exact export, and every one of them must complete without that halt on every target at its named minimum memory. A job may halt only if it is larger than the baseline of its route and mode: more photos, more pixels in a photo, or, for exact export, more declared features.
- A-071: For identical inputs, build, and host, the CPU fallback backend produces byte-identical canonically serialised stage artefacts whatever the worker count or scheduling order.
  - rejected-alternatives: Accepting results that vary with scheduling (a parity failure could then not be told from noise).
  - rationale: The CPU backend is the reference that `A-037` and `A-077` compare against, so its own output must not vary.
  - reopen-trigger: If order independence is what keeps the compute workload below `multicore_ratio_min`.
  - evidence: No cited demonstration; `T-003` tests it with differing worker counts and forced scheduling orders.
  - fallback: A kernel that cannot be made order-independent runs single-threaded. The kernels of the `A-080` compute workload may not use this fallback, since they must also meet the multi-core bar.
- A-072: CPU fallback outputs agree across instruction sets within the parity tolerance manifest.
  - rejected-alternatives: Requiring identical bytes on every instruction set (forbids fused and wide vector instructions); keeping a separate reference per instruction set (hides drift between targets).
  - reopen-trigger: If a supported instruction set cannot meet the tolerances even with scalar kernels.
  - definition: Every vector path that the CPU backend can choose within one architecture counts as an instruction set of its own.
  - evidence: No cited demonstration; `T-003` tests it on each supported instruction set.
  - fallback: A vector kernel outside tolerance is replaced by the scalar kernel on that instruction set.
- A-073: CPU fallback after a GPU failure runs at the `minimum` level of both governor ladders.
  - definition: A GPU failure is any condition under which `A-002` requires the CPU, the absence of a GPU included, so a host without one runs every heavy stage at both minimum levels.
  - rejected-alternatives: Keeping the tier that the GPU ran (may take many times longer on a CPU without warning); asking the user first (stalls an unattended job).
  - reopen-trigger: If the CPU backend runs a higher tier within the compute budget on the slowest supported host.
  - evidence: Unmeasured design choice; `T-003` tests the selection.
- A-074: The completed fraction that a stage on the CPU fallback backend reports never decreases.
  - rejected-alternatives: An activity indicator (cannot tell slow from hung).
  - reopen-trigger: If completed work proves a poor predictor of remaining time.
  - evidence: Progress is counted in the completed work units of `A-111`.
- A-171: Every progress report of a stage on the CPU fallback backend carries a finite estimate of the remaining duration.
  - definition: Before the first work unit ends, the estimate is the stage's declared work divided by the measured throughput, or by the one that `work_budget_default` implies.
  - rejected-alternatives: Showing no duration until enough units have finished (a user cannot tell minutes from hours when it matters most).
  - reopen-trigger: If recorded first estimates miss the real duration by more than a factor of ten.
  - evidence: The accuracy of the estimate is unmeasured; `T-003` tests that it is finite.
- A-003: The performance governor responds to a measured host memory or compute budget by selecting runtime quality parameters, never by withdrawing a capability.
  - definition: The parameters are grid resolution, numerical precision, sampling step count, tile size, and model weight tier. The compute budget and every configuration's cost are expressed in the same estimated work count, in multiply-accumulate operations, and the budget of a heavy stage is the measured throughput times `stage_time_target`. The memory budget is `memory_share_max` of the free memory that the host reports. Each budget has its own ladder of four levels, `minimum`, `reduced`, `balanced`, and `full` (`A-172`).
  - rejected-alternatives: Disabling features on mobile hosts (breaks `A-001`); one fixed desktop memory profile (crashes constrained devices); static device-class presets (cannot follow background memory pressure or differing adapters within a class); stepping down only after running out of memory (wastes compute and risks the host ending the process first).
  - reopen-trigger: If the minimum tier fails to produce a valid closed solid on a baseline job inside a recorded device memory ceiling, or if measured budgets neither reduce out-of-memory failures nor raise the achieved tier relative to static presets.
  - evidence: The Browser note documents mobile storage-binding limits, 32-bit address ceilings, FP32 widening when half precision is absent, quantised weight sizes, and reduced-step distilled checkpoints (separate weights; reducing steps on unmodified weights is not benchmarked). Native hosts report free memory ([`os_proc_available_memory`](https://developer.apple.com/documentation/os/os_proc_available_memory), 20260923070134; [`ActivityManager.MemoryInfo`](https://developer.android.com/reference/android/app/ActivityManager.MemoryInfo), 20261208144627), but no source shows that a stage can use all of it, since other programs take their share while the stage runs, so only `memory_share_max` of it is planned for. Storage-binding limits are not memory budgets, and browsers do not report free GPU memory.
  - fallback: Where a host exposes no memory or compute telemetry, use the bound for the missing budget (`inflight_cap` for memory on a mobile host, `desktop_memory_bound` for memory elsewhere, `work_budget_default` for compute) and keep adapting within it.
- A-172: The memory tier and the quality tier step down independently.
  - definition: A budget lowers its own ladder first. It lowers the other one only where its own at `minimum` does not meet it.
  - rejected-alternatives: One combined ladder (a job short of memory alone would also lose sampling steps it has time for).
  - reopen-trigger: If recorded jobs nearly always step both down together.
  - evidence: Property of the selection function, tested in `T-003`.
- A-075: The selected configuration's estimated peak allocation never exceeds the memory budget.
  - definition: Where no configuration fits, none is selected and row 9 applies at the minimum tier.
  - decision: Recorded under `A-003`.
  - evidence: Checked by construction.
- A-078: The selected configuration's estimated work count stays within the compute budget whenever some configuration that `A-075` allows meets it.
  - decision: Recorded under `A-003`.
  - evidence: Checked by construction.
  - fallback: When none does, the allowed configuration with the least estimated work runs, and its longer estimated duration is reported.
- A-076: Tightening a budget never raises the selected configuration's estimated use of the resource that budget limits.
  - decision: Recorded under `A-003`.
  - evidence: Property of the selection function, tested over generated budget pairs in `T-003`.
- A-079: An executed configuration's measured peak allocation never exceeds its estimate.
  - definition: The estimate counts all that a stage allocates: decoded pixels, weights, activations, fields, meshes, scratch, precision-widening buffers, and the grown heap of its runtime. Every part of a stage that allocates has an estimate record of its own, whether it is a kernel or another step. Memory that an earlier stage retained is no part of the estimate: the `A-006` fallback deducts it from the budget, and it counts nowhere else. What a vendor runtime or driver allocates internally is counted from the process and device memory that the host reports; where it reports neither, only the buffers requested from it count.
  - rejected-alternatives: Relying on unmeasured estimates (an underestimate ends the host process).
  - reopen-trigger: If every host enforces a per-stage allocation limit itself.
  - evidence: Unmeasured until `T-003` and `T-008` compare estimates with allocator records, which cannot see inside a vendor runtime.
  - fallback: An overrun raises the recorded estimate of the part that caused it to the measured peak before the next selection.
- A-121: On a mobile host that reports no free-memory telemetry, live compute allocations never exceed `inflight_cap`.
  - definition: Live compute allocations are those that the `A-079` estimate counts.
  - rejected-alternatives: Allocating until a request fails (may end the tab or process first).
  - reopen-trigger: If mobile browsers report free memory, or a device record contradicts the default.
  - evidence: No device ceiling has been measured, so the cap is a fixed conservative default rather than a derived figure.
  - fallback: Weights larger than the remaining headroom are streamed from the artefact store block by block instead of being held whole.
- A-004: Native installed hosts execute the same versioned core stage contracts as browser hosts.
  - rejected-alternatives: Separate browser and native codebases; limiting native applications to the browser compute ceiling.
  - rationale: One core contract prevents drift, and narrow override seams still reach dedicated resources.
  - reopen-trigger: If a native-only capability cannot be expressed as an equivalent slower or user-calibrated browser stage under `A-001`.
  - evidence: The user asked for a native application that uses resources better, not for a different product.
- A-077: Matched inputs, calibration, and quality configuration produce matching results on every target.
  - definition: Results match when the parity tolerance manifest says so, with provenance tags compared at corresponding surface points.
  - rejected-alternatives: Testing each target only against its own earlier results (targets could drift apart unseen).
  - reopen-trigger: If a target cannot be forced to one shared quality configuration.
  - evidence: Unmeasured until `T-010` compares every target with the CPU reference backend at one forced configuration.
  - fallback: The `A-037` comparisons cover the portable GPU backend too, and any kernel or stage that leaves tolerance on it runs on that host on the CPU reference backend. A route whose result still misses on a target runs there on that backend in every build.
- A-037: Optional native hardware-acceleration and memory-mapping overrides keep stage outputs within the parity tolerance manifest of the portable and CPU reference backends.
  - definition: The compared runs have equal inputs, route, seed, and values of all five parameters of `A-003`, so that only the backend differs.
  - rejected-alternatives: Native-only pipeline forks that bypass stage contracts; vendor-specific numerics without a shared tolerance check.
  - rationale: Fixed tolerances stop acceleration from silently changing results.
  - reopen-trigger: If no accelerator on a supported platform can keep stage outputs within the manifest.
  - evidence: No accelerator parity has been measured.
  - fallback: The `A-080` measurement on the user's host also compares the output of every kernel that the override registers with that of the CPU reference and, where the host has one, of the portable backend, or the bytes that it maps with those that it reads. Before a heavy stage first uses the override with a component, weight, or precision that it has not used it with before, the same comparison is made for that stage's output on a small input shipped with the application. An override that breaches tolerance in a kernel, or was never compared, is disabled, one that breaches it only in a stage is disabled for that stage, and the portable or CPU reference backend runs instead.
- A-080: Each enabled native override meets its speed bar on its named benchmark workload.
  - definition: The overrides are native GPU and neural-accelerator backends, memory mapping, and multi-core CPU scheduling. For a native backend the bar is a time for the kernels that it registers within `override_ratio_max` of that of the portable GPU backend on the same host, or of the CPU backend where the host has no usable adapter for the portable one. For memory mapping it is a time for mapped reads within `override_ratio_max` of that of error-returning file calls. For multi-core scheduling it is a throughput with four workers of at least `multicore_ratio_min` times that of one worker. The application measures each ratio on the user's own host, before the first job that could use the override and again after a change of build, operating system, device, or driver, or of a runtime or execution provider that comes from outside the build. It first stores that the measurement has begun, then runs it under a watchdog of `heartbeat_timeout` in the boundary that a heavy stage would have; one that began and never finished is not repeated until such a change.
  - rejected-alternatives: Enabling every override that passes parity (it may be slower); enabling by platform list, or by a ratio measured on another machine (hosts within a platform differ).
  - reopen-trigger: If workload ratios do not predict the ratios measured on the benchmark multi-view job.
  - evidence: Unmeasured until `T-003` (compute and processor cores) and `T-004` (memory mapping) record the ratios.
  - fallback: An override that misses its bar on a host, has no measured ratio there, or uses an outside runtime or provider whose version cannot be read is disabled there; without multi-core scheduling, one worker runs.
- A-038: Optional local depth and camera-pose sensors supply external input priors outside the with-and-without override parity requirement.
  - definition: A pose prior replaces image-based registration in the small-set route once features matched between the views agree with it within `hull_reprojection_max`; otherwise it is discarded and registration runs. A depth prior, scaled to the camera poses unless `A-090` accepts its own scale, narrows the depth search of the measured route and lets silhouette carving open concavities that silhouettes cannot show. A view's depth is used only if every triangulated inlier feature that the view sees agrees with it within `support_depth_max`, and a single reading only if another view's depth confirms it within the same bound. Depth that fails, or that no feature can check, is discarded and reported.
  - rejected-alternatives: Making depth or pose sensors mandatory (breaks `A-001`); trusting a pose prior without the feature check (a drifted pose shears the hull); using pose priors to replace registration in the measured route as well (its many matches fix poses more tightly than a phone sensor does); using depth without its checks (a wrong reading would carve away material); adding depth readings to the surface as samples (their error would be printed); treating pose priors as a scale signal (the metric-pose results cited under `A-011` still show 1% to 2% scale error).
  - reopen-trigger: Never for browser parity; revisit the pose-only rule if camera-pose priors alone meet `scale_error_max` on the `A-089` fixtures, and a prior's use in reconstruction if `T-011` shows no lower surface error with it.
  - evidence: The Printable note records one phone depth-sensor accuracy study (about 1 cm absolute error, about 5 cm detection limit). Native depth and pose capture is otherwise unverified. At that error the checks refuse depth on small objects. What both priors gain in reconstruction is unmeasured until `T-011`, which compares them exact and with the errors of such a sensor.
  - fallback: When a sensor is absent or fails, or its prior is invalid or discarded by these checks, the job uses user calibration, image-derived camera poses, and reconstruction without depth. A depth prior that only `A-090` refuses sets no scale, and still guides reconstruction once scaled to the camera poses.

### Modular Stage Pipeline, Isolation, and Replaceable Contracts

- A-005: Execution is decomposed into five discrete pipeline stages: ingestion and masking, camera and scale calibration, geometry reconstruction, solidifying and printability verification, and export.
  - definition: The first four are the heavy stages.
  - rejected-alternatives: One monolithic process holding every intermediate (adds all the memory peaks); per-operator process boundaries (multiply serialisation without isolating the heavy peaks); fewer, merged stages (combine incompatible memory peaks in one worker).
  - reopen-trigger: If a benchmark shows that two adjacent stages must share memory to meet an accuracy gate.
  - evidence: The Browser note infers, without a benchmark, that multi-stage pipelines above 4 GB fit a 32-bit browser runtime only by releasing one session per stage.
- A-081: A stage that uses more than one model releases each model before it loads the next.
  - rejected-alternatives: Keeping a stage's models resident together (adds their memory peaks, which is what stage isolation avoids).
  - reopen-trigger: If a benchmark shows that a stage must keep two models resident together to meet its accuracy gate.
  - evidence: The same inference as `A-005`; `T-001` tests the rule with mock models and `T-008` with real multi-model stages.
- A-039: Stages exchange data exclusively as versioned, immutable, content-addressed artefacts persisted in a local artefact store.
  - rejected-alternatives: In-memory hand-offs (prevent crash recovery and tier step-down from completed checkpoints); a mutable path-keyed store (risks stale reads and silent partial overwrites).
  - reopen-trigger: If inter-stage serialisation (manifest access, hashing, encoding, and storage I/O) exceeds `serialise_share_max` of the benchmark multi-view job in `configs/benchmark.json`. A breach reopens only the persistence mechanism, not stage isolation.
  - evidence: Storage capability and its sources are recorded under `A-018`, `A-027`, and `A-131`; hand-off overhead is unmeasured until `T-010` records it.
  - fallback: Storage rejection, write errors, and eviction follow `A-017`, `A-101`, and `A-045`.
- A-006: Each heavy stage executes in a dedicated disposable memory boundary that has ended before the next heavy stage or retry allocates working memory, however the stage exited.
  - rejected-alternatives: Persistent warm worker pools; a shared allocator reset between heavy stages.
  - rationale: Only ending the boundary reclaims what an allocator retains or fragments.
  - reopen-trigger: If a reusable boundary returns to its pre-stage memory footprint after every heavy stage on the most constrained supported hosts.
  - evidence: The Browser note reports post-processing exhausting a 4 GiB heap on large subjects. Allocator retention across stages is an assumption.
  - fallback: Where a host cannot isolate heavy stages, they run in process one memory tier lower, and the allocator is destroyed and native-library and accelerator allocations released between stages and before any retry. Memory not confirmed reclaimed, including that of a thread retired under `A-021`, is deducted from the next stage's budget, and `A-106` applies if allocation still fails.
- A-082: Printable-solid export holds a peak buffer within `export_buffer_max` whatever the mesh or output size.
  - definition: The buffer is everything that the export stage allocates, including the parts of the mesh and its tags that it reads from the artefact store, its `A-141` sidecar, and, in a browser, what it asks the host to hold for store reads, digests, and a hand-over.
  - rejected-alternatives: A disposable boundary for export as for the heavy stages (its start-up and hand-off buy nothing once the buffer is bounded); building the file in memory (its size grows with the mesh).
  - reopen-trigger: If an export format cannot be written in one pass within the bound.
  - evidence: Unmeasured until `T-006` exports meshes of increasing size.
  - fallback: A destination that cannot seek or accept a stream receives the committed file (`A-018`) in bounded chunks.
- A-083: Optional exact boundary-representation export runs in its own isolated worker.
  - rejected-alternatives: Running it inside the orchestrator (a kernel crash would end the job); reusing a heavy stage's boundary (`A-006` has already ended it).
  - reopen-trigger: If an exact kernel contains its own crashes and hangs.
  - evidence: Realised and tested under `A-029` and `A-144`.
  - fallback: Hosts without isolated workers follow the `A-006` fallback and row 13.
- A-007: A custom-trained or clean-room component that conforms to the same major contract version replaces any pipeline component without changes to adjacent stages.
  - definition: The nine component contracts are segmenter, calibration solver, reconstruction model, inference runtime, parametric compiler, solid kernel, printability analyser, exporter, and compute backend. A component that reads or writes a persisted inter-stage artefact also conforms to that artefact's versioned schema.
  - rejected-alternatives: Coupling orchestration to one model family or geometry library (a licence change or a better model would then force a rewrite); loading plugins discovered at run time (larger security surface and cross-target verification cost).
  - reopen-trigger: If a conforming component cannot be expressed without changing an adjacent stage.
  - evidence: The Image-to-3D note documents licence conflicts, exclusions, and replacement choices across matting, multi-view, generative, parametric, and solid-kernel layers.

### Geometry Reconstruction, Parametric IR, Scale, and Printability

- A-033: The job dispatcher routes every job with at least one accepted image to the user-selected organic, parametric, or hybrid reconstruction mode.
  - definition: A hybrid job carries the user's marking of which regions are parametric. A hybrid job with no marked region is diagnosed and not dispatched.
  - rejected-alternatives: Limiting parametric reconstruction to one front view (ignores the user's other photographs); exporting and re-importing the parts of a hybrid as separate models (loses their shared frame and tags).
  - reopen-trigger: If a joint organic and parametric model replaces the separate sub-routes.
  - evidence: User requirement, with organic routing described in the Multi-View note.
- A-093: A hybrid job's organic and parametric sub-route outputs are composed into one solid in one shared frame.
  - definition: One solid is one connected body. The job's one scale applies to that frame, so both parts are calibrated together or not at all.
  - decision: Recorded under `A-033`.
  - evidence: Design choice with no cited feasibility evidence in the audits; realised and tested under `A-152`.
  - fallback: Both outputs are placed by the job's camera poses and scale, a generated one after it has been placed in the primary view's camera as in the `A-008` fallback or, where no point inside its mask is registered, at the depth where the lines of sight through its outlines in several marked views pass each other, or else at that of the parametric part's centre. It is generated from the unmarked part of the object's outline, with a seam into the marked region, since what a model invents behind the whole outline would grow out round the part. A part built from assigned axes (`A-151`) is first turned so that the primary view's camera looks along that view's axis with the stated object axis up, then moved and scaled until its outline best overlaps that view's contour, at the median depth of the registered points inside it or else at any one depth. Other views with an axis but no pose get their cameras from the part likewise. The composition has failed (`A-152`) if the primary view of such a part has no axis, if the visible part of either in the composed solid misses `secondary_iou_min` against its own regions in any view that carries a marking, which are the marked ones for the parametric output and the rest of the object's mask for the organic one, or if the composed solid is not one connected body. Where only one view carries a marking, the user is told that an offset in depth along it cannot be checked.
- A-008: For organic reconstruction, the dispatcher automatically selects the measured, sparse-view, or single-image route from the number and registered coverage of the accepted photos.
  - definition: One accepted photo selects single-image generation. From two photos up to one fewer than `dense_views_min` select sparse-view conditioned generation. With `dense_views_min` or more, registration is attempted, and measurement-first reconstruction runs when the registered views meet `dense_views_min`, `dense_spread_min`, and `dense_overlap_min` together. A set that misses any of these follows the fallback below.
  - rejected-alternatives: Treating every multi-image input as single-view hallucination; manual selection only (users cannot judge registered coverage); refusing small photo sets (the user asked for one or more images); permanent silhouette carving for small sets (never shows a concavity, and needs well-spread views).
  - rationale: Measured reconstruction keeps true dimensions and generation invents unseen regions, so the photos decide.
  - reopen-trigger: If one learned model shows dimensional error below `scale_error_max` and 95th-percentile surface deviation on measured regions below `support_depth_max` for both dense and single-photo captures, on a benchmark named before the comparison.
  - evidence: The Multi-View note distinguishes measuring methods, grounded sparse-view generation, and single-image methods that ignore extra user photos. Its WebSfM evaluation does not cover small tabletop objects, and placing single-view output in a camera and checking it against secondary views is a design choice with no cited feasibility evidence.
  - fallback: When registration of such a set fails or its registered coverage is insufficient, the system diagnoses it and offers the sparse-view route, which starts only if the user accepts and then follows the sparse-view rules whatever the photo count. Without a sparse-view model, the job uses silhouette carving if it meets `hull_views_min`, `hull_spread_min`, `hull_reprojection_max`, and `hull_silhouette_min`, warning that concavities stay filled unless a depth prior shows them. Otherwise it generates from the primary view and places the model in that view's camera, at the median depth of the registered points inside the mask and in the orientation and scale whose outline best overlaps it. If that overlap misses `secondary_iou_min`, or the view has no pose or no registered point inside the mask, every secondary view is `unused`. If not, every registered one is checked for scale (the factor that fits the model's projected outline to the view's) within `scale_conflict_max` of one and silhouette overlap of at least `secondary_iou_min`, reporting each mismatch and each view that cannot be registered.
- A-084: An explicit user selection of relief reconstruction dispatches a fixed-view, multi-lighting photo set to the relief component, bypassing the automatic route selection.
  - definition: Relief is an organic sub-route. A set below `relief_images_min` is refused with a diagnostic, and a relief set is never dispatched to the measured or sparse-view routes.
  - rejected-alternatives: Detecting lighting stacks automatically (they look like failed multi-view captures).
  - reopen-trigger: If a lighting-stack detector separates the two cases without error on a named fixture set.
  - evidence: The Non-Photogrammetric note says that `LINO-UniPS`, which is not in the component table, needs at least four stationary images, gives lower counts for other photometric stereo methods, and says that all of them yield only a single-view normal map. The weight-free component needs four as well, for the reason that `A-122` gives.
- A-041: A user's manual route selection replaces the dispatcher's automatically selected route on any job.
  - definition: Provenance tagging, the topological gate, and the printability report apply to an overridden route unchanged. A route whose minimum inputs are missing is refused with a diagnostic. They are `support_views_min` registered views for the measured route, two accepted photos for the sparse-view route, `relief_images_min` images for relief, and one accepted photo for any other. A route that `A-150` withholds from the build is not offered, and a job that names it all the same is refused with that reason. The remaining limits of `A-008` guide only the automatic choice.
  - rejected-alternatives: Automatic routing only (strands a job that the heuristics misclassify); a manual route that skips the checks (would export unverified geometry).
  - reopen-trigger: If recorded overrides almost never improve a result.
  - evidence: Coverage heuristics misclassify reflective, thin, or ambiguous captures.
- A-051: The dispatcher forwards every accepted view to the selected route without pruning any at dispatch.
  - rejected-alternatives: Keyframe selection at dispatch (discards features visible only in secondary views).
  - reopen-trigger: If the minimum tier cannot retain all supplied views even when they are batched and downsampled.
  - evidence: The user asked for reconstruction from multiple images. Holding every view at the minimum tier is unmeasured until `T-008`.
  - fallback: When a tier cannot hold every view at once, the route processes them in sequential batches or at reduced resolution, and follows `A-106` if allocation still fails.
- A-094: Every job reports, per accepted view digest, whether the view was `conditioned`, `checked`, or `unused`.
  - definition: `conditioned` means that the geometry of any part was built from the view, whether or not it was also compared, `checked` means that it was only compared with the result, and `unused` means that it was neither and carries a diagnostic. Use for poses or scale alone does not count as building.
  - rejected-alternatives: Reporting only the views that were rejected (hides accepted views that had no effect).
  - reopen-trigger: If every route conditions on every accepted view.
  - evidence: Bookkeeping over view digests that the dispatcher already holds.
- A-040: Every output surface region is tagged `measured` only where it passes the support test, and `inferred` everywhere else.
  - definition: Tags are held per triangle or face group on the output of every reconstruction, repair, remesh, composition, and export stage. The support test passes only if every corner of the region, and interior points no farther apart than `support_depth_max`, each lie within that distance of a point that at least `support_views_min` accepted photos triangulate within `support_reprojection_max`, or of a reading of an accepted calibrated depth prior. Those photos, or the reading's view, must see the tested place: its face turns towards the camera and nothing else on the surface hides it. When a stage replaces a face, the new one passes only if the nearest point of the old surface to each such point is `measured` and within `repair_deviation_max`; surface that a stage adds, such as a closed hole, never passes. Generated geometry is `inferred` even where a photo shows it.
  - rejected-alternatives: Mixing invented and measured surfaces without labels; dropping tags during repair or export.
  - rationale: Makers must know which faces rest on measurement.
  - reopen-trigger: Only if no surface region is ever inferred.
  - evidence: The Multi-View note separates measured from hallucinated regions. Deriving support per triangle and carrying it through re-extraction is unverified until `T-011`, `T-006`, and `T-008`.
  - fallback: A region whose support cannot be established is tagged `inferred`.
- A-009: Organic solids are represented canonically as a closed volumetric signed-distance or occupancy field from which the exported mesh is extracted.
  - rejected-alternatives: Open surface meshes, unstructured triangle soups, or view-dependent radiance or splat clouds as the printable representation; a directly generated closed mesh as the canonical form.
  - rationale: Slicers need closed oriented solids, and one field gives one extraction path for every generator.
  - reopen-trigger: If printing toolchains accept volumetric fields or spline-based organic input directly.
  - evidence: The Printable note documents that flexible dual-grid outputs carry no watertight or manifold guarantee and contain small holes, and that such triangle soups need winding-number or flood-fill re-voxelisation. Some field extractors also leave non-manifold edges or self-intersections, so every extraction is checked under `A-012`.
- A-010: Parametric parts are represented canonically as a typed, grammar-constrained intermediate representation compiled by a solid kernel, never as executable script.
  - definition: The representation covers sketch profiles, extrusions, revolutions, Boolean operations, analytic fillets and chamfers, and feature dimensions.
  - rejected-alternatives: Evaluating general-purpose scripts in the client; unstructured token sequences; pure primitive trees (cannot express sketches or analytic fillets cleanly); direct boundary-representation topology prediction (a design judgement, not evaluated in the audits); constraint-solver graphs (a solver may find several solutions or none, and which one it finds depends on its start and its version, so equal representations would not compile to equal geometry under `A-087`); adding lofts, sweeps, and shells (the default mesh kernel has no such operation, and simple printed parts seldom need them) or patterns (repeated features already express them).
  - rationale: A sketch-and-Boolean schema maps directly onto deterministic kernels and manufacturing edits, and scripts can execute code or exhaust resources.
  - reopen-trigger: If a sandboxed scripting runtime shows no arbitrary-code exposure and a compilation failure rate no higher than the grammar-constrained route on the same real-photo benchmark; if direct boundary-representation prediction beats it on validity and on editability (the fraction of compiled faces changed outside the edited feature); if a constraint solver with one defined solution for every solvable sketch passes the fixtures of `A-087` and `A-088`; or if dropped training programs exceed `op_drop_max` in the `T-009` data report.
  - evidence: The audit of [arXiv 2410.03417](https://arxiv.org/abs/2410.03417) reports 34.7% invalid sequences on real photos and 9.27 times worse Chamfer distance than on synthetic renders, the audit of [arXiv 2608.30617](https://arxiv.org/abs/2608.30617) reports 48.72% invalidity on real photos, the audit of [arXiv 2412.14042](https://arxiv.org/abs/2412.14042) documents script-execution risks and kernel memory leaks, and the browser kernel audit confirms that analytic fillets need a boundary-representation kernel. The audit also credits the mesh kernel with lofting, but the [`manifold` 4.0.0 header](https://github.com/elalish/manifold/blob/v4.0.0/include/manifold/manifold.h) declares extrusion and revolution only.
- A-085: Any learned decoder that emits the parametric representation enforces its grammar at decode time.
  - rejected-alternatives: Checking the grammar only after decoding (spends a whole decode on output that cannot compile).
  - reopen-trigger: If unconstrained decoding reaches the same validity on the `A-068` splits.
  - evidence: The invalidity rates cited under `A-010` come from decoders without grammar enforcement. The effect of enforcement on real photos is unmeasured until `T-009` has a trained decoder and a cleared real-photo split.
- A-086: Structurally equal parametric representations serialise to byte-identical canonical form.
  - definition: Structural equality is judged after the schema normalises numerics, defaults, and ordering. It is not geometric equivalence.
  - rejected-alternatives: Comparing representations field by field (gives no stable content address under `A-039`).
  - reopen-trigger: If the schema gains a value with no unique normal form.
  - evidence: Property of the schema's normal form, tested in `T-007`.
- A-087: Equal parametric representations compile to identical geometry and topology on the same target and build.
  - definition: Export metadata that carries no geometry, such as timestamps, is excluded.
  - rejected-alternatives: Accepting results that agree only within tolerance on one build (hides kernel races).
  - reopen-trigger: If a kernel's variation survives single-threaded execution.
  - evidence: Unverified for either kernel until `T-007`.
  - fallback: A kernel that varies between runs is run single-threaded.
- A-088: Equal parametric representations compile across targets within the geometric tolerances of the parity tolerance manifest.
  - rejected-alternatives: Requiring identical geometry across targets (the browser and native kernels are separate builds).
  - reopen-trigger: If one kernel build runs on every target.
  - evidence: The default compiler divides every curve with square roots and sums alone, which IEEE 754 rounds alike on every target, so both builds hand their kernel the same coordinates. That the two builds of the kernel then agree is unverified until `T-007` and `T-010` compare targets.
  - fallback: A native kernel build that differs from the browser's beyond tolerance counts as one that cannot be built for that target, and that kernel's own fallback applies (`A-028`, `A-063`).
- A-095: A parametric route that extrudes a single-view profile takes its extrusion depth from a user-entered dimension.
  - definition: Export is blocked and the dimension requested until it is supplied. Side and rear faces of the extrusion are tagged `inferred`. The dimension is the part's extent along its depth axis, which is the normal of the flat face turned most directly towards the camera or, on a part without one that faces it, the viewing direction. A photograph taken at an angle therefore does not change it. A learned decoder that replaces the route is given the same dimension and places its part so that the third axis of the representation is that depth axis. A part whose extent along the third axis misses the dimension by more than `scale_error_max` is a failed compilation (`A-023`).
  - rejected-alternatives: Estimating depth from one image (uncalibrated monocular depth is ruled out by `A-011`); a silent default thickness (the part has a wrong size and nobody is told); measuring a decoder's part along the view (in an oblique photograph that is not the dimension that the user measured, so a right part would fail).
  - reopen-trigger: If a promoted parametric decoder predicts out-of-plane dimensions within `scale_error_max` on real photos.
  - evidence: Follows from projective geometry; no device or model capability is assumed.
- A-011: Absolute millimetre scale is established exclusively from an explicit calibration signal.
  - definition: The signals are a user-entered linear measurement spanning at least `measurement_span_min` of the object's extent along its direction, a detected printed scale target with declared physical size, and a calibrated native depth prior that `A-090` accepts.
  - rejected-alternatives: Using monocular depth predictions as millimetres (the rationale); using the subject distance of image metadata (one rounded number from the lens position, without a stated error or the point that it was measured to).
  - rationale: Audited models show a relative error of 13% or more on several benchmarks without external metric priors, many times `scale_error_max`.
  - reopen-trigger: If a commercially clean monocular scale estimator, or the subject distance of a camera model, meets `scale_error_max` on independent close-range rigid-object benchmarks.
  - evidence: The Printable note cites MoGe-2 unaligned metric depth error of 15.7% overall and 26.9% on close-range data, about 1 cm absolute error for one phone depth sensor, a 1.68 mm width outlier after manual scaling, and volume bias above 1% for marker-scaled phone stills but within it for video. The Multi-View note and the audit of [arXiv 2509.13414](https://arxiv.org/abs/2509.13414) cite 13% images-only scale error for MapAnything, and an unposed depth error of 22% to 31% on ScanNet alone (lower on others), falling to 1% to 2% only with external metric poses or depth.
- A-089: Every accepted calibration signal type keeps worst-case linear-dimension error below `scale_error_max` on the versioned acceptance fixtures.
  - definition: The fixture manifest states each fixture's object size, capture conditions, sample count, and whether it is a photograph or a render. The error is that of a known dimension of the fixture's reference geometry, other than the one used for calibration, once the signal's scale factor is applied to it; errors of reconstruction are not in it. On rendered fixtures without blur or shadow that meet `capture_span_floor`, `capture_angle_floor`, and `capture_contrast_floor`, with views no more than a right angle apart, a signal other than a depth prior is never refused for its condition, so the bar cannot be met by refusing.
  - rejected-alternatives: One accuracy bar averaged over all signal types (hides a poor one behind good ones).
  - reopen-trigger: If printed parts show that a different bar decides whether they fit.
  - evidence: Measured by `T-005` on its fixtures. The marker and manual-scaling results cited under `A-011` are errors of reconstructed geometry, which the definition leaves out, so they neither support nor refute this bar.
  - fallback: A signal type that misses the bar in some other capture condition is refused in that condition with guidance to recapture or measure by hand.
- A-090: A native depth prior is refused as a scale signal unless its sensor model's qualified error bound is below `scale_error_max` of the object's size at every range that it reads.
  - definition: Qualification is an `A-089` accuracy run for that sensor model, held as an evidence record under `A-120`. For each stated interval of ranges it gives as bound the largest error, as a length, of a known dimension over all the run's surfaces, which include a matt, a glossy, and a dark one, so no prior is refused for its surface. That bound holds only for objects no larger than the largest dimension that the run measured in that interval, since an error that grows with the dimension would pass it on a larger one, so a larger object refuses the prior. The application counts a record only if its digest is in the list that the release build makes of the records whose approval tags it has verified, and without that list it counts none. The readings that count are those inside the object's mask, except those directly next to its edge. One in no stated interval refuses the prior. The object's size is the greatest distance between two points of its mask in any view, taken at the nearest reading that counts in that view, so a background reading, which is farther away, cannot enlarge it.
  - rejected-alternatives: Accepting any prior with calibration metadata (metadata does not state accuracy); qualifying by sensor class (error differs by model and range); giving the bound as a share of the dimension (an error of fixed size, which depth noise is, would pass it on large dimensions and fail small objects).
  - reopen-trigger: If sensors report a per-reading error bound that qualification runs confirm.
  - evidence: The one audited sensor study would fail this bar on small parts (the Printable note).
  - fallback: No sensor model is qualified until a record exists. Its depth still guides reconstruction as `A-038` defines, and scale comes from user calibration.
- A-091: Scale calibration refuses every invalid signal with a diagnostic.
  - definition: Invalid means a non-finite or non-positive measurement or marker size, degenerate endpoints or marker corners, a measurement that spans less than `measurement_span_min`, a missing marker size, a depth prior that names no sensor model or gives no finite, positive focal length for its depth image, or a depth prior without one finite, positive reading that counts under `A-090`; single readings that are neither count as unmeasured. The span is the measurement's length divided by the reconstructed object's extent along the same direction, which needs no choice of axes. Until the object is reconstructed, the measurement is provisional and export stays blocked.
  - rejected-alternatives: Correcting a bad value automatically (guesses at a dimension only the user knows); ignoring it and using another signal silently (hides the mistake).
  - reopen-trigger: If recorded refusals show that a rule rejects signals that would have met `scale_error_max`.
  - evidence: Such values otherwise produce silently mis-scaled parts.
- A-036: Every printable-solid and exact boundary-representation export stays blocked while two accepted calibration signals disagree by more than `scale_conflict_max`, until the user resolves the conflict.
  - definition: Every pair of signals is compared, of the same or different types, however many there are. The exports of `A-108` on a halted job are neither kind and stay possible. A measurement's endpoints are marked on two posed views, which triangulate them, or picked on the reconstructed object before export.
  - rejected-alternatives: Automatic precedence between signal types (silently picks one of two conflicting scales); averaging (yields a scale neither signal supports).
  - reopen-trigger: If paired-signal benchmarks show that the default tolerance blocks valid pairs or passes mis-scaled ones.
  - evidence: Conflicting or mistyped measurements otherwise yield mis-scaled parts; the tolerance is unvalidated.
- A-049: A job is `uncalibrated` if and only if it has no accepted `A-011` calibration signal, whatever its images' metadata says.
  - rejected-alternatives: Deriving the status from image metadata (blocks a measured job and passes an unmeasured one).
  - reopen-trigger: If image metadata becomes an accepted signal under `A-011`.
  - evidence: Stripped image metadata does not invalidate an explicit measurement, and complete lens metadata alone gives no millimetre scale.
- A-050: Uncalibrated jobs are blocked from every printable-solid and exact boundary-representation export.
  - rejected-alternatives: Exporting at an assumed scale with a warning (the file outlives the warning).
  - reopen-trigger: If printable formats can mark a solid as unscaled and slicers honour it.
  - evidence: Prevents arbitrary-scale geometry from being shipped as dimensionally accurate parts.
- A-012: Every exported printable solid and exact boundary-representation solid has passed the topological gate.
  - definition: The gate requires a solid that is watertight, a two-manifold, consistently outward-oriented, free of self-intersection, free of degenerate elements, and of positive volume. Degenerate means an edge below `edge_min`, a face below `area_min`, duplicate vertices within `edge_min`, or adjacent faces folded beyond `fold_angle_max`. Positive volume means above `volume_min`. Coincident faces with zero clearance count as self-intersection. Predicates are decided exhaustively with exact arithmetic, never by sampling, on the coordinates as the target format will store them, since rounding can fold or cross faces. The fourth stage therefore repairs the solid, rounds it for the chosen or default format, checks it, and analyses it (`A-013`) in its own disposable boundary, and commits the rounded solid, its verdict, and its report as one artefact. The orchestrator hands an exporter only such an artefact with a passing verdict. Choosing another format later runs the stage again.
  - rejected-alternatives: Leaving the check to slicers (each repairs differently and silently); running the gate in the orchestrator (a crash or hang on a dense mesh would end the job without a step-down); sampling self-intersection on constrained hosts (can miss a defect).
  - reopen-trigger: If printing toolchains define a different validity contract for solid input.
  - evidence: The Printable note documents generators and extractors that emit open boundaries, non-manifold edges, or self-intersections, and the Multi-View note says that photos of an object on a table say nothing about its base. Evaluating the predicates on exact solids and the cost of the exhaustive self-intersection check on dense meshes are both unmeasured until `T-006` and `T-007`. In the type definitions of `replicad-opencascadejs` 1.2.1 the validity test `BRepCheck_Analyzer` takes no tolerance, and `BRep_Tool` gives the tolerance of each vertex, edge, and face.
  - fallback: An exact solid is checked by the kernel's validity test, by the rule that no vertex, edge, or face has a tolerance above `edge_min`, and by the full gate on its tessellation at `tess_chord_max` and `tess_angle_max`, which runs in a disposable boundary as part of the export attempt, so rows 5 and 13 cover it. A check that fails or cannot complete blocks that export, and a blocked exact export proceeds to `A-064`.
- A-042: An organic or other repairable solid that fails the topological gate is repaired automatically.
  - definition: The gate judges the repaired solid like any other (`A-012`). A repairable solid is any output of an organic route, relief included. A parametric result follows `A-116`, and a composed hybrid `A-152`.
  - rejected-alternatives: Local surface repair that preserves untouched facets (no closure guarantee on open or tangled input); asking the user before every repair (interrupts the common case without giving a better choice).
  - reopen-trigger: If a permissively licensed local repair passes the same fixtures with lower surface deviation.
  - evidence: The Printable note describes winding-number (which needs consistent triangle orientation) and flood-fill re-voxelisation as standard routes. The realisation is `A-139`.
  - fallback: If orientation cannot be made consistent, use flood fill. If repair moves the surface by more than `repair_deviation_max`, measured to the result from every input point reachable from outside without crossing the input, or still fails the gate, block printable export, show the defect report, and offer a thickened-shell rebuild that runs only if the user confirms it, warns that openings, clearances, and small parts may close or vanish, and must itself pass the gate. Surface that repair adds has no such limit.
- A-013: Every exported printable solid and exact boundary-representation solid is accompanied by a geometric printability report.
  - definition: The report gives minimum wall thickness, unsupported overhang zones against the declared build orientation, each with its place and its share of the surface, separate solid bodies, and static base stability as a toppling angle at uniform density, with verdicts against the user-configured `wall_min`, `overhang_max`, `components_max`, `topple_min`, and `build_volume`. Thickness at a point is the distance along the inward normal to the surface that it meets. Every sharp edge or tip tapers to nothing, so a thin point there is left out: one that surface lying wholly within `wall_min` of it joins to the place that its normal meets, if the solid is at least `wall_min` thick along some line parallel to that normal and within `wall_min` of the point. This needs no edge to be recognised on a mesh, and a straight taper counts as thin only below 45 degrees. A thin rib or pin that stands out by less than `wall_min` can be left out in the same way, so the report lists every place left out. The declared build orientation is the rotation that the user gives the solid, none by default. The fourth stage applies it before rounding, and runs again when it changes, so the file's third axis points up and the plate touches the lowest point. Faces within `contact_epsilon` of the build plate are contact, not overhang. Enclosed voids are listed separately from solid bodies. A centre of mass outside the base, or a base contact without area, gives a toppling angle of zero; with several bodies, stability is reported per body. An exact solid is measured on its gate tessellation in the same orientation. The verdicts hold for the thresholds with which the fourth stage ran, and changing one runs it again. An exact export builds its solid from the representation, so a part that only the exact kernel can build still gets its file, and its STEP file has the declared orientation and no shift to the plate. The report is committed with the solid that it describes and shown with the export. The files that are delivered are the export and its `A-141` sidecar. Export fails if its report cannot be produced or describes another solid.
  - rejected-alternatives: Relying on the topological gate alone (closed solids can still be unprintable); leaving printability to slicers (the user learns of a thin wall only after export, and each slicer judges differently); neural printability estimation (an unexplained verdict that needs a cleared weight).
  - reopen-trigger: If representative print failures show a defect class that the four metrics cannot detect.
  - evidence: The Printable note says that closure does not guarantee printability and calls the checks of wall thickness, overhang, and stability standard geometry. Counting bodies is plain connectivity (design inference).
- A-092: The printability analyser returns exactly identical reports for repeat runs on the same solid, build, and host.
  - rejected-alternatives: Random sampling (a verdict near its threshold could flip between runs).
  - reopen-trigger: If a metric can only be estimated by random sampling.
  - evidence: Sample positions are derived from the geometry with no random source; tested in `T-006`.
- A-043: On an uncalibrated job, the printability report differs from a calibrated job's report only in marking every millimetre-based verdict `blocked (uncalibrated)`.
  - definition: The two reports are of the same solid before and after a scale is accepted. Wall thickness and build-volume fit are millimetre-based, and the mark stands in for their figures, samples, and places left out too. Overhang, body count, and stability are not, and their figures are shares, counts, and angles. Since a scale changes how coordinates round (`A-012`), these figures agree within the parity tolerance for printability metric values, and counts and verdicts as that manifest's row for them states.
  - rejected-alternatives: Withholding the whole report (hides the verdicts that need no scale); showing millimetre verdicts at an assumed scale (would be meaningless).
  - reopen-trigger: If a further metric that depends on absolute size joins the report.
  - evidence: Overhang, body count, and toppling angle do not change under uniform scaling, which is plain geometry.

### Licensing and Compliance Boundaries

- A-014: Every distributed code module and model weight, and every dataset, base checkpoint, and teacher used directly or transitively to produce a distributed weight, carries zero UK or EU territory exclusions.
  - definition: Distributed means bundled, optional, or fetched on demand. An exclusion that reaches outputs or derivatives counts.
  - rejected-alternatives: Bundling excluded models behind geolocation flags (still distributes them); separate regional builds or geo-fenced downloads (split compliance and testing across variants).
  - reopen-trigger: Only if the user opts into a build target outside the UK and EU or buys a licence that removes the restriction.
  - evidence: The Image-to-3D note lists UK- and EU-excluded code and models, and the Browser note and the audit of [arXiv 2611.34141](https://arxiv.org/abs/2611.34141) record output and derivative restrictions. None of these files audits the territory terms of the training datasets behind any Phase 1 neural checkpoint.
  - fallback: Unknown, unaudited, unresolved, or conflicting territory terms count as excluded. An item is cleared only when the published terms of it and of every ancestor are pinned by URL, retrieval date, and digest in the manifest and contain no exclusion. Until then the weight is not distributed and its slot follows `A-122`.
- A-034: Every default code module and model weight carries a commercially usable licence.
  - definition: Default means bundled, or fetched and used without an explicit opt-in to a non-commercial component. Commercially usable means irrevocable worldwide commercial use, redistribution, modification, and unrestricted output use, with no revenue, user-count, or usage cap. The base checkpoints and teachers behind a default weight are model weights here and must be commercially usable too. An exact kernel bought under the `A-016` fallback passes instead on a recorded grant of worldwide commercial use, redistribution, and unrestricted output use that covers every distributed copy and cannot be revoked for copies already distributed. A vendor runtime that a distribution bundles or fetches must pass like any other module; one that the host's operating system or driver supplies is not distributed, and the manifest lists it as host-provided. Start-up and runtime code that a platform's toolchain links into every binary it builds needs no right to modify it, only the others, for use inside such binaries. That code of Microsoft's Visual C++ also passes on terms that do not call the grant irrevocable (user decision D4); any other component of Microsoft's still needs a grant that is. This gate does not apply to training datasets in any phase (user decision D1).
  - rejected-alternatives: Shipping research-only components by default; banning optional non-commercial components outright (blocks private research); requiring commercial licences of upstream training datasets (ruled out by D1).
  - rationale: Users may sell what they print and redistribute the application.
  - reopen-trigger: Only if the user selects a non-commercial research build, buys a licence for a restricted component, or reinstates dataset licence gating.
  - evidence: The Image-to-3D note lists the non-commercial checkpoints excluded from default builds. Model cards show permissive weights with restricted ancestors: [`schirrmacher/ormbg`](https://huggingface.co/schirrmacher/ormbg) (20260919044248) lists `P3M-10K`, `AIM-500`, and `PPM-100`, whose mattes are CC BY-NC-SA 4.0 ([`ZHKKKe/PPM`](https://github.com/ZHKKKe/PPM), 20251124112016); [`PramaLLC/BEN2`](https://huggingface.co/PramaLLC/BEN2) (20261214133305) lists `DIS5k` and a proprietary set; and [`facebook/sam2.1-hiera-tiny`](https://huggingface.co/facebook/sam2.1-hiera-tiny) (20261015120214) names no training data, but the [SAM 2 paper](https://arxiv.org/abs/2408.00714) (20261126103917) says that SAM 2 is pre-trained on the research-only [`SA-1B`](https://ai.meta.com/datasets/segment-anything/) (20261222191519) and trained further on `SA-V` and an internal set. No source states other data for the 2.1 checkpoints.
  - fallback: Missing, unknown, pending, or conflicting commercial terms fail closed.
- A-096: The provenance manifest names every base checkpoint, teacher, and training dataset behind each distributed weight, with its licence and territory terms.
  - definition: A weight with no base or teacher declares `none` and the basis for it. An omitted field is an error.
  - decision: Recorded under `A-034`; disclosure replaces dataset licence gating.
  - evidence: Of the cards cited under `A-034`, only that of `ormbg` both belongs to a default weight and lists datasets. For `SAM 2.1 tiny` the paper cited there names them, one an internal set without published terms, and the [`TRELLIS` dataset page](https://github.com/microsoft/TRELLIS/blob/193e0502b5cb3eb5997ec457d5340e95d09b158e/DATASET.md) lists those of `TRELLIS v1`.
  - fallback: A weight whose ancestry is not published in full is not distributed.
- A-122: Every Phase 1 neural slot has a deterministic, weight-free component that fills it whenever no candidate weight for the slot is cleared for distribution.
  - definition: The choice is made at build time. The relief slot has no candidate weight, so this component always fills it. At run time the component also replaces a weight that has exhausted memory as `A-107` states, and the user is told. The segmenter is clean-room code with a provenance record like that of `A-060`, since the audited graph-cut library is copyleft (`A-062`). A weight that is cleared but not yet downloaded leads to `A-119` instead, so quality never drops silently.
  - rejected-alternatives: Leaving the slot empty until a weight is cleared (drops a capability); shipping uncleared weights with a warning (breaks `A-014`). For the relief's lights: having the user enter their directions (few users can measure them, and an error of a few degrees tilts the whole relief), or measure them from a polished ball in the photos (equipment that most users lack).
  - reopen-trigger: If every slot has held at least two cleared weights across a full release cycle.
  - evidence: The methods are textbook algorithms named under "Phase 1 Components". `T-011` checks them on rendered fixtures with known answers; their quality on real photos is unmeasured until the `T-008` baseline report. Unknown lights leave a relief open to the bas-relief ambiguity: three or more images of a matt surface, each under a light of its own, fix the surface only up to a family with three parameters ([Belhumeur, Kriegman, and Yuille](https://vision.ucsd.edu/sites/default/files/publications/pdfs/The%20Bas-Relief%20Ambiguity%202_0.pdf), Proposition 3, 20250710162836). Their proof takes the surface's second derivatives to be independent functions, so it does not cover a relief that curves in one direction only: there the images have rank two, and no number or height of lights fixes the shape. [Another method](https://arxiv.org/abs/1809.06933) (20250317190529) asks for six images because it finds the lights before it uses that the surface is continuous. Write the three parameters as a vector `v`. Equally strong lights allow only a `v` for which `x² + y² + (v·l)²` is the same for every light `l = (x, y, z)`. Subtracting one of four such equations from the others leaves three quadratic equations in `v` without linear terms, so at most eight separate solutions: four shapes, each raised or sunk. Lights that share one `z`, such as a level ring, meet the condition for every `v = (0, 0, t)`, however many there are, and leave the relief's height open.
  - fallback: The relief component assumes equally strong lights and tells the user so. A shape fits when the light strengths that it implies differ by no more than `light_spread_max`. The component offers the best shape of each connected range of fitting ones and passes none on until the user has chosen. It refuses a stack that no shape fits, or in which a range holds a shape whose mean angular difference from the best one exceeds `normal_error_max`, and asks for equally strong lights at differing heights. Where the images have rank two or less, it refuses the stack too, but says that a relief which is flat or curves in one direction only cannot be measured in this way under any lights, and asks for another route. As few images as `relief_images_min` can fit a wrong shape exactly under unequal lights, so the notice also advises more.
- A-015: No distribution contains a strong-copyleft component.
  - definition: Strong copyleft means `GPL-1.0`, `GPL-2.0`, `GPL-3.0`, `AGPL-1.0`, and `AGPL-3.0`, in their `-only` and `-or-later` forms, whether bundled, optional, or fetched on demand. In a licence expression, `AND` passes only if every operand passes. `OR` passes if at least one operand passes and the manifest records that operand as elected. `WITH` passes only for an allowlisted licence and exception pair and otherwise takes its base licence's class. The only GPL pairs allowlisted are `GPL-3.0-or-later WITH Bison-exception-2.2` for generated parsers, `GPL-3.0-or-later WITH GCC-exception-3.1` for compiler runtime code, and any GPL version `WITH Linux-syscall-note` for the Linux kernel's user-space headers. None counts as strong copyleft, since each lets the resulting program be distributed under any terms.
  - rejected-alternatives: Isolating strong-copyleft tools in optional workers or on-demand downloads; running them on a server (uploads the user's photographs, and AGPL duties reach network use); licensing the whole application as strong copyleft (binds every commercial user); rejecting every `OR` expression (refuses a permission the licensor grants); accepting any other exception to a strong-copyleft licence (their scope varies and needs legal judgement).
  - rationale: Delivering a client distributes executables, which triggers source duties across combined works.
  - reopen-trigger: Only if the whole application adopts a compatible strong-copyleft licence, a commercial alternative is bought, or a required component exists solely under another exception pair.
  - evidence: The browser kernel audit documents a GPL-2.0 client-side trigger for contour vectorisers, and the Printable note records GPL-3.0 and AGPL-3.0 licences on repair and photogrammetry libraries. Licence texts: [GPL-2.0](https://www.gnu.org/licenses/old-licenses/gpl-2.0.txt) (20261221152820), [GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.txt) (20261221152303), [AGPL-3.0](https://www.gnu.org/licenses/agpl-3.0.txt) (20261219083306), and the [Bison](https://spdx.org/licenses/Bison-exception-2.2.html) (20260730150027), [GCC runtime](https://spdx.org/licenses/GCC-exception-3.1.html) (20261121080351), and [Linux system-call](https://spdx.org/licenses/Linux-syscall-note.html) (20261223122648) exceptions. OCCT's [STEP parser](https://github.com/Open-Cascade-SAS/OCCT/blob/master/src/DataExchange/TKDESTEP/StepFile/step.tab.cxx) carries the first.
  - fallback: Any licence identifier outside the allowlist fails, except an LGPL module that meets `A-016`, a purchased grant recorded under `A-034`, a non-commercial licence inside the separate `A-153` profile, and, on pinned terms that meet `A-034`, a toolchain's runtime code or a vendor library that `A-129` names.
- A-016: Every distributed weak-copyleft component is an external module that the user can replace without rebuilding the core application.
  - definition: Weak copyleft means any LGPL version or `MPL-2.0`. Replaceable means, in a browser, that the user picks a module file, with its loader where it has one, in the application, which from then on loads them behind the pinned wrapper instead of the shipped ones; on a native desktop, swapping the dynamic library in place, with local re-signing where the operating system enforces signatures; and on native mobile, a shipped kit that holds the application's compiled, unsigned bundle and object files and rebuilds, relinks, and re-signs a modified module with the user's own identity and runs it without core source or vendor keys. The headers and start-up objects of the platform's C library, which the operating system supplies at run time, are host-provided: the licence gate passes them whatever their licence, and they need no replaceable module.
  - rejected-alternatives: Linking weak-copyleft kernels statically into the core, even with relinkable object files, or merging them into the primary bundle (cannot be swapped in a running browser distribution or loaded only when needed); omitting weak-copyleft kernels (forfeits exact boundary-representation export, for which the audit found no permissive equivalent).
  - reopen-trigger: If a permissively licensed exact kernel passes the shared conformance fixture of `A-146`, or a commercial grant or relicensing removes the obligations.
  - evidence: [LGPL-2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt) (20261114143951), [LGPL-2.0](https://www.gnu.org/licenses/old-licenses/lgpl-2.0.txt) (20261219151347), [LGPL-3.0](https://www.gnu.org/licenses/lgpl-3.0.txt) (20261215005817), and [MPL-2.0](https://www.mozilla.org/en-US/MPL/2.0/) (20261222232631). Signing: [macOS distribution signing](https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac) (20261017213312), [Windows signing tools](https://learn.microsoft.com/en-us/windows/win32/seccrypto/cryptography-tools) (20261207035653), [iOS provisioning profiles](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles) (20261217022358), and [Play App Signing](https://support.google.com/googleplay/android-developer/answer/9842756) (20261223120646). Whether a relink kit satisfies LGPL-2.1 section 6 on a store-signed platform is a legal question that no source here settles. Browsers: a page can read a [file that the user picks](https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/input/file) (20261220182428) and load it from an [object URL](https://developer.mozilla.org/en-US/docs/Web/API/URL/createObjectURL_static) (20261217145349); that a rebuilt kernel then runs behind the pinned wrapper is unverified until `T-007`. Two permissive candidates were found. [`truck`](https://github.com/ricosjp/truck) (Apache-2.0, 20260814231710) has published crates for modelling, Booleans, and [STEP files](https://crates.io/crates/truck-stepio) (20241115022859), while its [changelog](https://github.com/ricosjp/truck/blob/master/CHANGELOG.md) (20250531214440) lists fillets only as unreleased and no chamfers. Its fork [`monstertruck`](https://crates.io/crates/monstertruck) 0.4.3 (Apache-2.0, 20261013190841) claims fillets, a chamfer profile, and STEP exchange in its [README](https://github.com/virtualritz/monstertruck/blob/467ac2f50bdca4dd75c6f3d220909443d8853d04/README.md). `T-007` ran both on every case of the conformance fixture, with OCCT as the control that passes them all, and neither passes one: both write curved faces as splines or surfaces of revolution where the fixture asks for cylinders, cones, spheres, and tori, and `truck` has no fillet and no chamfer.
  - fallback: A store-signed distribution is not published with a weak-copyleft module until `A-120` holds a legal-review record for it. While no such record exists, or once it is refused, or if an operating system blocks a re-signed swap, that distribution fills the exact-kernel slot with a permissively licensed kernel or one under a commercial licence, keeping exact export, and is published once that kernel passes the shared conformance fixture. A browser distribution in which a picked module cannot take the place of the shipped one fills the slot in the same way. `T-007` proves the slot and tries the permissive candidates; buying a licence is a step that only the user can take.
- A-097: No weak-copyleft module is fetched or loaded by a job that does not use it.
  - rejected-alternatives: Loading the exact kernel with the application (imposes a multi-megabyte download on organic jobs).
  - reopen-trigger: If a permissive exact kernel replaces it.
  - evidence: The exact kernel's browser size is recorded under `A-029`.
- A-098: `MPL-2.0` components are absent from every default build, including as separate external modules.
  - definition: The rule covers code in any language, header-only libraries included, that is compiled or linked into, packaged with, or fetched by a shipped artefact, resolved per target. Build-time tools whose code reaches no shipped artefact are disclosed in the manifest and not banned.
  - rejected-alternatives: Shipping it as a replaceable external module like other weak copyleft (would satisfy `A-016`, but user decision D3 rules it out); banning it in build-only tools too (they reach no user).
  - reopen-trigger: If the user withdraws D3.
  - evidence: The crates.io record for [`uniffi` 0.33.0](https://crates.io/api/v1/crates/uniffi/0.33.0) lists `MPL-2.0`, which is why the mobile bindings do not use it. The bundled native libraries were read on 24 December 2026. [LiteRT's CMake build](https://github.com/google-ai-edge/LiteRT/blob/main/tflite/CMakeLists.txt) (20251030174912) links Eigen, whose [sources](https://gitlab.com/libeigen/eigen/-/blob/48f0b66cb2c41a392f88be7485205f71b97b1a16/Eigen/src/Core/Matrix.h) are `MPL-2.0`. [OCCT's build](https://github.com/Open-Cascade-SAS/OCCT/blob/master/CMakeLists.txt) (20260624090005, read [at this commit](https://github.com/Open-Cascade-SAS/OCCT/blob/bac8398664193b20ae1c9d19f9fa7807b725ce0f/CMakeLists.txt)) has Eigen as an option that is off by default. The file trees of [`elalish/manifold`](https://github.com/elalish/manifold/tree/2800e3b453e4c16b4c28530d8cdaa6451d423369) (`v4.0.0`), [`AngusJohnson/Clipper2`](https://github.com/AngusJohnson/Clipper2/tree/21ebba05db8894f0c7217ad35ea518080f324946) (`Clipper2_2.0.1`), [`taucad/opencascade.js`](https://github.com/taucad/opencascade.js/tree/341fa789f49ce73db76a0209d89ae518cc64a52d) (`v3.1.0`), and [`openvinotoolkit/openvino`](https://github.com/openvinotoolkit/openvino/tree/3dfbf91e308eec0f959a65ecaa3697e2dc8c20e9), read at those commits on 25 December 2026, and OpenVINO's [runtime notices](https://github.com/openvinotoolkit/openvino/blob/master/licensing/runtime-third-party-programs.txt) (20260228064440, read at the same commit), name neither Eigen nor `MPL-2.0`, and the 30 submodules pinned at that OpenVINO commit hold no Eigen source. Resolving the Rust crates pinned here for every target linked only `option-ext` through desktop Tauri (`A-032`).
  - fallback: A dependency that contains such code is built without it, or else replaced, or else withheld from that target, where the fallback of the claim that names the dependency applies.
- A-044: Every distributed third-party component ships with a complete compliance bundle.
  - definition: The bundle holds the component's copyright notices, licence text, and any notice file, packaged with the application or with a weight fetched on demand, and shown in the application's licence list. For a weak-copyleft component it also holds the text of any linking or runtime exception, the corresponding source with pinned commit, patches, and build scripts, and terms that permit modification for the user's own use and reverse engineering for debugging those modifications. The source is packaged with the component or, except on native mobile, downloadable from the place that serves it.
  - rejected-alternatives: Linking to the upstream project for source and licence texts (the link can vanish); a written offer in place of the source (LGPL-2.1 section 4 allows none for the library itself).
  - rationale: Permissive licences too require their notices to be kept.
  - reopen-trigger: For the source and exception texts, if no distribution carries a weak-copyleft module; for the notices, if no distributed licence asks for them.
  - evidence: The browser kernel audit confirms that `replicad-opencascadejs` 1.2.1 ships the LGPL-2.1 text but omits the Open CASCADE exception text, so the bundle must add it from upstream `taucad/opencascade.js` 3.1.0, which ships it. The licence texts are cited under `A-016`.
  - fallback: A component whose bundle is incomplete is not distributed.

### Failure Modes and Recovery Contracts

- A-017: When persistent storage rejects a write for lack of capacity, the job enters a recoverable `storage-exhausted` state that names every rejected artefact, input, or weight.
  - definition: Metadata space for the state record is reserved before each stage launches. The job resumes from the last committed checkpoint at the same tier once capacity returns.
  - rejected-alternatives: Failing the job (the user can free space); evicting older artefacts automatically (destroys user data without consent); reporting every write error as lack of capacity (misleads the user).
  - reopen-trigger: If hosts can guarantee before launch that a job's writes will succeed.
  - evidence: [WHATWG Storage Standard](https://storage.spec.whatwg.org/) (20261221140553) and [MDN storage quotas](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria) (20261220200156) document browser quota rejection. Out-of-space behaviour on native hosts and the usability of reserved metadata space on each backend are unproven until `T-004`.
  - fallback: In this state the system offers the `A-100` reclaim list. If the state record itself cannot be written, relaunch probes capacity and makes a test write before it treats an unfinished marker as memory exhaustion. If either fails, the job enters this state or that of `A-101` at the same tier. A fault that has cleared by then leaves no trace, so this one case costs one memory tier instead of resuming at the same one.
- A-099: A rejected or failed persistent write leaves every previously committed artefact intact.
  - decision: Recorded under `A-018`.
  - evidence: A write goes to a staged item of its own, and the rename and transaction semantics cited under `A-018` leave other items alone. How each backend treats earlier data after a rejected write is unproven until `T-004` injects one at every write step.
  - fallback: An artefact that a backend damages all the same fails its digest when it is read (`A-103`) and follows `A-045`.
- A-100: The reclaim list lets the user delete any stored job, cached weight, or unreferenced blob.
  - definition: A blob is unreferenced when no job manifest names it and no unfinished attempt, printable export, input intake, or bundle import wrote it. An attempt is unfinished while its marker is. Each instance stages unpublished data, and lists the blobs that its printable exports, intakes, and imports have published, in its own area under a lock like that of `A-113`; a printable export, intake, or import is unfinished until it succeeds, fails, or loses that lock, since a killed process cannot clean up. Whatever is then left there counts as unreferenced. Deleting anything that a retained job references needs confirmation, and so does deleting any unreferenced blob while a rejected manifest generation is kept (`A-103`), since only that generation may name it. A job that another live instance owns cannot be deleted until that instance releases it (`A-113`).
  - decision: Recorded under `A-017`.
- A-164: Each item of the reclaim list is shown with its size.
  - definition: A job's size counts every blob that its manifest names. Where other jobs name some of them too, the list also gives the part that deleting the job would free.
  - rejected-alternatives: Counting a shared blob for one of its jobs only (that job would look large and the others would seem to free nothing); showing only what deletion would free (hides why the store is full).
  - reopen-trigger: If jobs stop sharing blobs.
- A-165: Unreferenced blobs are collected automatically when a job ends and when the store opens.
  - definition: Nothing is collected while a rejected manifest generation is kept (`A-103`), since photographs that only it names would look unreferenced. Cached weights are never collected.
  - rejected-alternatives: Leaving every unreferenced blob to the reclaim list (each killed attempt would fill the store until the user acted); collecting on a timer (races with running attempts and adds nothing, since only the end of a job or a dead instance makes blobs unreferenced); collecting cached weights too (they are costly to download again).
  - reopen-trigger: If a collection ever removes a blob that a retained job needs, or its scan of the store delays the opening noticeably.
  - evidence: `T-004` compares the store before and after a collection with what `A-100` calls unreferenced.
- A-101: A persistent-storage write error other than lack of capacity ends in a recoverable `storage-error` state that names the affected item and the error.
  - definition: A refusal to open a stored item that is there counts too, since the item may be intact.
  - decision: Recorded under `A-017`.
  - evidence: Native file calls return distinct error codes for a full device or quota (`ENOSPC`, `EDQUOT`, `ERROR_DISK_FULL`) and for permission and device errors. In browsers only lack of capacity has a name of its own, `QuotaExceededError` ([Indexed Database API](https://www.w3.org/TR/IndexedDB/), [File System Standard](https://fs.spec.whatwg.org/)).
  - fallback: As for `A-017`. An error that the host does not name as lack of capacity counts as this state, with the host's own words.
- A-045: When a stored artefact, input, or weight that a job still needs is missing or unreadable and its manifest is intact, the job enters a recoverable `artefact-evicted` state that names every missing item.
  - definition: A job still needs what its remaining stages, an export or view that the user asks for, or the re-run of a missing item will read. The loss of anything else leaves its state unchanged. Unreadable means that the item opens but its bytes cannot be read or fail `A-103`; they are quarantined and removed from their address first. An item that the host refuses to open follows `A-101`.
  - rejected-alternatives: Failing the job or restarting it from its inputs (both waste the artefacts that survive).
  - reopen-trigger: If every supported host can exempt a job's data from eviction.
  - evidence: [WebKit storage policy](https://webkit.org/blog/14403/updates-to-storage-policy/) (20261210125746) and the quota pages cited under `A-017` document eviction of script-writable storage. Removal of native application caches under storage pressure is an assumption.
  - fallback: Browsers may evict a whole origin at once, which removes the manifest too and cannot be told apart from a first launch. The application then starts with an empty job store and offers job-bundle import and fresh input.
- A-166: Where a host separates purgeable from durable private storage, only cached weights are kept in the purgeable part.
  - rejected-alternatives: Keeping job data in purgeable storage (the host may delete photographs that nothing can restore); keeping weights in durable storage (gigabytes that the host cannot reclaim, although they can be downloaded again).
  - reopen-trigger: If purged weights often stop jobs.
  - evidence: `T-004` clears the application's cache directory.
- A-102: An `artefact-evicted` job resumes, once capacity allows, by re-running or re-requesting every missing item from the earliest affected stage.
  - definition: The job manifest records for each finished stage what it read and what it gave, so the earliest affected stage follows from the missing items. Where a re-run gives another digest than the lost item had, everything derived from that item is produced again too.
  - decision: Recorded under `A-045`.
  - evidence: `T-004` removes items of several stages and follows which stages run again.
- A-018: Every persistent write becomes visible only through one atomic publication step.
  - definition: Persistent writes cover stage artefacts, inputs, cached weights, the job manifest, which holds the attempt markers, and every finished export with its sidecar. Data is staged under an unpublished name, and publication is an atomic rename or a single-transaction manifest swap. An export is delivered to the user's destination only from its committed copy, the sidecar first, each file under a temporary name that is renamed once its digest matches. The job bundle and the diagnostic geometry of `A-108` are assembled for a destination and delivered in the same way, and are not persistent writes.
  - rejected-alternatives: Writing an export straight to the user's destination (a failure part-way leaves a file that looks finished); writing in place with a completion flag (a reader can observe a torn file whose flag survived).
  - reopen-trigger: If a supported storage backend offers neither atomic rename nor transactions.
  - evidence: [MDN IndexedDB](https://developer.mozilla.org/en-US/docs/Web/API/IndexedDB_API) (20261221054017), [MDN `IDBTransaction.durability`](https://developer.mozilla.org/en-US/docs/Web/API/IDBTransaction/durability) (20261202122058), [POSIX `rename`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/rename.html) (20261219223247), and [Windows `MoveFileEx`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexa) (20261222012800). Atomic visibility after power loss is not evidenced for any native file system here.
  - fallback: Writers flush data before publishing and request the strictest durability the backend offers. The last commit may be lost with power, and anything torn is rejected on read by `A-103`. A destination that the application cannot rename or replace atomically, such as a browser download or a mobile document picker, takes a hand-over instead: the application says that the file was handed over, not that it was saved, and offers it again. No source promises that a rename is atomic on Windows, so there the kill tests of `T-004` stand in for that evidence, and a file system on which they expose a torn file is treated as such a destination, and never holds the store.
- A-160: A failed export delivery is reported to the user with its destination and error.
  - definition: A delivery that dies with the application reports nothing, since a delivery keeps no record.
  - decision: Recorded under `A-018`.
- A-161: An export delivery can be repeated from the committed copy without running a stage.
  - decision: Recorded under `A-018`.
- A-104: No persistent write changes the bytes at a committed address.
  - definition: A committed address is a content-addressed blob key, not the manifest head, which is replaced atomically. Writing digest-valid bytes to an address vacated by quarantine or eviction is not an overwrite.
  - decision: Recorded under `A-039`.
- A-105: A persistent write is committed only after its stored bytes match their reference digest.
  - definition: A blob's reference digest is its address, or the per-chunk digests in the manifest. The manifest carries its own embedded digest, which also covers its attempt markers. A weight's reference digests, one per `store_chunk_max` chunk, come from the trust anchor shipped with the application, so no weight is ever held whole to be checked.
  - decision: Recorded under `A-103`.
- A-103: No read of persistent data returns bytes that fail their reference digest.
  - definition: Bytes are checked as they are read, or for a mapped chunk when the reader first opens it. A later change to a mapped file is outside this claim (`A-132`).
  - rejected-alternatives: Checking only at commit (misses later corruption); hashing only the bytes in memory (misses write faults); trusting the storage backend (none promises to detect silent corruption).
  - reopen-trigger: If every supported storage backend authenticates what it returns.
  - fallback: A rejected blob is handled under `A-045`. The previous manifest generation is kept until the next commit succeeds, so a rejected manifest falls back to it; if both fail, the job is reported unreadable and its inputs are requested again. A rejected generation is kept, whatever is committed later, until the user deletes the job (`A-100`).
- A-019: The orchestrator persists an in-flight attempt marker before it launches any heavy stage or exact boundary-representation export.
  - definition: The marker's contents and clearing rules are those of the attempt-outcome table. The last attempted step is updated before each parametric compile step, each image decode, and each feature of an exact export, so a crash or hang leaves it named. The tiers, backend, and component are updated before a continuing attempt goes on with others (`A-020`). When the decoding of an image or a whole compilation is over, the marker returns to the stage's own step kind before other work starts, so a later death or timeout follows rows 10 and 4.
  - rejected-alternatives: Classifying the cause of termination first (hosts do not reliably report why a tab or process ended); retrying once at the same tier (risks repeating the same out-of-memory kill).
  - reopen-trigger: If hosts expose a reliable termination cause, or if deaths unrelated to memory are shown to cause most step-downs.
  - evidence: Heap exhaustion is cited under `A-006`. Marker durability across tab and operating-system kills is unproven until `T-004`, and the benefit of stepping down is assumed.
  - fallback: If the marker cannot be written, the stage does not launch and `A-017` or `A-101` applies.
- A-106: An attempt that runs out of memory or dies, as rows 9 and 10 define, resumes from the last committed checkpoint at a memory tier no higher than the next lower one.
  - definition: This repeats until the stage completes or the minimum tier is reached. The tier is a ceiling: `A-075` chooses a lower one where the measured budget has fallen too. An allocation that a GPU or accelerator refuses is row 9 like any other, not an opaque error of `A-020`.
  - decision: Recorded under `A-019`.
  - evidence: That hosts report a refused allocation, or let the orchestrator or a relaunch see a death, is tested for processes, tabs, and workers in `T-004` and for backends in `T-003`. That a lower tier avoids a repeat is unmeasured.
  - fallback: Where a lower tier does not avoid the repeat, the retries of `A-107` and `A-167` and the halt of `A-108` end the sequence. A death that the host does not report counts as a time-out under `A-111`.
- A-109: An unfinished marker whose step is parametric compilation, image decoding, or exact boundary-representation export leads to that step's own outcome instead of a memory step-down.
  - definition: Rows 11 to 13 give the outcomes.
  - rejected-alternatives: Applying the memory rule to every death (hides compiler and decoder faults behind quality loss).
  - reopen-trigger: If most real inputs that killed such a step succeed when replayed at a lower memory tier.
  - evidence: How often these steps kill their process on real input is unmeasured. `T-004` injects each death.
  - fallback: A death that the marker names as none of these steps follows row 10.
- A-107: A stage that exhausts memory at the minimum tier on any backend but the CPU is retried once on the CPU backend at that tier.
  - definition: Rows 9 and 10 count as exhaustion.
  - rejected-alternatives: Halting at once (host memory may suffice where adapter memory did not); repeated retries (repeat the same failure); discarding the halted job (loses its committed stages).
  - reopen-trigger: If recorded CPU retries rarely succeed, or a host can enlarge a job's memory on request.
  - evidence: The benefit of the retry on real stages is unmeasured.
- A-167: A stage that exhausts memory on the CPU at the minimum tier with a neural weight in use is retried there once without that weight.
  - definition: The retry runs the slot's weight-free component (`A-122`) or, for a promoted custom model, the Phase 1 route that it replaced, with weight-free components only. Rows 9 and 10 count as exhaustion.
  - decision: Recorded under `A-107`.
- A-108: A stage that exhausts memory with no retry left brings its job to a clean halt.
  - definition: No retry is left once those of `A-107` and `A-167` are spent, whether the last of them reported its failure or died. A clean halt keeps the last committed checkpoint and never relaunches itself, also after the application restarts. It reports the estimated peak of the last attempt at the minimum tier in bytes with its derivation, with the backend and component of that attempt. It offers export of completed intermediate geometry, labelled as non-printable diagnostic data and unitless on uncalibrated jobs, and of the job bundle for a host with more memory. The bundle holds the committed manifest and every input and artefact that it names. It holds no weight, but names each one that the job uses.
  - decision: Recorded under `A-107`.
  - evidence: Both exports copy stored chunks one at a time, as a delivery does (`A-082`), so they need no memory that grows with the job. `T-004` measures that buffer.
  - fallback: Where even that buffer cannot be allocated, the halt stands, and both exports are offered again after a restart.
- A-168: An imported job bundle is treated as untrusted input.
  - definition: Its manifest must match the schema and its blobs their digests, each weight that it names must be in the application's own trust anchor, and nothing in it is executed or used as a file path. The import leaves out finished exports and all that the fourth stage committed, so that stage and its gate run again before any export.
  - rejected-alternatives: Trusting a bundle whose digests agree with each other (whoever forged the verdict can compute them); signing bundles (the key would sit on the user's own machine and prove nothing).
  - reopen-trigger: If bundles are only ever exchanged between installations that can authenticate each other.
- A-020: After GPU or neural-accelerator context loss, the stage resumes from its last committed checkpoint on a device re-acquired by a single attempt, or on the CPU backend if that attempt fails or the context is lost again.
  - definition: The single attempt is counted per stage and kept in the job manifest, so a retry of the stage, a new worker, or a relaunch does not renew it; it is renewed once the stage has finished. Context loss is what the interface of the backend reports as such: a lost device in WebGPU and Vulkan, an access revoked or a device removed in Metal, and a destroyed context or a failed device in CUDA. An interface that has no such report, as those of the neural accelerators, has no recoverable loss, and its errors are opaque. An attempt fails also when it has not settled within `heartbeat_timeout`. Before the attempt goes on with another backend or tier, the orchestrator writes both to its marker, so a later death is resolved from the ones in use. A re-acquired device keeps the stage's tiers, and the CPU takes those of `A-073`. Completed tiles or views are reused only if they were durably committed at the same memory tier, quality tier, and precision with valid digest and fencing token.
  - rejected-alternatives: Unlimited re-acquisition (can loop on a faulty driver); immediate CPU fallback (slow after a transient reset).
  - reopen-trigger: If recorded losses show that a second re-acquisition usually succeeds.
  - evidence: The Multi-View note records a browser device-loss bug that skipped remaining depth maps until a fix. It gives no evidence on native accelerators, submission abort, or re-acquisition.
  - fallback: An opaque error (one the backend adapter cannot classify as context loss), a dispatch that the backend cannot abort, or one that does not finish within `heartbeat_timeout` ends the worker and continues on the CPU backend. The worker announces each submission before making it, so the watchdog can tell a hung device from a hung worker: one that hangs outside any submission is timed out under row 4. A host without a terminable boundary retires the affected thread as in `A-021` and runs the CPU fallback outside it.
- A-110: No output of a submission that was in flight at context loss is ever committed.
  - definition: Every device acquisition gets a generation number that is never reused within the attempt. A submission carries the number it was made under, and its output is discarded unless that number is still current. A number stops being current when the loss is reported, whether a new device follows, the acquisition fails, or the stage goes to the CPU.
  - rejected-alternatives: Relying on the fencing token (row 8 continues the same attempt, so its token stays valid); relying on the device to drop lost work (a late completion can still arrive).
  - reopen-trigger: If every backend guarantees that a lost submission never completes.
  - evidence: The [WebGPU specification](https://www.w3.org/TR/webgpu/) (20261222154614) lets the operations of a lost device appear to succeed, so a completion proves nothing by itself. For the other backends, `T-003` injects the loss.
  - fallback: A host may report a lost submission as complete before it reports the loss. Each submission therefore writes, as its last step, a number that no other submission of the attempt uses, and output that is read back with an error or without that number is discarded. A runtime that cannot write it must return the output itself with a success status.
- A-021: On user cancellation or stage timeout, the active worker boundary has ended and its uncommitted buffers, handles, and scratch files are reclaimed before the stage and then its job are marked terminal.
  - definition: The boundary of a printable export is the thread or worker that runs it (`A-111`). A boundary has ended when its exit is observed or, on a host that cannot observe exit, when termination was issued. Reclaimed means that the orchestrator has released its references and handles, and that each scratch file is deleted or, while the host still holds it, quarantined from every attempt until an `A-100` collection can delete it. The memory of an ended boundary counts as released, and if the host is late in returning it, a failed allocation follows row 9. Only the memory that the `A-006` fallback names is deducted. Rows 3 to 6 give the resulting states, and a cancelled export attempt changes neither stage nor job.
  - rejected-alternatives: Marking the job terminal at once and reclaiming later (starves the next job of memory); cooperative cancellation everywhere (a hung kernel never reaches a checkpoint).
  - reopen-trigger: If a host guarantees reclamation without ending the boundary.
  - evidence: [MDN `Worker.terminate()`](https://developer.mozilla.org/en-US/docs/Web/API/Worker/terminate) (20261202035434) states that a worker is stopped at once, and browsers give no exit event. Native exit is observable, and [POSIX](https://pubs.opengroup.org/onlinepubs/9799919799/functions/_exit.html) (20261102172041) and [Windows](https://learn.microsoft.com/en-us/windows/win32/procthread/terminating-a-process) (20261120174755) then close the handles. When browsers do is unknown until `T-004`.
  - fallback: Where a stage, printable export included, runs in a thread that cannot be ended from outside, it checks for cancellation between work units at least every `cancel_interval_max`, and a thread that returns within that time has ended like any other boundary. One that does not is retired: its channel is closed, so its later replies are rejected, also where its attempt goes on elsewhere under row 8 or 14, it takes no further work, and its buffers and scratch files are read by nothing else, count as unreclaimed memory under `A-006`, and are reclaimed when it returns or the process restarts. A helper process whose exit is not observed within `heartbeat_timeout` of its forced termination, as when the kernel holds it in a device call, is retired in the same way. Only for such a thread or process is a terminal state set before its boundary ends.
- A-111: A stage that exceeds its time limit is timed out by a watchdog outside the stage's worker.
  - definition: Every step of a heavy stage reports completed work units, and the stage is limited only by `heartbeat_timeout` of active time without newly completed work, so a slow host that keeps progressing is never stopped. The export stage reports none and has a deadline of active time instead: `brep_timeout` for an exact boundary-representation export and `stage_deadline` for a printable one, which has no disposable boundary (`A-082`) but runs on a thread or worker other than the watchdog's.
  - rejected-alternatives: A timer inside the worker (a hung worker never fires it); a deadline on a stage that is still progressing (takes a capability from slow hosts); work units for export too (an exact kernel reports nothing within a call, and a repeated export repeats no earlier stage); counting suspended time (times out healthy stages on wake).
  - reopen-trigger: If most recorded timeouts end stages that were still progressing.
  - evidence: The watchdog shares no thread with any stage; `T-004` tests blocked ones. Whether every bound library reports progress is unverified.
  - fallback: A library call that reports nothing until it returns is one work unit, so a slow one can time out and be rerun with a longer limit.
- A-169: The user can change every time limit of a stage.
  - definition: The limits are `heartbeat_timeout`, `stage_deadline`, and `brep_timeout`.
  - decision: Recorded under `A-111`.
- A-170: Every stage timeout offers a rerun with a longer limit.
  - decision: Recorded under `A-111`.
- A-112: Time during which the host is suspended or the application is backgrounded does not count towards a stage timeout.
  - definition: Backgrounded means hidden or paused by a browser or mobile host. Native desktop applications use the fallback.
  - decision: Recorded under `A-111`.
  - evidence: [MDN Page Visibility API](https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API) (20261222235545) documents visibility events and timer throttling in background tabs. Background notices on mobile hosts are unverified until `T-004`.
  - fallback: Where suspension cannot be detected, any gap between two watchdog ticks counts as at most one `watchdog_tick`.
- A-035: A reply or commit that carries a superseded, cancelled, or timed-out attempt's fencing token is rejected.
  - definition: Tokens increase strictly per job and are persisted before each attempt starts, including every export attempt. A token is the number of the manifest generation that persists it. The store keeps that number outside the manifest's bytes and never reuses one, so a fall back to an earlier generation (`A-103`) reissues no token.
  - rejected-alternatives: Timestamps (clocks can repeat or go backwards); trusting worker termination alone (replies already queued still arrive); a counter inside the manifest (falling back to an earlier generation would restore an earlier count).
  - reopen-trigger: If a supported host cannot persist the token before launch.
  - evidence: The token is written like any other manifest generation, so the storage interfaces cited under `A-018` apply. `T-001` tests it on the in-memory store and `T-004` on each host's.
  - fallback: If the token cannot be persisted, the attempt does not start and `A-017` or `A-101` applies.
- A-162: Only the orchestrator commits job manifests.
  - definition: Workers hand it the digests of what they stored.
  - rejected-alternatives: Letting each worker commit its own results (every worker would need the token check and the job lock).
  - reopen-trigger: If a host's workers can hold the job lock themselves.
  - evidence: Checked by a source rule that `T-001` proves with an injected violation.
- A-113: At most one orchestrator instance owns a job at a time.
  - definition: Ownership is an exclusive lock that the host releases when the instance ends. Another instance opens the job read-only, cannot delete it, and acts on an unfinished marker only after acquiring the lock.
  - rejected-alternatives: Lease files with expiry times (a suspended owner can wake after its lease expired).
  - reopen-trigger: If a supported host offers no lock that is released on process death.
  - evidence: [MDN Web Locks API](https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API) (20261221131644) gives origin-wide exclusive locks. Release on tab or process death is tested in `T-004`.
  - fallback: Where no such lock exists, a second instance stays read-only until the user confirms that the first has closed.
- A-052: Before it marks a stage `timed-out` or `cancelled`, the orchestrator adopts any digest-valid commit of the stage's complete final output made under the active attempt's token.
  - definition: Such a commit exists once the orchestrator has received the worker's message with the digests of its whole output; blobs whose message is lost with the worker are unreferenced (`A-100`). Adoption and token retirement are one atomic manifest update. A partial commit of tiles or views does not complete a stage.
  - rejected-alternatives: Discarding the commit (repeats finished work); adopting partial commits as well (a stage would pass with regions missing).
  - reopen-trigger: If a supported store cannot make adoption and token retirement one update.
  - evidence: As for `A-018`.
- A-022: The ingestion stage marks every unreadable, unsupported, or over-bound image `rejected` before allocating its pixel buffer.
  - definition: The supported encodings are those of `A-163`. Over-bound means above `image_bytes_max` or `image_pixels_max`, and the pixels are the width times the height that the header states. An image whose header states a width or height of zero, as one encoding allows whose height may follow the pixel data, or whose container and frame state different sizes, counts as unreadable. `A-175` covers corruption that shows only during decoding.
  - rejected-alternatives: Starting to decode and handling the failure (an oversized header can exhaust memory first).
  - reopen-trigger: If a supported encoding stops stating its dimensions in its header.
  - evidence: User photo sets mix corrupt files, unsupported encodings, and oversized images. Each encoding states its dimensions ahead of its pixel data: the frame header of [JPEG](https://www.w3.org/Graphics/JPEG/itu-t81.pdf) (20261208170125, B.2.2, where a height of 0 defers it to a later marker), the `IHDR` chunk of [PNG](https://www.w3.org/TR/png-3/) (20261221075017, 11.2.1), and the frame header and, in an extended file, the canvas of [WebP](https://www.rfc-editor.org/rfc/rfc9649.html) (20261223151931, 2.5 to 2.7).
  - fallback: An encoding whose header can leave them out is refused where it does.
- A-175: An image that proves corrupt during decoding is marked `rejected` with its pixel buffer released.
  - rejected-alternatives: Keeping the part that was decoded (a cut-off photograph looks like an object with a flat side).
  - reopen-trigger: If users often have no other copy of a photograph whose damage lies outside the object.
  - evidence: Compressed data can be damaged behind a sound header, which nothing before decoding shows.
- A-114: No rejected, crashing, or metadata-poor image causes another valid image in its batch to be dropped.
  - rejected-alternatives: Failing the whole batch (loses good photographs to one bad file); retrying every faulting image at a lower tier (a corrupt file faults again).
  - reopen-trigger: If most images rejected by a decoder fault decode when submitted again.
  - evidence: Decoder isolation is unverified until `T-005`.
  - fallback: Each image is decoded in an isolated decoder that is restarted after a fault. Where the host cannot isolate a decoder, it runs in a thread: a fault follows row 14, with a hung thread retired as `A-021` defines, or row 12 if the process dies. An image that finds no memory after another's decoder has faulted, although its own estimate fits the memory budget, is kept, and decoded once the user has restarted the application as asked, since a hung thread or a host slow to release may hold that memory. An image rejected for time or memory can be submitted again under a longer limit or with more memory free.
- A-046: The ingestion stage marks an accepted image that lacks lens or scale metadata `uncalibrated`.
  - definition: Lens metadata gives a focal length convertible to pixels, and scale metadata a metric distance to the subject. `A-049`, not this mark, decides the job's status.
  - rejected-alternatives: Rejecting such images (most shared photographs lack metadata); assuming a default lens (gives false scale).
  - reopen-trigger: If a cleared estimator recovers lens and scale from pixels within `scale_error_max`.
  - evidence: Messaging and social applications routinely strip lens metadata from usable photographs.
- A-047: A batch with no valid image ends in a diagnosed failure that names every submitted input with its own rejection reason.
  - rejected-alternatives: A single generic error (does not tell the user which file to replace).
  - reopen-trigger: If batches grow too large to list.
  - evidence: Continuing without an accepted image would only produce misleading downstream errors.
- A-023: Every failed parametric compilation surfaces a diagnostic that states the failure reason.
  - definition: Failure means an error, crash, or timeout; an empty solid; a volume below `volume_min`; a non-finite coordinate; a failed topological gate; an extent that misses the depth of `A-095`; a representation above `features_max`, at which decoding stops; or a partial solid, in which any declared feature failed, is missing, or had no geometric effect above `volume_min`.
  - rejected-alternatives: Exporting a partial solid with a warning (functional parts would silently miss features).
  - reopen-trigger: If real-photo compilation failure falls below `cad_invalid_max` on every route.
  - evidence: The real-photo invalidity cited under `A-010`, and the audit of [arXiv 2609.34494](https://arxiv.org/abs/2609.34494) (23% even on synthetic input after reinforcement learning).
- A-185: The diagnostic of a failed parametric compilation names the feature and operation at fault or, where none is known, the last attempted step.
  - definition: A feature is at fault when the compiler reports an error on it or the per-feature check of `A-023` flags it. A representation that is refused before its first feature has no attempted step, and its diagnostic says so by naming none.
  - decision: Recorded under `A-023`.
  - evidence: The attempt marker holds the last attempted step (`A-019`), which survives the death of the worker.
- A-115: The parametric stage makes at most `repair_retries_max` grammar-constrained repair retries per compilation before it reports failure.
  - definition: Each retry gives the compiler's error to the component that produced the representation. A component that would only repeat itself, as the tracing of a contour does, is not asked, so its failed representation has no retry.
  - rejected-alternatives: No retry (a single repairable error ends the job); retrying until success (an input that cannot compile never stops).
  - reopen-trigger: If recorded retries show that a further one often succeeds, or that the last allowed one almost never does.
  - evidence: The audit of [arXiv 2609.34494](https://arxiv.org/abs/2609.34494) supports retry loops in principle; the limit is an unvalidated default until real decoder output is measured in `T-009`.
- A-186: The compile report artefact records every attempt of a parametric compilation with its representation, its error, and its result.
  - rejected-alternatives: Keeping only the last attempt (hides that a part needed several, which `A-115` needs in order to be reopened).
  - reopen-trigger: As for `A-115`.
  - evidence: Bookkeeping over artefacts that the stage already holds.
- A-116: The result of a failed parametric compilation is never exported.
  - definition: A part that compiled but fails the topological gate once it is rounded for the chosen format has failed too. In a hybrid job neither the composition nor the organic part is exported in its place.
  - rejected-alternatives: Exporting it marked as a draft (the mark is lost once it is sliced).
  - reopen-trigger: As for `A-023`.
  - evidence: The orchestrator exports only what the fourth stage committed with a passing verdict (`A-012`), and a failed compilation commits nothing.
- A-187: The result of a failed parametric compilation is never repaired as geometry.
  - definition: Repaired means passed to the solidifying repair or the thickened rebuild of `A-042`, before or after rounding, alone or in a hybrid composition.
  - rejected-alternatives: Repairing the failed result as an organic solid (would erase the features that make the part functional).
  - reopen-trigger: If a repair can show that every declared feature survived it.
  - evidence: Solidifying repair rebuilds the surface on a grid (`A-139`), which rounds off every exact feature.
- A-048: After a parametric failure diagnostic, the system offers a handoff to organic reconstruction that preserves views, masks, poses, calibration signals, and calibration status.
  - rejected-alternatives: Starting the organic job afresh (repeats masking and calibration); switching automatically (ruled out by `A-117`).
  - reopen-trigger: If the two routes stop sharing input schemas.
  - evidence: All of these are committed artefacts that both routes read through the same schemas.
- A-117: The system never substitutes an organic mesh for a parametric part without the user's explicit selection.
  - rejected-alternatives: Substituting with a notice (the wrong part may already be printing).
  - reopen-trigger: If an organic result meets the parametric route's dimensional accuracy.
  - evidence: Functional parts need exact dimensions, so a silent organic approximation risks an unusable print.
- A-024: Every weight download that fails or does not match its expected digest is rejected without leaving a byte in the artefact store or any platform network cache.
  - definition: A weight is received in `store_chunk_max` chunks, each checked against its own trust-anchor digest and published only once all have passed. Failure covers protocol errors, connection or transport-security errors, `download_timeout`, `download_stall`, and a media type outside the configured accepted set, including a missing media-type header. A download with no expected digest in the trust anchor shipped with the application is refused.
  - rejected-alternatives: Trusting digests served by the registry (a compromised registry can serve a matching pair); caching first and verifying later (a crash in between leaves unverified bytes in the store).
  - reopen-trigger: If the application adopts signed registry metadata whose key is part of the trust anchor.
  - evidence: [MDN `Request.cache`](https://developer.mozilla.org/en-US/docs/Web/API/Request/cache) (20261216223020) documents that `no-store` neither reads nor updates the browser cache. Native client cache behaviour is unverified until `T-008`.
  - fallback: Where a platform cache cannot be bypassed, downloads use an HTTP client that has no cache.
- A-118: A failed weight download is retried only on the user's action.
  - definition: Failed means every end of a download that `A-024` rejects, a digest mismatch included. The application offers the retry of each queued download by its weight's identifier, and neither the core nor a shell starts one by itself.
  - rejected-alternatives: Automatic retry loops (waste metered connections and hide outages).
  - reopen-trigger: If hosts report reliably that a connection is unmetered.
- A-192: The queue of failed weight downloads survives a relaunch of the application.
  - rejected-alternatives: Keeping the queue in memory (the user would have to find out again which weights are missing).
  - reopen-trigger: If the stored jobs alone name every weight that the user asked for.
  - evidence: The queue is stored in the job store; `T-008` relaunches between a failure and its retry, and injects faults into the queue's writes.
  - fallback: Queue writes follow `A-018`, `A-017`, and `A-101`. A queue that cannot be read (`A-103`) counts as empty, since a job names the weights that it lacks (`A-054`).
- A-053: Without network access, every route whose own weights and inputs are stored locally still completes.
  - definition: A route's own weights are those of every component that a job on it runs, the component of its masking stage included. A slot that a weight-free component fills has none. The code of every route is stored with the application, in a browser during the visit of `A-159`. The exact kernel alone is fetched at its first use there, and `A-147` applies until then.
  - rejected-alternatives: Requiring a connection to start or finish a job (every stage runs locally, so nothing in it needs one).
  - rationale: A design addition, not a user requirement.
  - reopen-trigger: If a stage gains a component that can only run remotely.
  - evidence: Stages read only stored artefacts (`A-039`), so they need no connection once their inputs are present; tested with networking disabled in `T-008`.
  - fallback: A cached weight that is lost while offline follows `A-045`, and any other missing weight `A-119`.
- A-119: A job whose own route lacks a weight ends in a resumable `missing-weights` state.
  - definition: That another route could run makes no difference, since only the user changes a job's route. Resumable means that the job goes on from its last committed checkpoint once the weights are stored. The job manifest names each weight of its route that is stored at dispatch or arrives later. The loss of a named one follows `A-045`, online or offline, and comes first; only an unnamed one is missing.
  - rejected-alternatives: Failing the job (loses its committed stages); substituting another route silently (hides a drop in quality).
  - reopen-trigger: If every weight ships inside the application.
  - evidence: Tested with empty and partly filled weight stores in `T-008`.
- A-054: Whenever required weights are missing or a download is rejected, the application shows the exact identifier of each affected weight.
  - rejected-alternatives: A generic download error (cannot be acted on offline).
  - reopen-trigger: If weights gain a user-facing name that is as exact as the identifier.
  - evidence: Users need identifiers to retry or to provision weights before going offline.

### C4 System Context Diagram (Implementation-Agnostic)

```mermaid
C4Context
    title System Context diagram for Image-to-3D Printable Model System

    Person(maker, "Maker or Designer", "Supplies photos, a scale measurement or printed target, and printer thresholds (A-001, A-011)")
    Person(mlEng, "Model and Kernel Author", "Supplies custom-trained or clean-room stage modules behind versioned contracts (A-007, A-014)")

    System(i2p, "Image-to-3D Printable System", "Generates verified organic or parametric printable solids in browsers and native apps (A-001, A-002, A-005, A-008, A-033)")

    System_Ext(registry, "Model Weight Registry", "Serves licence-cleared weights on demand, verified against shipped digests (A-014, A-024)")
    System_Ext(sensors, "Optional Native Capture Sensors", "Provides optional depth priors, usable for scale only when qualified, and pose-only camera priors (A-038, A-090)")
    System_Ext(slicer, "3D Printer Slicer or CAD Tool", "Consumes gated solids, printability reports, and optional exact CAD exports (A-012, A-013, A-083)")

    Rel(maker, i2p, "Submits photos, mode, and scale; reads report")
    Rel(mlEng, i2p, "Supplies stage modules and provenance manifests")
    Rel(i2p, registry, "Downloads missing weights")
    Rel(sensors, i2p, "Supplies optional priors")
    Rel(i2p, slicer, "Exports solids and reports")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Technology-Specific Realisation

Replacing any choice below leaves the claims above intact.

### Core, Compute, and Storage

- A-025: Orchestration, calibration, geometry, and printability logic is implemented exclusively in one modular Rust workspace.
  - definition: A thin binding satisfies this when it only marshals calls to an existing third-party C or C++ library behind a Rust trait. MIT `replicad` inside the optional `A-029` worker, with its loader and pinned bridge glue, is the only JavaScript geometry exception. Image decoding belongs to the core too (`A-163`). Any other geometry, calibration, printability, or export logic in JavaScript, TypeScript, Swift, or Kotlin breaks the claim.
  - rejected-alternatives: TypeScript or JavaScript core (poor SIMD and GPU access, garbage collection on geometry); Python core (no practical browser runtime); C++ through Emscripten (gives up memory safety on untrusted input and Cargo's licence transparency).
  - reopen-trigger: If a critical geometry or inference dependency cannot be bound or compiled from Rust on both `wasm32` and mobile targets.
  - evidence: WebSfM `v1.0.0` ([arXiv:2612.31255](https://arxiv.org/abs/2612.31255), 20261222154516) and `v1.2.0` ([`fdahle/websfm`](https://github.com/fdahle/websfm), 20261222154540) show Rust photogrammetry compiled to WebAssembly and WebGPU. WebSfM keeps track building, filtering and fusion, georeferencing, and exporters in JavaScript, so it is not precedent for a Rust-only logic boundary; `A-150` covers the port. No mobile build evidence exists yet.
  - fallback: Where a C++ binding fails a target build, a Rust implementation behind the same `A-007` contract replaces it. `manifold-rust` is one candidate whose version, licence, and target builds are unaudited and must pass `T-002` first. The exact kernel has no Rust replacement here and follows the fallback of `A-063`.
- A-163: The same Rust decoders read the accepted image encodings, JPEG, PNG, and WebP, on every target.
  - rejected-alternatives: Each platform's own image decoders (the accepted set and the decoded pixels would differ between targets, against `A-001` and `A-077`); accepting HEIC, which phones commonly write, AVIF, or other encodings (no decoder of them was audited here, and users can convert those files).
  - reopen-trigger: If a decoder of a further encoding passes `T-002` and compiles for every target.
  - evidence: The crates.io records for [`zune-jpeg` 0.5.18](https://crates.io/api/v1/crates/zune-jpeg/0.5.18) (MIT OR Apache-2.0 OR Zlib), [`png` 0.18.1](https://crates.io/api/v1/crates/png/0.18.1), and [`image-webp` 0.2.5](https://crates.io/api/v1/crates/image-webp/0.2.5) (both MIT OR Apache-2.0). On 25 December 2026 a crate that uses all three passed `cargo check` with Rust 1.100.1 for each target of `A-055`. Decoding on each target is untested until `T-005`.
  - fallback: A decoder that fails `T-002` or a target is replaced on every target by another Rust decoder of that encoding that passes both, or else the encoding is withdrawn on every target and refused under `A-022` with advice to convert the file.
- A-055: Core workspace crates compile for `wasm32-unknown-unknown`, `aarch64-apple-ios`, `aarch64-linux-android`, and every host desktop target.
  - definition: The core crates are `core-contracts`, `artefact-store`, `orchestrator`, `ingestion-calibration`, `fiducial`, `solid-engine`, `cad-ir`, and `measured-recon`. Every other crate is an adapter crate. The desktop targets are `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, and `aarch64-apple-darwin`.
  - rejected-alternatives: Platform code inside core crates behind conditional compilation (hides platform leaks until packaging).
  - reopen-trigger: If a core dependency needs a target-specific wrapper that cannot live in an adapter crate.
  - evidence: No Rust source exists yet, so this is a requirement that `T-001` and each later crate-owning task check per target.
  - fallback: Code that fails a target moves to an adapter crate behind its `A-007` contract, or is replaced by a target-neutral Rust implementation.
- A-123: Core workspace crates contain no platform-specific construct.
  - definition: The constructs are browser-only or operating-system-only types, the banned `std` items, target-specific Cargo dependency tables, and `cfg` gates on operating system, `target_arch`, or `target_family`. The banned `std` items are the modules `std::env`, `std::fs`, `std::net`, `std::os`, `std::process`, and `std::thread`, the clocks `std::time::Instant` and `std::time::SystemTime`, the standard streams of `std::io` with the macros that print to them, and `std::path::Path` and `PathBuf`.
  - decision: Recorded under `A-055`.
  - evidence: Checked by `scripts/check_purity.sh`, whose rules are proven by injected violations in `T-001`.
- A-026: Wherever the host's GPU is usable, every compute kernel that no native backend takes runs on it as WGSL through `wgpu` 31.0.1.
  - definition: A GPU is usable when its adapter initialises, grants at least `tile_min`, and loses no context that `A-020` cannot recover. A kernel that is missing, does not compile, or fails validation there falls back under `A-002`, but breaks this claim unless it passes on the software adapter of `linux-ci`. Compute kernels are those behind `ComputeBackend`: every neural operator, and the matching and depth kernels of the dense route. Browser hosts have no native backend, so there all of them run on the GPU. The CPU runs that `A-020`, `A-037`, `A-066`, `A-077`, and `A-107` allow, and the timing and comparison runs of `A-057` and `A-080`, are the only other exceptions.
  - rejected-alternatives: ONNX Runtime Web default operators on every target (no sparse 3D convolution, naive `Conv3d`, patchy `grid_sample`, 32-bit WebAssembly only); direct WebGPU bindings (duplicate the native abstraction that `wgpu` provides); WebGL2 (no general compute shaders or storage buffers); WebNN (uneven browser availability for sparse 3D and custom attention); Burn or Candle unmodified (design judgement, not evaluated: no evidence yet that either has these fused sparse-3D and tiled INT4 kernels).
  - reopen-trigger: If ONNX Runtime Web ships 64-bit WebAssembly plus fused sparse-3D and tiled-attention kernels that run the `T-003` workload at least as fast as these on every browser engine; if Burn or Candle runs those kernels within the parity tolerances; or if the browser compute module exceeds `gpu_bundle_max`.
  - evidence: ONNX Runtime's [list of WebGPU operators](https://github.com/microsoft/onnxruntime/blob/main/js/web/docs/webgpu-operators.md) (20260329150330) states for `Conv` that three-dimensional convolution is not supported and that its performance needs work, gives `GridSample` only for operator sets 16 to 19, and has no sparse convolution. [WGSL](https://www.w3.org/TR/WGSL/) (20261222192957) has the storage buffers, 32-bit integers, and `unpack2x16float` with which the kernels here gather neighbours and decode block weights; that all of them compile and agree with the CPU is tested in `T-003`, `T-008`, and `T-011`. The crates.io record for [`wgpu` 31.0.1](https://crates.io/api/v1/crates/wgpu/31.0.1) gives its MIT OR Apache-2.0 licence; see also its [documentation](https://docs.rs/wgpu/31.0.1/wgpu/). [ONNX Runtime PR 25181](https://github.com/microsoft/onnxruntime/pull/25181) (20261222155209) removed incomplete 64-bit builds. [WebNN implementation status](https://webmachinelearning.github.io/webnn-status/) (20261205214301) shows its browser coverage. Bundle size and mobile browser behaviour are unmeasured until `T-003`.
  - fallback: Where WebAssembly SIMD or shared-memory threads are missing, CPU kernels run scalar and single-threaded. A kernel that WGSL cannot express, or that no adapter runs within tolerance, runs on the CPU backend, and the engine is then not advertised as GPU-accelerated for the component that needs it.
- A-124: The portable backend requests the adapter's own buffer and binding limits when it acquires a device.
  - rejected-alternatives: Assuming the default limits (wastes capable adapters and still fails on lesser ones).
  - reopen-trigger: If the specification guarantees one fixed limit on every adapter.
  - evidence: The [WebGPU specification](https://www.w3.org/TR/webgpu/) (20261222154614) defaults `maxBufferSize` to 256 MiB and `maxStorageBufferBindingSize` to 128 MiB, and [web3dsurvey](https://web3dsurvey.com/webgpu/limits/maxStorageBufferBindingSize) (20261222154704) shows 41% of Android and 82% of iOS reports reaching 1 GiB.
  - fallback: An adapter whose limits fall below `tile_min` is unusable under `A-002`.
- A-173: The portable backend plans every allocation within the granted buffer and binding limits before it dispatches.
  - rejected-alternatives: Requesting the adapter's maximum without planning for less (fails when it grants less).
  - reopen-trigger: If the specification guarantees one fixed limit on every adapter.
  - evidence: Property of the tiling, tested in `T-003` and for later kernels in `T-008` and `T-011` under reduced limits.
- A-125: The portable backend widens FP16 weights to FP32 per tile whenever the adapter lacks `shader-f16`.
  - rejected-alternatives: Widening the whole model at load (doubles its memory); refusing adapters without the feature (drops them to the CPU).
  - reopen-trigger: If every supported adapter offers `shader-f16`.
  - evidence: [web3dsurvey](https://web3dsurvey.com/webgpu/features/shader-f16) (20261222160302) reports about 94% availability.
- A-126: In a mobile browser, every intermediate tensor chunk is smaller than `mobile_chunk_max`.
  - definition: A chunk is one whole allocated buffer that a compute kernel writes, however little of it is bound at once. A mobile browser is one on an iOS, iPadOS, or Android host, detected without relying on a user agent that may request desktop sites. A browser whose host class cannot be determined counts as mobile. The rule holds whether or not `shader-f16` is present. Installed applications plan from the granted limits and from `A-075` or `A-121` instead.
  - rejected-alternatives: Sizing chunks from each adapter's granted binding limit (it says nothing about free memory); one chunk size for every host (slows desktops, and holds installed mobile applications to the browser floor).
  - reopen-trigger: If device records show that a larger chunk fits on every mobile class, or that this one fails on any.
  - evidence: The value is a design choice. A binding limit says nothing about memory, and no device has been measured, so the bound only follows from `inflight_cap`: eight such buffers fill it. Device records that contradict it revise the value.
- A-056: Native builds dispatch every kernel that the selected native backend implements through the shared `ComputeBackend` trait.
  - definition: Each kernel goes to the first enabled backend that registers it: the neural-accelerator path, CUDA, Metal or Vulkan, `wgpu` on the GPU, then the CPU backend. For a kernel or a stage, a backend is not enabled where `A-020`, `A-037`, `A-057`, `A-066`, `A-077`, or `A-080` keeps it off.
  - rejected-alternatives: Running native builds only through `wgpu` (as for `A-128`); separate per-vendor inference paths (break stage replaceability under `A-007`); ordering backends by their measured ratios (each is taken over a different set of kernels, so they do not rank one kernel).
  - rationale: Native backends reach matrix units and neural accelerators, and one contract keeps results comparable. The neural path comes first because it leaves the GPU free, and CUDA precedes Vulkan because it is the vendor's own route to those units (design judgements).
  - reopen-trigger: If `wgpu` on native hosts matches native kernels on the `T-003` workload, or a backend there is slower than one later in the order on the kernels that both register.
  - evidence: The vendor interfaces are documented under `A-128` and `A-129`. `T-003` dispatches through it.
  - fallback: A native backend that is unavailable or fails to initialise counts as not enabled.
- A-127: `ComputeBackend` signatures expose no vendor-specific type.
  - rejected-alternatives: Exposing vendor handles through the trait (ties callers to one backend and breaks `A-007`).
  - reopen-trigger: If a required kernel cannot be expressed without a vendor type.
  - evidence: Checked over all Cargo features by a source rule proven with an injected violation in `T-003`.
- A-128: Every native platform family ships its required native GPU backend.
  - definition: The required backends are Metal with MPS on Apple platforms, CUDA and Vulkan on desktop Linux and Windows, and Vulkan on Android. Vulkan is bound through `ash`. Metal Performance Shaders computes the matrix products of dense 3D convolution, once the backend has unfolded each neighbourhood into a column, and the backend's log names it for each such dispatch. Matrix multiplication and attention run on the GPU's matrix units wherever its interface exposes them: Metal tensor operations on GPUs with neural accelerators (from M5 and A19) and SIMD-group matrices on earlier ones, PTX `mma` instructions, and Vulkan cooperative matrices. The CUDA backend loads only the interface that the user's NVIDIA driver installs, and ships no NVIDIA library. TensorRT is deferred until the CUDA backend misses `override_ratio_max` on the `T-003` workload on a host whose GPU is of the kind that `slurm-gpu` has.
  - rejected-alternatives: `wgpu` alone on native hosts (its access to matrix units is experimental and limited to 8x8 `f32` tiles); bundling NVIDIA runtime libraries (NVIDIA may terminate their licence, so `A-034` rejects them); TensorRT now (another proprietary runtime with no measured need); compiled kernels from the CUDA toolkit (the build would need NVIDIA's compiler, where the text of PTX needs only the user's driver).
  - reopen-trigger: If a required backend misses `override_ratio_max` on every host of its family.
  - evidence: The [`wgpu` 31.0.1 feature list](https://docs.rs/wgpu/31.0.1/wgpu/struct.Features.html), [Apple Metal](https://developer.apple.com/metal/) (20261222091141), [CUDA Toolkit EULA](https://docs.nvidia.com/cuda/eula/index.html) (20261221183010), [`ash`](https://github.com/ash-rs/ash) (`0.38.0+1.3.281`, MIT OR Apache-2.0, 20260629180204), and [Vulkan](https://www.vulkan.org/) (20261221144205). Matrix units: [Metal Shading Language](https://developer.apple.com/metal/Metal-Shading-Language-Specification.pdf) (20261208145012), Apple's [M5 and A19 talk](https://developer.apple.com/videos/play/tech-talks/111432/) (20261207154740), which moves SIMD-group matrix kernels to tensor operations, [`llama.cpp`](https://github.com/ggml-org/llama.cpp/blob/master/ggml/src/ggml-metal/ggml-metal-device.m) (20261023092148), which can also run tensor operations on Metal 4 GPUs before M5, [PTX](https://docs.nvidia.com/cuda/parallel-thread-execution/index.html) (20261214230927), and [`VK_KHR_cooperative_matrix`](https://docs.vulkan.org/refpages/latest/refpages/source/VK_KHR_cooperative_matrix.html) (20260905183900). `T-003` runs all three backends on the matrix units of GPUs from before M5 and of the Hopper and Ada generations; tensor operations have only run on a GPU without neural accelerators.
- A-129: Every native platform family ships one neural-accelerator execution path.
  - definition: The paths are Core ML on Apple platforms, LiteRT delegates on Android, Windows ML on Windows, and OpenVINO on Linux. Core ML belongs to the operating system, and on Windows the path calls the shared Windows ML system package and registers the hardware execution providers already installed there, so all are host-provided under `A-034`; the application names a missing one but never installs it. The package manifest declares the framework package as optional, so installing the application does not require it. Rust reaches its catalogue of providers and its ONNX Runtime through their C interfaces, and that declaration or, on Windows 11, the dynamic-dependency call joins it to the process, so no Microsoft file is bundled. Of the providers in the catalogue only an installed one is made ready, since the same call would download any other. OpenVINO and LiteRT are bundled under Apache-2.0, LiteRT built from source without its CPU kernels, which compile in Eigen (`A-098`), so that it only passes graphs to a vendor library with the interface of its external delegates, and fails where that library leaves an operator over. For either runtime that library comes from the host, or ships with the application once `T-002` has cleared its terms under `A-014` and `A-034`.
  - rejected-alternatives: Deferring neural accelerators outside Apple platforms (the user named them); NNAPI (deprecated in Android 15) and DirectML (in sustained engineering, with new work moved to Windows ML) as the long-term paths; LiteRT from Google Play services (host-provided, but [its guide](https://ai.google.dev/edge/litert/android/play_services), 20260510173436, sends applications that need a neural accelerator to the bundled runtime).
  - reopen-trigger: If a vendor retires one of these runtimes or a licence change makes it undistributable.
  - evidence: [Core ML](https://developer.apple.com/documentation/coreml) (20261216214612), whose [`MLComputePlan`](https://developer.apple.com/documentation/coreml/mlcomputeplan) gives the device that Core ML prefers for each operation of a model, which is what the path reports; the plan is a forecast, so whether it matches the run is checked only by the load that the operating system reports for the Neural Engine, in an `A-120` record; [NNAPI migration guide](https://developer.android.com/ndk/guides/neuralnetworks/migration-guide) (20261221144725); [LiteRT](https://github.com/google-ai-edge/LiteRT) (Apache-2.0, 20261212043434); [DirectML status](https://learn.microsoft.com/en-us/windows/ai/directml/dml) (20261213181138); [Windows ML](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/overview) (20261222055436); [Windows ML deployment modes](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/distributing-your-app) (20261125070456); [OpenVINO](https://github.com/openvinotoolkit/openvino) (Apache-2.0, 20261208121107). `T-003` runs Core ML on a Neural Engine, OpenVINO on a processor, and LiteRT on the x86-64 Android Emulator with a test plug-in. An explicit list of its sources builds for x86-64 and aarch64 Android, and the compiler opens no Eigen file for either. Windows ML has not been run: its graphs and its calls of ONNX Runtime run on Linux with the test tools' own ONNX Runtime, and its calls of Windows only compile. In a process that may use only some processors of several memory nodes, as a cluster's scheduler can arrange, OpenVINO 2026.5.1 writes past the end of its own table while it lists its devices and can end the process; it happens with OpenVINO's Python package alone. Keeping the process to the processors of one node avoids it on some nodes of such a computer and not on others. The [LiteRT accelerator guide](https://ai.google.dev/edge/litert/next/npu) (20260527115642) has each application deliver the vendor's runtime libraries itself, and their terms are unaudited, so no route to a real Android accelerator is evidenced. Windows ML [does not include](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/supported-execution-providers) (20261202220322) its hardware providers, and [`RegisterCertifiedAsync`](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/initialize-execution-providers) (20251002150159) registers the installed ones without a download. The [deployment page](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/distributing-your-app) (20261125070456) calls the runtime of framework-dependent applications shared system-wide, which is why it counts as host-provided under `A-034` once present, and offers it to C++/WinRT but not to plain C or C++. The framework package that the Windows App Runtime 2 installer carries does export the C functions of the provider catalogue and of ONNX Runtime, by the export tables of its libraries, and the [provider guide](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/initialize-execution-providers) (20251002150159) documents those of the catalogue. A manifest can mark a framework dependency as [optional](https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-packagedependency) (20260216220249). [`TryCreatePackageDependency`](https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-trycreatepackagedependency) (20250819235659) needs Windows 11. The licence in the [`Microsoft.Windows.AI.MachineLearning` 2.6.93 package](https://www.nuget.org/packages/Microsoft.Windows.AI.MachineLearning/2.6.93) permits redistribution but grants no right to modify, so a bundled runtime would fail `A-034`.
  - fallback: Where no accelerator hardware is available to test, the path runs on its runtime's CPU device, or for LiteRT on a test plug-in, and stays unadvertised under `A-120`. If the Eigen-free build of LiteRT fails, Android ships without LiteRT, reports its neural path as withheld, and runs those kernels on the Vulkan or CPU backend until a permissively licensed runtime passes the contract tests. Where a host lacks the runtime, a hardware provider, or a usable vendor library, or the accelerator lacks a kernel, the GPU or CPU backend runs instead. The same applies if the shared Windows package cannot be called from Rust, and on older Windows versions to an application installed without a package manifest.
- A-174: A neural-accelerator path runs the kernels that it registers wherever the host exposes such an accelerator and the `A-080` measurement enables the path.
  - rejected-alternatives: Using the path only when the user asks (few would know to); using it without a measurement (some accelerators are slower than the GPU beside them).
  - reopen-trigger: If recorded ratios show that the path loses to the GPU on every host class.
  - evidence: Unmeasured until `T-003`, and on real accelerators outside Apple platforms until an `A-120` record.
  - fallback: The `A-129` fallback, by which the GPU or CPU backend runs instead.
- A-057: The `wgpu` and CPU SIMD backends execute versioned block-wise INT4 and INT8 weights and FP16 weights tile by tile, without widening a whole model.
  - definition: One project format holds all three precisions: a header with the format version, then each tensor in FP16 or in INT4 or INT8 blocks, each block with its scale and its zero point, laid out so that a tile can be read alone. A value is its scale times the difference of its unsigned code and the zero point, so a published asymmetric `uint8` tensor keeps its codes, and a symmetric one is stored with the middle code as zero point. A scale that a file gives for a whole tensor or channel is repeated in each block, so nothing is quantised again.
  - rejected-alternatives: Widening INT4 or INT8 weights to FP32 at load (exceeds mobile memory); an existing container (GGUF blocks follow matrix rows rather than sparse 3D tiles, ONNX ties weights to one runtime's operators, and `safetensors` defines no block-quantised layout; design judgements); supporting INT4 and FP16 only (the default `ormbg` is INT8).
  - reopen-trigger: If per-tile dequantisation falls below `dequant_ratio_min` or breaches the parity tolerances on a mobile adapter class, or an existing container can hold these tiles.
  - evidence: INT4 and INT8 per-tile kernels are unmeasured here. The Browser note reports naive int8 and int4 quality failures in a native-runtime ONNX port of TripoSG, and slower weight-only quantisation of Step1X-3D on a desktop GPU; neither was measured in a browser.
  - fallback: Where the `A-080` measurement finds a backend's INT4 or INT8 kernel below `dequant_ratio_min` on a host, the same model runs there from FP16 weights, widened per tile where needed, at a lower governor tier, or stays quantised if no tier can hold them. A quantised kernel out of tolerance follows `A-072` on the CPU and `A-077` on `wgpu` instead. For a weight published only in a quantised form, the build writes the FP16 form by dequantising it. A tensor published in FP32 is stored in FP16.
- A-130: Every backend rejects a weight file with an incompatible format version before executing it.
  - definition: A version has a major and a minor number. A backend accepts the major version that it was built for, with any minor version up to its own. Every other version, older or newer, is incompatible.
  - rejected-alternatives: Converting old files at load (needs memory for two copies and a converter for each version).
  - reopen-trigger: If a published checkpoint can no longer be re-exported.
  - evidence: The format header carries its version; tested in `T-003`.
- A-027: Browser hosts store artefact data through Origin Private File System synchronous access handles, or as chunked IndexedDB blobs where those handles are unavailable.
  - definition: In both cases the job manifest lives in IndexedDB, and one strict-durability transaction publishes staged data. Unavailable means that the interface is absent, or that creating a handle on a new test file is refused when the store opens. The choice then holds for new writes until the store closes. IndexedDB records which of the two holds each blob, and reads and listings follow that record, through `getFile()` where handles are unavailable. A committed blob whose handle is refused because another reader holds its lock is read through `getFile()` too, which takes none; any other refusal to open a committed blob is an error under `A-101`.
  - rejected-alternatives: `localStorage` or whole in-memory blobs (too small, or exhaust tab memory); chunked IndexedDB on every browser (a read returns a copy of a whole record asynchronously, where a handle fills a worker's buffer from any byte range).
  - reopen-trigger: If a supported browser drops synchronous handles, or IndexedDB quotas prove too small for jobs at the `balanced` tiers.
  - evidence: [MDN `FileSystemSyncAccessHandle`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemSyncAccessHandle) (20261212140229) documents the dedicated-worker and secure-context conditions. The [File System Standard](https://fs.spec.whatwg.org/) (20261218150816) gives each handle an exclusive lock, refuses a second with `NoModificationAllowedError`, and takes no lock in `getFile()`. [ONNX Runtime large models](https://onnxruntime.ai/docs/tutorials/web/large-models.html) (20261222154642) documents the 4 GiB WebAssembly and roughly 2 GiB `ArrayBuffer` limits that force chunking. [MDN `StorageManager.persist()`](https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/persist) (20261220195925) notes that browsers may refuse persistence.
  - fallback: The application requests persistent storage before the first job, tells the user when it is refused, and then relies on `A-045`.
- A-131: Native hosts write artefacts through error-returning file calls into physically preallocated files.
  - rejected-alternatives: Writable memory mapping (a full disk or truncated file kills the process instead of returning an error); extending files as they are written (a multi-gigabyte artefact fails near its end, after its stage has done the work).
  - reopen-trigger: If a supported platform offers mapped writes that report capacity errors, or preallocation costs more time than late failures lose.
  - evidence: [`posix_fallocate`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/posix_fallocate.html) (20260730161535), [Apple `fcntl` preallocation](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html) (20261214213519), and [Windows `SetFileInformationByHandle`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle) ([snapshot](http://web.archive.org/web/20261206120654/learn.microsoft.com/en-us/windows/win32/api/FileAPI/nf-fileapi-setfileinformationbyhandle)).
  - fallback: Where a file system cannot preallocate, writes still return capacity errors and `A-017` applies.
- A-132: Native hosts memory-map only committed artefacts, read-only, in application-private storage.
  - definition: Application-private storage is closed to other applications by the sandbox or, on a desktop, to other users by file permissions. A committed artefact on removable, networked, or user-visible storage, or one whose job this instance does not own, is read through error-returning calls and never mapped.
  - rejected-alternatives: Mapping any file and recovering from the fault (needs process-wide handlers that differ per platform).
  - reopen-trigger: If mapped reads miss `override_ratio_max` against error-returning reads on every native host.
  - evidence: [Linux `mmap`](https://man7.org/linux/man-pages/man2/mmap.2.html) (20261220235223) documents `SIGBUS` beyond the end of a file, and [Windows file views](https://learn.microsoft.com/en-us/windows/win32/memory/reading-and-writing-from-a-file-view) (20260903030141) document `EXCEPTION_IN_PAGE_ERROR` when the backing store fails.
  - fallback: Storage whose class the host does not report counts as unsuitable and is read through error-returning calls. On a desktop, another process of the same user can still truncate or overwrite a mapped file. Truncation ends the process reading it, whose row applies, and the damaged artefact then follows `A-045`. An overwrite after the check can reach the running stage, and is caught when the chunk is next opened.
- A-058: Browser hosts run each heavy stage in a disposable Web Worker that is terminated when the stage exits.
  - rejected-alternatives: One long-lived worker for all stages (retains fragmented heaps).
  - reopen-trigger: If browsers ship a memory-reclaiming worker reset.
  - evidence: The termination semantics are cited under `A-021`. How soon each engine returns the memory is unmeasured.
  - fallback: Memory that an engine returns late is handled as `A-021` states.
- A-133: Native hosts run each heavy stage in a disposable helper process wherever the host sandbox permits one.
  - definition: Desktop hosts and Android permit one, as an ordinary process of the application. Its memory limit on Android is unmeasured, and a helper ended there follows row 10. A helper ends itself when its connection to the orchestrator closes, and holds a file lock of its own for as long as it lives. A relaunched instance takes that lock before it starts any attempt, and first ends a helper that still holds it, so no helper outlives its orchestrator into the next attempt. iOS does not permit one: from version 26 it can launch an application's own extension in a new process, but until a device record (`A-120`) shows that the extension's memory limit holds a heavy stage, every version uses in-process threads under the `A-006` fallback.
  - rejected-alternatives: Requiring helper processes on every host (some mobile sandboxes forbid them); using an iOS extension process without a record (passing its unknown limit would kill it in mid-stage).
  - rationale: Process exit reclaims memory and contains native crashes.
  - reopen-trigger: If every supported host permits helper processes, or a device record shows that an iOS extension holds a heavy stage or the exact kernel.
  - evidence: [Apple `AppExtensionProcess`](https://developer.apple.com/documentation/extensionfoundation/appextensionprocess) (20261104010336), which creates a new process on iOS 26.0 and later, [Apple App Sandbox](https://developer.apple.com/documentation/security/app-sandbox) (20261205143127), [Android services](https://developer.android.com/guide/components/services) (20231202231927), and [Android SELinux](https://source.android.com/docs/security/features/selinux) (20261220215156).
- A-059: Every persistent-data digest is SHA-256.
  - definition: Browser hosts compute it with Web Crypto `SubtleCrypto.digest()` and native hosts with a native implementation, behind one digest trait. The digest of a payload larger than `store_chunk_max`, an exported file included, is that of its `A-134` chunk digests, joined in order as raw 32-byte values, so no host needs streaming input.
  - rejected-alternatives: Non-cryptographic hashes such as xxHash (no collision resistance against hostile downloads); BLAKE3 (no Web Crypto support); SHA-512 (longer keys without need).
  - reopen-trigger: If digest work exceeds `hash_share_max` of the benchmark job's time, or SHA-256 collision resistance is broken.
  - evidence: [MDN `SubtleCrypto.digest()`](https://developer.mozilla.org/en-US/docs/Web/API/SubtleCrypto/digest) (20261221081131) documents SHA-256 support, the secure-context condition, and the lack of streaming input.
- A-134: Every payload larger than `store_chunk_max` is stored in chunks no larger than it, each with its own digest in the manifest.
  - definition: For a cached weight, the manifest is the trust anchor (`A-105`).
  - rejected-alternatives: One digest per payload (`A-059` hashes in one shot, so the whole payload would sit in memory).
  - reopen-trigger: If every host's digest interface accepts streaming input.

### Solid Geometry, Parametric Kernels, and Export

- A-028: Default solid Booleans use release 4.0.0 of `manifold` (Apache-2.0) through adapter crates outside the pure core.
  - definition: Browsers load the 0.57 MiB WebAssembly module of the package `manifold-3d`, and native builds vendor the C++ library.
  - rejected-alternatives: `@jscad/modeling` (pure JavaScript, less robust on complex meshes, and outside Rust under `A-025`); `manifold-rust` (not yet shown to pass the same fixtures, kept as a build fallback).
  - reopen-trigger: If a Rust kernel with no copyleft obligation passes the same fixtures at no larger size.
  - evidence: The browser kernel audit, [`elalish/manifold`](https://github.com/elalish/manifold) (20261222154920), and the [registry record of `manifold-3d` 4.0.0](https://registry.npmjs.org/manifold-3d/4.0.0). Mobile C++ builds are unproven until `T-006`.
  - fallback: If the C++ library fails a target build, that target uses `manifold-rust` once it passes `T-002` and the same fixtures, or a clean-room Rust kernel.
- A-180: The WebAssembly modules of the default solid and offset kernels together stay within `kernel_payload_max`.
  - definition: The size is that of the uncompressed modules of `A-028` and `A-135`, without their loaders.
  - rejected-alternatives: No bound (the first visit on a mobile connection would grow with every kernel release).
  - reopen-trigger: If a kernel release that fixes a defect exceeds the bound.
  - evidence: The browser kernel audit and the packages that `manifests/deps.json` pins.
  - fallback: A kernel that breaks the bound stays at its last release within it.
- A-135: Default 2D offsetting and polygon Booleans use `Clipper2` (`BSL-1.0`) through adapter crates outside the pure core.
  - definition: Browsers load `clipper2z.wasm` (0.20 MiB, excluding its loader) from `clipper2-wasm` 0.4.0. Native builds vendor `Clipper2_2.0.1`, the last release of the original, now archived, repository. The package was built from a commit after that release, [`642390d`](https://github.com/AngusJohnson/Clipper2/tree/642390d0d515cfb645d2ec4d95d218e28be645f4), which still calls itself 2.0.1 and adds 15 commits, so the fixtures decide whether both builds agree.
  - rejected-alternatives: the 2D offsetting inside `manifold-3d` (ties contour work to the Boolean kernel, so neither could be replaced alone under `A-007`); `clipper2-ts` 3.0.1 (geometry outside Rust); `Clipper2` 3.0.0 from the continuation at `PolyClipping/Clipper2` (no browser package of it was audited, and both builds should share one major version); `clipper2-rust` 2.0.4 (`BSL-1.0`, a Rust port of 3.0.0 whose claimed equal output has not been checked here), `i_overlay` 9.5.0, and `cavalier_contours` 0.9.0 (both MIT OR Apache-2.0, with other offset algorithms and no comparison with `Clipper2` here).
  - reopen-trigger: If `clipper2-rust` or another Rust offsetter passes the `T-006` offset fixtures on every target, or a defect in the vendored release cannot be patched locally.
  - evidence: The browser kernel audit, [`Clipper2_2.0.1`](https://github.com/AngusJohnson/Clipper2/releases/tag/Clipper2_2.0.1) (20260807122432), the archived [repository](https://github.com/AngusJohnson/Clipper2) (its latest snapshot predates the archiving), its [continuation](https://github.com/PolyClipping/Clipper2), the crates.io records for [`clipper2-rust`](https://crates.io/crates/clipper2-rust), [`i_overlay`](https://crates.io/crates/i_overlay) (20261127074425), and [`cavalier_contours`](https://crates.io/crates/cavalier_contours) (20260817163131) read on 24 December 2026, and the [`clipper2-wasm` 0.4.0 registry record](https://registry.npmjs.org/clipper2-wasm/0.4.0).
  - fallback: If a target cannot build the C++ library, that target uses `clipper2-rust` once it passes `T-002` and the same fixtures.
- A-060: 2D contour vectorisation uses a clean-room Rust Marching Squares tracer in `crates/cad-ir`.
  - definition: Clean-room means that a committed provenance record names the sources consulted and confirms that none was copyleft code.
  - rejected-alternatives: `esm-potrace-wasm` (GPL-2.0); `imagetracerjs` 1.2.6 (JavaScript only, outside Rust under `A-025`); OpenCV.js `findContours` (Apache-2.0, but a 12.68 MiB payload for contour extraction alone); a clean-room Moore-Neighbour tracer (follows whole pixels, so it loses the partial coverage of the pixels on an edge, which places the contour between them).
  - reopen-trigger: If the tracer fails a contour fixture that `imagetracerjs` passes.
  - evidence: The browser kernel audit records the GPL-2.0 trap and suggests a small custom Marching Squares or Moore-Neighbour tracer as a permissive option.
- A-136: The contour tracer's output for one raster is byte-identical across repeat runs, `wasm32`, and native builds.
  - rejected-alternatives: Floating-point interpolation (may differ in the last bit between instruction sets).
  - reopen-trigger: If fixed-point precision limits a contour fixture.
  - evidence: The tracer works on integer pixel coordinates with fixed-point interpolation, so no instruction-set difference applies; unverified until `T-007`.
- A-061: Printable 3MF and binary STL files are written by Rust code in `crates/solid-engine` using `zip` 9.10.1 and `quick-xml` 0.43.0.
  - rejected-alternatives: `@jscad/3mf-serializer` and `@jscad/stl-serializer` (JavaScript only, outside Rust under `A-025`).
  - reopen-trigger: If either crate gains a disallowed dependency, or a smaller permissive crate passes the same round-trip fixtures.
  - evidence: [3MF specification](https://3mf.io/specification/) (20260114103806), [3MF core](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md) (20261116001140), [binary STL](https://www.loc.gov/preservation/digital/formats/fdd/fdd000505.shtml) (20261116001622), and the crates.io records for [`zip` 9.10.1](https://crates.io/api/v1/crates/zip/9.10.1) and [`quick-xml` 0.43.0](https://crates.io/api/v1/crates/quick-xml/0.43.0). No `wasm32`, iOS, or Android build of either crate has been run.
  - fallback: If either crate fails a target build, a clean-room Rust writer of uncompressed stored-entry 3MF containers and their XML replaces both on every target, as `A-142` requires.
- A-142: Serialising the same mesh yields byte-identical 3MF and STL files across repeat runs and targets.
  - definition: Each file is one stream of bytes written from start to end, whether or not its destination can seek. Archive timestamps, entry order, and number formatting are fixed, and archive entries are stored without compression, so no encoder decides a byte. Geometry computed separately on two targets need only agree within the parity tolerance manifest.
  - rejected-alternatives: Comparing files by parsed content only (gives no stable digest for the sidecar or for comparing targets).
  - reopen-trigger: If a format requires a field that must vary, such as a creation time.
  - evidence: The 3MF core specification cited under `A-061` allows stored entries. Equal bytes on every target are unverified until `T-006`.
  - fallback: If one target's writer gives other bytes, the clean-room writer of `A-061` replaces it on every target.
- A-141: Every solid export carries its `A-040` tags in a sidecar provenance manifest bound to the exported file's digest.
  - definition: The digest is formed as `A-059` states, and the sidecar gives the chunk size. Tags are keyed by facet index in a printable file, and by the position of each face among the faces listed in an exact file.
  - rejected-alternatives: Encoding tags in STL attribute bytes, or as STEP colours or names (readers discard or rewrite them); storing them inside a 3MF file (STL would still need a sidecar, and a slicer that saves the file may drop them).
  - reopen-trigger: If the export formats gain a standard provenance field.
  - evidence: The binary STL page cited under `A-061` shows its fixed record of 50 bytes for each facet. Matching the faces of an exact file after it is read back is unverified until `T-007`.
  - fallback: A face of an exact file that matches no tagged face within `edge_min`, or several with different tags, is tagged `inferred`.
- A-137: Self-intersection detection is an exhaustive clean-room Rust test in `crates/solid-engine`.
  - definition: Every pair of facets whose bounds overlap is tested with exact predicates. Constrained hosts process pairs in smaller batches and never sample.
  - rejected-alternatives: Testing a sample of pairs on constrained hosts (can miss a defect); third-party C++ checkers (`A-062` excludes each audited one by name and reason).
  - reopen-trigger: If a permissively licensed exhaustive test passes the same fixtures in fewer pair tests.
  - evidence: Cost on dense meshes is unmeasured until `T-006`.
  - fallback: A check that cannot finish blocks export under `A-012`.
- A-138: Wall thickness is measured by clean-room Rust ray casting at sample spacings no wider than `wall_spacing_max`.
  - definition: The report states the sample count and spacing. Constrained hosts process samples in smaller batches, never at wider spacing.
  - rejected-alternatives: Thickness from the canonical field alone (cannot resolve walls thinner than its grid); third-party mesh toolkits (`PyMeshLab`, `libigl`, and `MeshLib`, all excluded by `A-062`); wider spacing on constrained hosts (can miss a thin wall).
  - reopen-trigger: If a permissively licensed measure meets `A-181` on the same fixtures with fewer samples, or recorded thin-wall failures pass this one.
  - evidence: The Printable note describes inward ray casting as a design inference.
  - fallback: If sampling cannot finish, the wall-thickness verdict is `incomplete`, never a pass.
- A-181: Every wall-thickness sample is within `wall_error_max` of the thickness that `A-013` defines at its point.
  - rejected-alternatives: Bounding only the reported minimum (one wrong sample could hide a thin wall or invent one).
  - reopen-trigger: If a surface that the exact solid describes, rather than its facets, has to be measured.
  - evidence: A ray meets a flat facet at a point that has a closed form, so only rounding contributes. Unverified until `T-006`.
  - fallback: As for `A-138`.
- A-139: Solidifying repair re-voxelises the input into a closed field by winding number or flood fill, using clean-room Rust code in `crates/solid-engine`.
  - definition: The field becomes a mesh as `A-182` states.
  - rejected-alternatives: The third-party repair tools that `A-062` excludes by name and reason; [`PoissonRecon`](https://github.com/mkazhdan/PoissonRecon) (20260412234052; MIT, but it needs points with consistent normals, which input for repair lacks, and is C++ that would need porting to `wasm32`); [`MeshFixLib`](https://github.com/hololocheck/MeshFixLib) (20261222160005; MIT, but its own description limits it to non-manifold edges, it is C++ that would need porting too, and the Printable note records its quality as not evaluated); the MIT library `sideeffects/WindingNumber` (computes winding numbers only, and its threading and vector code would need porting to `wasm32`).
  - reopen-trigger: As for `A-042`.
  - evidence: The methods are described in the Printable note.
- A-182: Every canonical field becomes a mesh by marching tetrahedra on a grid with a border of samples outside the solid.
  - definition: The border closes a solid that reaches the edge of its field. A tetrahedron has no ambiguous case.
  - rejected-alternatives: Marching cubes (ambiguous faces need extra cases to close); dual methods (can emit non-manifold edges); the level-set extractor of `manifold-3d` (ties extraction to the Boolean kernel, against `A-007`).
  - reopen-trigger: If another method passes the same fixtures with fewer facets at equal deviation.
  - evidence: A tetrahedron's corners are inside or outside in only three ways up to symmetry, and neighbours share whole faces, which is plain geometry.
- A-140: Relief normal maps become closed canonical fields through clean-room Rust, discontinuity-preserving normal integration and closure onto a flat backplane slab in `crates/solid-engine`.
  - definition: Discontinuity-preserving means that, in the integrated height map, the height on each side of a depth step stays within `relief_error_max` right up to the step, after one constant offset per side, since normals do not fix a step's height. The slab's front follows that map within one cell diagonal of its field's grid, so a step may be blurred by that much. The normals are taken as seen from far away, by an orthographic camera, so a photograph taken close to the object adds an error that the bound does not cover. Undercuts, side walls, and the back are not recovered, so the slab and side walls are tagged `inferred`.
  - rejected-alternatives: `BiNI` (GPL-3.0); exporting an open height field (fails `A-012`).
  - reopen-trigger: If a permissive integrator passes the same relief fixtures with lower height error.
  - evidence: The Non-Photogrammetric note states that integration plus backplane closure is required. The clean-room integrator is unverified until `T-006`.
- A-183: A relief solid is shown with a notice that its undercuts, side walls, and back were not recovered.
  - definition: The notice also says that the photographs were taken as if from far away. The fourth stage commits it with the solid.
  - rejected-alternatives: Relying on the tags alone (they mark the invented faces but do not say that shape is missing).
  - reopen-trigger: If a relief component recovers the missing geometry.
- A-062: Default and optional solid and CAD bundles contain none of the excluded tools.
  - definition: Excluded for strong copyleft: `esm-potrace-wasm`, CGAL Alpha Wrapping, `MeshFix`, `PyMeshLab`, `PyMaxflow`, `TetGen` (including an `fTetWild` build without `-DGEOGRAM_WITH_TETGEN=OFF`), `OpenMVS`, and `BiNI`. Excluded under `A-098` as `MPL-2.0`: `libigl` and `fTetWild` itself. Excluded as non-commercial: `ManifoldPlus` and `MeshLib`. Excluded as a Python runtime outside `A-025`: browser `CadQuery` with `cadquery-ocp`, `casadi`, `nlopt`, `numba`, and `trame-vtk`. Excluded as JavaScript geometry outside Rust: `imagetracerjs`, `clipper2-ts`, `@jscad/3mf-serializer`, and `@jscad/stl-serializer`.
  - rejected-alternatives: Running strong-copyleft binaries in isolated workers (forbidden by `A-015`); shipping browser `CadQuery` as a lazily loaded module, as `A-016` would allow (the `A-029` kernel at an estimated tens to over 100 MB).
  - reopen-trigger: If a listed tool is relicensed permissively, a commercial licence is bought, `A-025` admits JavaScript geometry, or a conformance case needs `CadQuery`.
  - evidence: The browser kernel audit, the audit of [arXiv 2412.14042](https://arxiv.org/abs/2412.14042), the Image-to-3D note, the Printable note, and the Non-Photogrammetric note.
- A-029: Browser shells export exact boundary representations and STEP through a lazily loaded Web Worker running `replicad` 1.2.2 (MIT) with the replaceable `replicad-opencascadejs` 1.2.1 module.
  - definition: The kernel is the single-threaded build: 22,942,327 bytes of WebAssembly and a 60,483-byte loader. No `replicad_multi` file is shipped. The loader builds its binding functions with `new Function` from the module's own type names; no text from a representation reaches it. Both files are checked against their pinned digests each time before they are compiled. A copy that fails is removed and fetched once more, and if that one fails too, or a right copy does not load, the module counts as unavailable (`A-147`).
  - rejected-alternatives: `donalffons/opencascade.js` (stale since 2023, 47.97 to 62.81 MiB); `pythonocc-core` (LGPL-3.0 Python, outside `A-025`); multi-threaded OCCT (needs cross-origin isolation that some hosts cannot provide); binding raw `taucad/opencascade.js` (rebuilds helpers that `replicad` offers).
  - reopen-trigger: For the kernel, as for `A-016`. For the wrapper, if `replicad` cannot express a case of the conformance fixture. For the single-threaded build, if that fixture exceeds `brep_timeout` in a target browser, or the browser cannot run the worker.
  - evidence: The browser kernel audit gives the sizes and the Image-to-CAD note the `pythonocc-core` licence. The npm package declares `LGPL-2.1-only`. Swapping the module at run time and loading it in a worker without a DOM are unverified until `T-007`, as are peak memory and cold start on mobile browsers.
  - fallback: Where the worker exceeds a browser's memory or `brep_timeout`, `A-064` applies. A replacement that does not load or lacks an operation that the bridge calls is reported by name, and the shipped module is used until the user picks another.
- A-184: An exact kernel whose bridge contract has another major version than the application's is rejected before it is given an operation.
  - definition: The bridge contract is the messages between `crates/cad-ir` and a kernel, in browsers and natively alike. A rejected kernel counts as unavailable (`A-147`).
  - rejected-alternatives: Trying the kernel and reporting what fails (an operation that a kernel misreads can give a wrong solid without an error).
  - reopen-trigger: If a kernel can state which messages it understands one by one.
  - evidence: The version is the first thing that a kernel states when it is opened.
- A-143: Browser STEP export runs without cross-origin isolation headers.
  - definition: The export works on a server that sends no COOP or COEP header.
  - decision: Recorded under `A-029`.
  - evidence: [MDN `crossOriginIsolated`](https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated) (20261218021739) ties shared memory to isolation. That the single-threaded build avoids it is unverified until `T-007`.
- A-191: Browser STEP export creates no `SharedArrayBuffer`.
  - definition: This holds also where the page is isolated and the engine offers shared memory.
  - decision: Recorded under `A-029`.
  - evidence: The loader of the single-threaded build does not name `SharedArrayBuffer`, while that of `replicad_multi` does. Unverified in a running export until `T-007`.
- A-063: Native desktop and mobile shells export exact boundary representations and STEP through lazily loaded, dynamically linked native OCCT.
  - definition: OCCT is LGPL-2.1 with the Open CASCADE Exception 1.0, and is built with its optional third-party libraries, Eigen among them (`A-098`), turned off.
  - rejected-alternatives: Running the WebAssembly kernel on every native target (translation overhead); static linking (cannot be loaded only when needed or replaced as `A-016` requires); omitting STEP on signed mobile applications (breaks `A-001` and user decision D2).
  - reopen-trigger: As for `A-016`, or if native OCCT cannot be built for a target.
  - evidence: [OCCT licensing](https://dev.opencascade.org/resources/licensing/) (20260726180504). The signing sources are cited under `A-016`. The native build is release 8.0.2 behind a C shim that `crates/occt-adapter` loads at run time, and the suite `occt` of `T-007` records its size, peak memory, and cold start on each host.
  - fallback: A target for which OCCT cannot be built, linked, or bound runs the `A-029` worker inside its system WebView under the same replaceability terms, so STEP export remains. A store-signed build without a legal-review record follows the `A-016` fallback.
- A-144: Native OCCT runs in an isolated helper process wherever the host sandbox permits one.
  - definition: Desktop hosts and Android use a helper process that loads the dynamic library, which users replace as `A-016` defines for each. iOS does not permit one as `A-133` defines it, so OCCT runs there as a dynamic framework in a worker thread, with row 13 covering a crash.
  - decision: Recorded under `A-133`.
  - fallback: Whether the memory limit of a helper on Android holds the kernel is unknown until a device record (`A-120`) shows it. A helper that is ended there for its memory loses its worker, so row 5 applies, `A-064` offers the faceted mesh, and the application goes on. If records show that common parts end so, the target follows the fallback of `A-063`.
  - evidence: The sandbox sources are cited under `A-133`. Store rules restrict downloaded code rather than bundled libraries: [Apple guideline 2.5.2](https://developer.apple.com/app-store/review/guidelines/) (20261221220357) and [Google Play device and network abuse](https://support.google.com/googleplay/android-developer/answer/9888379) (20250618152731).
- A-145: After an OCCT crash that ends the iOS host process, relaunch shows the `A-064` diagnostic and waits for the user's choice.
  - decision: Recorded under `A-109`.
  - evidence: Simulated by an injected host-ending crash in `T-010`; the simulator shares the process model but not device memory limits.
- A-146: The browser and native exact kernels implement one shared Rust boundary-representation trait.
  - rejected-alternatives: Separate browser and native export code (allows feature drift).
  - reopen-trigger: If a kernel capability cannot be expressed in the shared trait.
  - evidence: Both kernels wrap OCCT. The trait asks for sweeps, Booleans, fillets, chamfers, edges, faces, triangles, and STEP files, and [`replicad-opencascadejs` 1.2.1](https://registry.npmjs.org/replicad-opencascadejs/1.2.1) and [OCCT 8.0.2](https://github.com/Open-Cascade-SAS/OCCT/tree/V8_0_2) both declare the classes behind each of these. That their results agree is unverified until `T-007` runs one fixture through both.
  - fallback: An operation that one kernel cannot express leaves the trait, and a part that needs it fails exact export on every target alike (`A-064`).
- A-064: When exact export fails at run time, the application exports a faceted mesh only after the user confirms it.
  - definition: Failure means every end of a started exact export without its file, other than a cancellation: a crash, a timeout, a refused allocation, an error of the kernel in any operation, a solid that does not pass the topological gate, or a file that cannot be written, read back, or described. The faceted export has no STEP file and no analytic surfaces. Declining exports nothing and leaves the job open. After a timeout the prompt also offers a rerun with a longer `brep_timeout`.
  - rejected-alternatives: Falling back silently (hides lost features); failing the job (discards a usable mesh).
  - reopen-trigger: If users accept the faceted export in nearly every recorded case.
  - evidence: The browser kernel audit confirms that `manifold-3d` gives closed meshes without analytic fillets or STEP.
  - fallback: If the mesh compile also fails, the `A-023` diagnostic is shown.
- A-188: The prompt after a failed exact export names the failure and the features that would be lost.
  - definition: The failure is named by the feature whose step reported the error, by the last attempted step in the attempt marker after a crash or timeout, or by the failed predicate for a solid that fails the gate. The features that would be lost are those whose curved surfaces a mesh only approximates.
  - decision: Recorded under `A-064`.
  - evidence: The representation states which of its features are curved, and the attempt marker survives the death of the worker (`A-019`).
- A-147: When the exact worker is unavailable or disabled by the user, the application compiles directly to 3MF or STL without a confirmation prompt.
  - definition: Unavailable means that no copy of the module with the pinned digest is cached or can be fetched, or that it does not load. Every target still ships or offers the worker.
  - rejected-alternatives: Prompting as for a run-time failure (the user has already chosen, or cannot change the outcome); refusing the export (withholds a usable mesh).
  - reopen-trigger: If users report missing that STEP was omitted.
  - evidence: The default mesh compiler needs no network connection.
- A-189: An export that leaves out the STEP file that the user asked for reports the omission with its reason.
  - definition: The reasons are those of `A-147`, and that an organic part has no exact form.
  - rejected-alternatives: Leaving the missing file to speak for itself (the user looks for it in vain).
  - reopen-trigger: As for `A-147`.
  - evidence: The job's record keeps the reason beside the export.
- A-148: The `manifold-3d` compiler realises fillet and chamfer features as faceted approximations within `tess_chord_max` and `tess_angle_max`.
  - definition: Supported are edges between two planes and circular edges between planes, cylinders, and cones round one axis, alone or in a run that turns corners on one common face. An edge between other surfaces, and a corner in which three blended edges meet, are not.
  - rejected-alternatives: Compiling every parametric part through the exact kernel (every such job would load the weak-copyleft module, and none would compile where it is unavailable under `A-147`); dropping fillets and chamfers from mesh export (loses declared features).
  - reopen-trigger: If a permissive exact kernel replaces the `A-029` module, or a fillet fixture cannot be approximated within the tolerances.
  - evidence: Unverified until `T-007`.
  - fallback: A feature that cannot be approximated within tolerance fails compilation under `A-023`.
- A-190: The compile report names every feature whose analytic surfaces the mesh only approximates.
  - definition: These are all fillets, chamfers, and revolutions, and every extrusion whose sketch has an arc or a circle.
  - rejected-alternatives: Reporting only that some surfaces were lost (does not say which measures of the part to trust).
  - reopen-trigger: As for `A-148`.
  - evidence: The representation itself states it.

### Phase 1 Components and Custom Models

Phase 1 uses existing open components and deterministic geometry. Phase 2 and Phase 3 replace two routes with custom models once those models pass their gates. Download sizes are approximate decimal figures.

| Slot | Default component | Alternatives in the same slot | Weight-free component under `A-122` |
| --- | --- | --- | --- |
| Automatic masking | `ormbg` (Apache-2.0, 44 MB int8) | `BiRefNet_lite` (MIT, 114.5 MB fp16), used only when the user selects it or `ormbg` is not shipped | Clean-room graph-cut segmentation with a background model taken from the image border |
| Click-guided masking | `SAM 2.1 tiny` ONNX encoder and decoder (Apache-2.0, 62.0 MB int8) | The 78.0 MB fp16 and 33.7 MB q4f16 variants, chosen by the governor | The same graph cut, seeded by the clicks |
| Dense multi-photo reconstruction | Rust port of `WebSfM` `v1.2.0` (MIT) | None | Already weight-free |
| Single-image organic reconstruction | `TRELLIS v1` (MIT, 2.10 GB) | `TripoSR` (MIT, 485 MB int8) where `TRELLIS v1` is not shipped or the memory budget cannot hold it; `MDT-dist` (Apache-2.0, 1.42 GB) as a reduced-step preset the user may select | Silhouette inflation into a closed field, tagged `inferred` |
| Relief reconstruction | Lambertian photometric stereo with estimated light directions | None | Already weight-free |

- A-030: Phase 1 fills each neural and photogrammetry slot with a component that the Phase 1 component table names for it.
  - definition: Every component in the table, including optional and user-selected ones, carries a commercially usable licence. Its UK and EU status is provisional: a weight ships only once `T-002` clears it and its ancestors under `A-014`, and until then its slot follows `A-122`, as it does when no cleared weight beats the slot's weight-free component in the `T-008` baseline report. Where a slot's default is not shipped but another component that the table names for it, `MDT-dist` aside, is, the best of those in that report that the memory budget can hold takes the default's place. `MDT-dist` replaces the two `TRELLIS v1` flow models to save compute at lower fidelity, so ample memory alone never selects it.
  - rejected-alternatives: Selection: keeping a cleared weight that loses to the weight-free component (a large download for a worse result), or weighing speed and size against quality (the governor already trades those). Matting: `BiRefNet_lite` as the default (over twice the download, and no comparison here shows a better mask), `BEN2` (219 MB) and `U-2-Net` (176 MB) (larger still), and `MODNet` (a portrait model, weak on general objects). Click guidance: no other clean click-guided model was audited. Photogrammetry: `DA3-SMALL` and `DA3-BASE` (weak unposed accuracy, an open dataset query, and a GPL-3.0 evaluation dependency). Single image: `TripoSR` as the default (under a quarter of the download, but the Single-Image note calls it noticeably coarser), multi-view diffusion ports (exceed mobile memory) and `InstantMesh` (non-commercial Zero123++ derivative weights and `nvdiffrast`). Weight-free segmentation: colour thresholding (fails where object and background share a colour). Weight-free single image: a flat extrusion of the silhouette (not a rounded solid) and shape from shading (needs a known light and albedo). Weight-free relief: photometric stereo with a general reflectance model (more unknowns than a few images fix). Relief: `Depth Pro` ([README](https://github.com/apple/ml-depth-pro) (20260624155857) and [model card](https://huggingface.co/apple/DepthPro) (20261222155206) state conflicting licences), and `LINO-UniPS` ([its publisher](https://github.com/houyuanchen111/LINO_UniPS/tree/4ddb4113d0196b853978d2cc72de582611b01ebd) states MIT, but its code includes code of `SDM-UniPS`, whose [licence](https://github.com/satoshi-ikehata/SDM-UniPS-CVPR2023/blob/96e68f353173c2ae85bfe609e4728a19a2f8c92e/LICENSE) forbids commercial use of it and its derivatives, and of `VGGT`, whose [licence](https://github.com/facebookresearch/vggt/blob/a288dd0f14786c93483e45524328726ab7b1b4ce/LICENSE.txt) (20261219133801) can be terminated and restricts fields of use, so it fails `A-034`; a maintainer removed it from the table on 29 December 2026).
  - reopen-trigger: If an open component that passes `T-002` beats an incumbent on that slot's quality metric in the `T-008` baseline report without exceeding its size or memory, if a larger one beats it there on hosts whose memory budget holds it, or if another deterministic method beats a weight-free component there. A removed weight returns when a later baseline shows it ahead, and `LINO-UniPS` can be a candidate again only once all code in it carries commercially usable licences.
  - evidence: The Image-to-3D note, the Browser note, the Multi-View note, and the Non-Photogrammetric note. Component pages: [`TRELLIS`](https://github.com/microsoft/TRELLIS) (20261227070929); [`TRELLIS-webgpu`](https://huggingface.co/needle-tools/TRELLIS-webgpu) (20261222155105); [`MDT-dist`](https://github.com/Zanue/MDT-dist) (20250905144643); [`ormbg-ONNX`](https://huggingface.co/onnx-community/ormbg-ONNX) (20261222160010); [`sam2.1-hiera-tiny-ONNX`](https://huggingface.co/onnx-community/sam2.1-hiera-tiny-ONNX) (20261116143803). The SAM sizes were read on 24 December 2026 from the [Hugging Face file listing](https://huggingface.co/api/models/onnx-community/sam2.1-hiera-tiny-ONNX?blobs=true): vision encoder and prompt decoder with their data files total 67,320,429 plus 10,683,815 bytes for fp16, 53,013,511 plus 8,951,901 for int8, and 28,859,844 plus 4,807,566 for q4f16. The notes record that `MDT-dist` lowers sampling cost and worsens `FD-DINOv2` against its teacher. They give no download size, phone run, or small-object accuracy for `WebSfM`; `T-008` and `T-010` measure these.
  - fallback: A component that cannot run on the GPU of a target runs on the CPU backend under `A-002`, and gives way to the slot's weight-free component under `A-107` if memory still fails.
- A-149: The manifest `manifests/deps.json` pins every Phase 1 component's version, precision, and digest.
  - definition: Only a weight has a precision. A component of source code is pinned by its version, or by its commit where it has no release, and its digest, and the weight-free components are the project's own code, which the commit of the build pins.
  - rejected-alternatives: Pinning by name and version only (a registry can change the file behind a version).
  - reopen-trigger: If every source offers immutable, digest-addressed releases.
  - evidence: `T-002` defines the manifest and `T-008` fills and checks the entries, including `WebSfM` `v1.2.0` and all three `SAM 2.1 tiny` variants.
- A-150: The dense measured route runs its track building, depth filtering and fusion, and export in Rust on every target.
  - definition: Export here is the writing of the fused points and of a mesh as PLY files, by which a run is compared with upstream's. It is not the fifth stage of `A-005`, which alone writes what the user gets, and no other stage reads these files. The solid that the route passes on is not a surface drawn through the points, as upstream's is: it is what the silhouettes allow, less what the fused depths show to be empty, so it is closed, and a place that no photo shows keeps the shape of the silhouettes and is `inferred`. Registration, which `A-066` shares, runs in Rust too.
  - rejected-alternatives: Running upstream `WebSfM` unchanged (its JavaScript stages break `A-025`, and native hosts would need a WebView to run geometry); COLMAP on native hosts only (separate pipelines per target, with GPL and AGPL options in its default build).
  - reopen-trigger: If upstream moves these stages to Rust.
  - evidence: In [`v1.2.0`](https://github.com/fdahle/websfm/tree/8318badec6620c9a6dfe1b800829871d4489b05a) feature detection, matching and its verification, resection, bundle adjustment, and PatchMatch are Rust. JavaScript holds more than the Multi-View note lists: under `src/core/sfm`, the choice of the first pair, the five-point essential matrix, the registration loop, triangulation, and tracks; under `src/core/dense`, the choice of source views, the depth range and pyramid, the depth filter, and fusion; and the PLY writers in `src/core/products/exporters.js`. All of these are ported. Fidelity to upstream is unverified until `T-011`, and accuracy on small tabletop objects until the `T-008` baseline report.
  - fallback: Until the dense stages pass their fixtures, the dense route does not ship on any target, and dense sets follow the small-set rules of `A-066`. Registration is tested apart from them and still ships. If it fails its own fixtures too, only a set with accepted pose priors is carved, and any other is generated from its primary view with the other views reported `unused`.
- A-065: Phase 1 single-view parametric jobs trace the object's 2D contour and extrude it to the user-entered depth of `A-095`.
  - definition: Before tracing, the photo is rectified to the profile's plane, from a scale target lying in it or from the marked corners of a rectangle in it whose side ratio the user enters. That plane is the one of the part's face nearest the camera. A target lying lower, as on the table beside a thick part, would enlarge the part, and one photo cannot show it, so the application asks the user to confirm that the target is level with that face, and without that uses it neither to rectify nor for scale. A side wall that faces the camera, a hole's included, shifts the outline there by the entered depth times the tangent of the angle between the viewing ray and the profile's normal. Once the scale is known, and so before any export, a photo with a shift above `support_depth_max` is refused, and the user is asked for one taken squarely over the part from farther away.
  - rejected-alternatives: Non-commercial or EU-excluded parametric models before Phase 3 ships (break `A-034` or `A-014`).
  - reopen-trigger: If the Phase 3 decoder passes its gate under `A-068`.
  - evidence: The Image-to-CAD note documents contour tracing, `clipper2-wasm`, and `manifold-3d` producing manifold meshes from known contours. No Phase 1 route proposes a revolution, which waits for `A-068`. No commercially usable, UK- and EU-clean multi-view parametric or hybrid model exists in the 115 audited papers. The same note puts a deskew step before tracing; its accuracy here is unmeasured until `T-008`.
  - fallback: Without a target or corners the photo is traced as taken. Then, or where neither lens metadata nor `A-176` gives the focal length that the shift needs, no photo is refused for it, and the user is told that the shape is right only if the view is square-on and shows no side wall.
- A-151: Phase 1 multi-view parametric jobs intersect per-view contour extrusions when calibrated poses or user-assigned orthographic view axes are available.
  - definition: Each contour is extruded as a prism along its view's axis. Poses come from registration or an accepted prior, as in `A-066`. Two directions are parallel, opposite ones included, when their lines meet at less than `view_angle_min`. The views used are the posed ones or, where no two of those have non-parallel directions, the ones with an assigned axis, never both, since a hand-held photo is only roughly along its assigned axis. A posed view's contour is first scaled at the depth of the object's centre. An assigned axis also states which object axis points up in the photo; its contour is scaled to the extent that it shares with another view and centred on the common origin by its extents.
  - rejected-alternatives: Extruding only the primary view when others are posed (ignores evidence the user supplied); fitting primitives to a silhouette hull (gives no sketch to edit under `A-010`).
  - reopen-trigger: If a promoted `A-068` decoder replaces it, or most real multi-view jobs end in the fallback below.
  - evidence: Multi-view contour intersection has no cited feasibility evidence until `T-008` tests it, and prisms ignore perspective.
  - fallback: Without two such views in non-parallel directions, or when the intersection is empty, fails, or in any used view misses the scale and outline checks of the `A-008` fallback, the primary view is extruded as in a single-view job, with the rectification and refusal of `A-065` and the depth of `A-095`, secondary views placed like the primary one, by pose or by axis, are checked in the same way, the others are reported `unused` with the reason, and unverified surfaces are tagged `inferred`. Poses place a view against the part only where the part's own distance is known, from posed directions that are not parallel or from a scale target in the primary view, and only once the depth is to scale, since a guessed distance or depth would contradict a photo that agrees. If that extrusion fails, `A-023` and `A-048` apply.
- A-152: Phase 1 hybrid jobs compose their sub-route solids by `manifold-3d` Booleans that preserve each region's provenance tag.
  - definition: The organic solid is first cut by the parametric part's envelope and then joined to the finished part, so no organic material is left inside the envelope. The envelope is the part compiled without its subtractions and the inner loops of its profiles, but with its intersections. Organic material outside it stays and is judged by `A-093`.
  - rejected-alternatives: Joining in the field representation (rounds the parametric part's edges to the grid); exporting separate bodies (breaks `A-093`).
  - reopen-trigger: If recorded compositions often fail the gate, or a joint model replaces the sub-routes.
  - evidence: Hybrid Boolean composition has no cited feasibility evidence until `T-008` tests it.
  - fallback: A failed composition blocks export and follows `A-023` and `A-048`. A composed solid that fails the topological gate has failed too, and is never re-voxelised (`A-042`), which would round off the part's edges.
- A-066: Until Phase 2 passes its gate, small photo sets use silhouette carving where it is eligible and checked primary-view generation otherwise.
  - definition: Eligibility and checks are those in the `A-008` fallback. Camera poses and reprojection errors come from the registration part of the dense route, without dense reconstruction, when no pose prior passes the `A-038` check. The primary view is chosen among the photos that have a pose, or where none has, among those with an assigned axis, or where none has that either, among all accepted ones. It is the photo with the largest closed silhouette clear of the image border, or with the largest silhouette where none of them has such a one, with ties broken by digest order. The size of a silhouette is its share of the photo's pixels, so that a photo's resolution does not count. A silhouette is closed when it is not empty and no pixel of it lies on the image border. Branch choice and carving are deterministic, and generation uses a pinned seed.
  - rejected-alternatives: Refusing small sets (as for `A-008`); discarding secondary views silently (hides photographs that contradict the result); letting a photo with only an assigned axis compete with posed ones (a generated model cannot be placed in the camera of a view without a pose).
  - reopen-trigger: If the Phase 2 generator passes its gate under `A-031`.
  - evidence: The Multi-View note covers silhouette carving and its limits only. Pinned-seed repeatability of `TripoSR` and `TRELLIS v1` across backends is unmeasured until `T-008`.
  - fallback: A backend whose pinned-seed output leaves the parity tolerance manifest in the `T-008` runs is barred from the primary-view model in every build, which then runs that model on the CPU backend instead.
- A-067: No registry, whether default, optional, or on-demand, contains a territory-restricted checkpoint.
  - definition: A registry lists what a build distributes; a manifest entry that only records an exclusion is not in one. The checkpoints are Hunyuan3D models and ports, FlashVDM, TripoSG, Llama 3.2 Vision, UltraShape 1.0, Spe3DUp, and Pixal3D while its EU flag is unresolved, plus any other checkpoint that fails `A-014`.
  - rejected-alternatives: Opt-in flags or geo-fenced downloads (still distribute the excluded artefact).
  - reopen-trigger: If an upstream clarification removes the restriction and the item then passes `T-002`.
  - evidence: The Image-to-3D note and the audit of [arXiv 2611.34141](https://arxiv.org/abs/2611.34141).
- A-153: Non-commercial checkpoints are distributed only in a separate research build profile that the user explicitly selects.
  - definition: These include RMBG, DUSt3R, MASt3R, CAD-Recode, cadrille weights, and `DA3-LARGE-1.1` while its licence statements conflict. The profile is a separate build with its own manifest and its own list of accepted non-commercial licences, is never published as a default or offered from a default build, and still obeys `A-014` and `A-015`.
  - rejected-alternatives: Listing them as optional downloads in default builds (invites accidental commercial use); banning them outright (see `A-034`).
  - reopen-trigger: If a listed checkpoint is relicensed for commercial use.
  - evidence: The Image-to-3D note and the Multi-View note.
- A-031: A custom compact sparse-view generator replaces the `A-066` route behind the same contracts only after it passes the Phase 2 promotion gate.
  - definition: The gate, whose metrics, splits, and threshold keys are fixed in `configs/eval.json` before training starts, requires a sparse-view held-out split of at least `split_objects_min` objects that shares no object with training, surface error within `field_error_max`, a closed two-manifold rate of at least `field_closed_min`, and lower surface error than the `A-066` route on that split. Every output, a baseline's included, is first aligned with its reference by the rigid motion and uniform scale that fit it best. Surface error is then the mean distance to the other surface over points of both surfaces, averaged over the split. An object without an output has an error of `D` and counts as not closed.
  - rejected-alternatives: Depending permanently on single-view encoders that ignore secondary photos; refining only silhouette carving (no refinement shows a concavity to a silhouette); promoting a checkpoint that does not beat Phase 1 (a download for no gain); training compact tiers without a teacher (clean data alone is scarce).
  - reopen-trigger: If an open, cleared generator within `mobile_weight_max` passes the same gate, if no candidate converges, or if an undistilled candidate matches the distilled one.
  - evidence: The capability gap is described in the Multi-View note. Phase 2 has no named base checkpoint, dataset, or size proxy yet; `T-009` selects them and clears them through `T-002`.
  - fallback: The `A-066` route stays active, including when no base checkpoint, teacher, or dataset can be cleared.
- A-068: A custom real-photo parametric decoder replaces the `A-065` and `A-151` parametric routes behind the same contracts only after it passes the Phase 3 promotion gate.
  - definition: The replacement also serves the parametric part of hybrid jobs, whose composition stays with `A-152`. The gate, fixed in the same way as that of `A-031`, is judged separately on single-view and multi-view held-out splits of real photographs, each with at least `split_objects_min` objects that share none with training. The two splits may use the same objects. On each split, first-decode compilation failures through the default mesh compiler with no repair retries stay within `cad_invalid_max` and do not exceed those of the checkpoint before reinforcement learning, and mean solid overlap reaches `cad_iou_min` and beats both that checkpoint and the Phase 1 route. For all three, an object without a solid, or whose compilation fails under `A-023`, whatever geometry it left, has an overlap of zero, and any other is measured after the alignment of `A-031`. The training data must include real photographs of objects outside the splits.
  - rejected-alternatives: Supervised fine-tuning without execution feedback (never penalises a program that fails to compile); synthetic training data only (the audited gap between renders and real photos, see `A-010`); unconstrained decoding (ruled out by `A-085`); depending permanently on contour extrusion (cannot recover depth or hidden features); training without a teacher (as for `A-031`).
  - reopen-trigger: If an open, cleared, grammar-constrained decoder passes the same gate, if validity plateaus below it, or if no cleared real-photo dataset fills the splits.
  - evidence: The audit of [arXiv 2412.14042](https://arxiv.org/abs/2412.14042) (CAD-Recode with `Qwen2-0.5B`: point-cloud input, no photo evaluation, an estimated 300 to 400 MB at 4 bits, and a 1.4 to 2.4 IoU gap to the 1.5B model that is a model-size ablation, not a quantisation result); the audit of [arXiv 2609.34494](https://arxiv.org/abs/2609.34494) (ConCAD with Apache-2.0 `Qwen3-VL-2B-Instruct` and `ADSKAILab/Zero-To-CAD` data, 23% invalidity on synthetic input after reinforcement learning, no real photos); the audit of [arXiv 2410.03417](https://arxiv.org/abs/2410.03417) (compact wireframe transformer); the audit of [arXiv 2608.30617](https://arxiv.org/abs/2608.30617) (OpenRealCAD: 392 printed parts photographed from four views, Apache-2.0 metadata). Zero-to-CAD programs also use lofts, sweeps, shells, and patterns that `A-010` excludes ([arXiv:2604.24479v1](https://arxiv.org/html/2604.24479v1), 20260517180258).
  - fallback: The Phase 1 parametric routes stay active. No photo collection is assumed: without cleared real photographs enough for the splits and for training, the decoder is not promoted.
- A-069: Every custom mobile checkpoint is smaller than `mobile_weight_max`.
  - rejected-alternatives: A 300 to 500 MB cap (design judgement, not benchmarked: a larger download and peak on constrained hosts, although the smaller sized proxy would fit it).
  - reopen-trigger: If no candidate below the cap passes the other gates.
  - evidence: Both sized parametric proxies cited under `A-068` exceed the cap (an estimated 300 to 400 MB and 1.2 to 1.5 GB at 4 bits), the third publishes no size, and the sparse-view tier has no proxy. The target is unsubstantiated until `T-009` measures a candidate.
  - fallback: The Phase 1 routes stay active on mobile when no candidate passes.
- A-154: Every custom mobile checkpoint uses the `A-057` block-wise INT4 format.
  - definition: Every weight tensor that a matrix multiplication or convolution reads is INT4; the others may be INT8 or FP16.
  - rejected-alternatives: INT8 or FP16 mobile weights (larger download and memory).
  - reopen-trigger: As for `A-069`.
  - evidence: As for `A-057` and `A-069`.
- A-155: Every custom mobile checkpoint runs with a measured peak allocation within `inflight_cap`.
  - definition: The peak is taken with the whole checkpoint resident, both tiers `balanced`, and the largest input of the held-out splits, with weight streaming and the refusal of `A-121` turned off. A candidate above the cap is not promoted; it does not fail the training task.
  - rejected-alternatives: Judging by file size alone (activations can exceed the weights); streaming blocks from storage to fit a larger checkpoint (slows every step on phones).
  - reopen-trigger: If device records raise `inflight_cap`.
  - evidence: Unmeasured until `T-009`, whose emulated hosts report allocator peaks but not real device ceilings.
- A-156: Every custom mobile checkpoint loses at most `mobile_loss_max` on each gate metric against its FP16 parent.
  - definition: Loss is how much worse the checkpoint's value is, divided by the parent's value. A rate is taken as its share of successes, so compilation counts the decodes that compile. One configuration, fixed in `configs/eval.json`, decides: both tiers `balanced`, with the same seeds, sampling steps, and grid for both, on the CUDA backend of the deployed runtime.
  - rejected-alternatives: No bound beyond the promotion gate (a checkpoint could pass it while hiding a faulty quantisation); requiring no loss at all (four-bit weights cannot promise that).
  - reopen-trigger: If no candidate within the bound fits `mobile_weight_max`, or printed parts show that a smaller loss is visible.
  - evidence: Unmeasured until `T-009`.
- A-070: Every custom desktop or native tier beats the corresponding mobile tier on every comparison metric fixed for it before training.
  - definition: The metric is surface error on the sparse-view split for `A-031`, and compilation validity and solid overlap on the single-view and multi-view splits separately for `A-068`. Splits are never pooled. Where the mobile tier has no compilation failure on a split, validity there is beaten by also having none.
  - rejected-alternatives: Shipping a larger tier that does not measurably improve on mobile (a longer download for no gain).
  - reopen-trigger: If one checkpoint meets every tier's gates.
  - evidence: The proxies cited under `A-068` cover parametric decoding only. No source shows a larger sparse-view tier beating a compact one.
  - fallback: Desktop and native hosts run the promoted mobile checkpoint, or the Phase 1 routes when none is promoted.
- A-157: No custom tier contains a vision encoder of `encoder_params_max` parameters or more.
  - rejected-alternatives: Retraining encoders of that size (too large for browsers and compact local installs).
  - reopen-trigger: If such an encoder fits the measured desktop memory budget, or every smaller encoder fails the desktop gates.
  - evidence: The Image-to-3D note lists the 26.86 GB encoder that RealCAD needs, about 6.7 billion parameters of four bytes.
- A-158: Printed scale targets are detected by a clean-room Rust detector in `crates/fiducial` that accepts `ArUco` dictionary `DICT_6X6_250` and `AprilTag` family `tag36h11`.
  - definition: A detection gives the corners within `corner_error_max`, in coordinates that put the centre of the first pixel at (0.5, 0.5); corners from a reference detector that counts otherwise are converted first.
  - rejected-alternatives: Binding OpenCV (a multi-megabyte dependency for one detector) or the AprilTag C library (a further cross-compilation risk) as the shipped detector; QR codes (poor sub-pixel corners at oblique angles); plain checkerboards (large print area, ambiguous when cropped); `ChArUco` boards only (too large for small parts); smaller codes such as `DICT_4X4_50` or `tag16h5` (their codes differ in fewer bits, so clutter passes for a marker more often); `tagStandard41h12` and other layouts with cells outside the border (no OpenCV detector to compare with). The two chosen have 36 cells and differ in at least 11 of them, both reference detectors read `tag36h11`, and printed sheets of both are common.
  - reopen-trigger: If users often hold targets of another family, or if the detector misses the `A-089` bar or reports a false positive on the negative fixtures while the reference detectors do not.
  - evidence: [OpenCV ArUco](https://docs.opencv.org/4.x/d5/dae/tutorial_aruco_detection.html) (20260208114436), whose [dictionaries](https://github.com/opencv/opencv/blob/5.1.0/modules/objdetect/src/aruco/predefined_dictionaries.hpp) fall under the Apache-2.0 [licence of the repository](https://github.com/opencv/opencv/blob/5.1.0/LICENSE), and [`AprilRobotics/apriltag`](https://github.com/AprilRobotics/apriltag) (BSD-2-Clause, 20261118132926). Both serve as reference detectors in `T-005` tests, the second for `tag36h11` alone.
  - fallback: If the clean-room detector fails its fixtures, the AprilTag C library is bound in an adapter crate behind the same contract, at commit [`8948f95`](https://github.com/AprilRobotics/apriltag/tree/8948f956fe271014948eeb87f7f9bbc25646fd0a/aruco) or later, since no release up to 3.4.5 holds `DICT_6X6_250`.
- A-176: The calibration solver recovers the focal length of an image without lens metadata from one detected scale target within `focal_error_max`.
  - definition: It assumes square pixels, a centred principal point, and negligible lens distortion. A view is unfit, and gives no focal length, if moving the corners by `corner_error_max` could change the result by more than `focal_error_max`, or if an edge of the target, which is straight, bows by more than `corner_error_max`, which shows distortion.
  - rejected-alternatives: Assuming a default lens (gives false scale, as under `A-046`); solving for distortion too (four corners leave nothing to solve it from); asking for several views of a calibration board (the user has one target).
  - reopen-trigger: If many phone photographs of a target prove unfit through their distortion.
  - evidence: By plane geometry a tilted view of a known square fixes the focal length and a frontal one does not. `T-005` measures the accuracy.
  - fallback: A view unfit to give the focal length is reported, and, except for an `A-065` job, the user is asked for an oblique one in which the target is larger.

### Host Applications

- A-032: Thin host applications wrap the compiled Rust core: a TypeScript Progressive Web App in browsers, Tauri v2 2.13.1 on desktops, `swift-bridge` 0.1.59 bindings on iOS, and `diplomat` 0.18.1 or thin JNI bindings on Android.
  - definition: Shells hold only user interface, file pickers, storage adapters, sensor bridges, and accelerator hooks that contain no kernel code. The Tauri build pins a patched `dirs-sys` that removes `option-ext`.
  - rejected-alternatives: Separate native rewrites (multiply maintenance); `uniffi` 0.33.0 (`MPL-2.0`, ruled out by user decision D3); [Electron](https://www.electronjs.org/docs/latest/tutorial/process-model) (20261212130245) (ships a browser engine in every install); [`egui`](https://github.com/emilk/egui) (20261222052143) and [`slint`](https://github.com/slint-ui/slint) (20261222013834) (weaker mobile pickers and accessibility; design judgement); Tauri on mobile (adds a WebView bridge over camera and depth interfaces); a server-assisted or non-installable web application (loses offline use).
  - reopen-trigger: If a system WebView or browser cannot host the interface, workers, or storage that this design needs; if mobile binding overhead on the benchmark job exceeds `binding_copy_max` or `binding_delay_max`; or if a shell dependency cannot be kept within `A-098`.
  - evidence: [Tauri v2](https://v2.tauri.app/) (20261220155635), [Progressive Web Apps](https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps) (20261220225416), [Diplomat](https://rust-diplomat.github.io/diplomat/) (20261207191936), and [`swift-bridge`](https://github.com/chinedufn/swift-bridge). Resolving Tauri 2.13.1 with Cargo on 24 December 2026 for macOS, Windows, and Linux showed one `MPL-2.0` crate linked into the application, `option-ext` 0.2.0, reached through `dirs` 7.0.0 and `dirs-sys` 0.5.0. The `MPL-2.0` crates `cssparser`, `cssparser-macros`, `selectors`, and `dtoa-short` are reached only through the build-time macro crate `tauri-codegen` and are disclosed under `A-098`. No shell has been prototyped.
  - fallback: If an `MPL-2.0` crate cannot be removed from a shipped desktop graph, that desktop shell binds the system WebView directly from an adapter crate. The Progressive Web App serves every platform while a native shell is unverified.
- A-159: After one complete online visit, the installed browser application starts offline for as long as its service worker and caches are retained.
  - definition: The visit is made in the installed application itself, and is complete once every file that the application stores is stored, which it shows.
  - rejected-alternatives: Loading the application from the network on each start (makes `A-053` useless in a browser).
  - rationale: A design addition, not a user requirement.
  - reopen-trigger: If browsers stop offering service workers to installed applications.
  - evidence: [MDN Service Worker API](https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API) (20261221152933). An installed Safari application [receives the site's cookies and no other storage](https://webkit.org/blog/14445/webkit-features-in-safari-17-0/) (20261215173232). Eviction behaviour on each browser is untested until `T-010`.
  - fallback: After a loss that spares the job store, the next online visit explains what was lost, provisions the application and chosen weights again, and restores offline start. The loss of the whole origin looks like a first launch, so `A-045` applies: the application provisions itself again and offers job-bundle import. The application recommends a native install where eviction recurs.

### C4 Container Diagram (Technology-Specific Realisation)

```mermaid
C4Container
    title Container diagram for Image-to-3D Printable Model System

    Person(maker, "Maker or Designer", "Provides 1+ photos, measurements, or fiducial targets")

    System_Boundary(i2p, "Image-to-3D Printable System") {
        Container(webShell, "Browser PWA Shell", "TypeScript / PWA", "Desktop and mobile UI, file input, and preview canvas (A-001, A-032, A-159)")
        Container(nativeShell, "Native Host Shell", "Tauri v2 / Swift (swift-bridge) / Kotlin (diplomat or JNI)", "Thin shell exposing sensors, files, and accelerators (A-004, A-032, A-038, A-098)")
        Container(orchestrator, "Stage Orchestrator and Core", "Rust (wasm32 / native libraries)", "Dispatcher, governor, calibration, recovery state machine, watchdog, and sole manifest writer (A-003, A-008, A-011, A-019, A-021, A-025, A-033, A-035, A-039, A-052, A-111, A-113)")
        Container(stageWorker, "Disposable Stage Workers", "Web Workers / helper processes / threads where the sandbox forbids processes", "Isolated boundary ended after each heavy stage (A-006, A-058, A-133)")
        Container(computeLayer, "Compute Backends", "wgpu and WGSL / CPU SIMD / Metal, CUDA, Vulkan / Core ML, LiteRT, Windows ML, OpenVINO", "Portable GPU floor, tiled kernels, CPU fallback, and native overrides (A-002, A-020, A-026, A-037, A-056, A-057, A-128, A-129)")
        Container(solidEngine, "Default Solid and Mesh Engine", "Rust geometry and serialisers, manifold-3d, Clipper2", "Field extraction, repair, topological gate, printability report, and 3MF/STL export (A-009, A-012, A-013, A-028, A-042, A-061, A-135, A-139, A-141)")
        Container(cadWorker, "Optional Exact CAD Worker", "replicad with replicad-opencascadejs / native OCCT (LGPL-2.1 plus Open CASCADE Exception 1.0)", "Lazily loaded, replaceable worker for analytic fillets and STEP (A-016, A-029, A-044, A-063, A-064, A-144, A-146)")
        ContainerDb(store, "Local Artefact and Weight Store", "OPFS and IndexedDB / preallocated files with read-only mapping", "Chunked SHA-256 blobs, job manifests, and cached weights (A-018, A-027, A-059, A-100, A-103, A-131, A-132, A-134)")
    }

    System_Ext(registry, "Model Weight Registry", "HTTPS static artefact CDN", "Hosts licence-cleared weights and provenance manifests (A-014, A-030, A-067, A-096)")
    System_Ext(sensors, "Native Depth / Pose APIs", "ARKit / ARCore / OS Camera", "Optional depth and pose-only camera priors on native hosts (A-038, A-090)")

    Rel(maker, webShell, "Interacts via browser tab", "HTTPS / DOM")
    Rel(maker, nativeShell, "Interacts via installed app", "Native UI")
    Rel(webShell, orchestrator, "Dispatches job commands and reads status", "wasm-bindgen / postMessage")
    Rel(nativeShell, orchestrator, "Dispatches job commands and passes sensor priors", "swift-bridge / diplomat / JNI / IPC")
    Rel(sensors, nativeShell, "Supplies optional priors", "OS SDK")
    Rel(orchestrator, stageWorker, "Spawns, heartbeats, and terminates per heavy stage", "postMessage / channels")
    Rel(stageWorker, computeLayer, "Submits tiled neural and photogrammetry kernels", "ComputeBackend trait")
    Rel(stageWorker, solidEngine, "Runs stage 4 geometry", "WASM / Rust FFI")
    Rel(orchestrator, solidEngine, "Writes 3MF/STL within a bounded buffer (A-082)", "WASM / Rust FFI")
    Rel(orchestrator, cadWorker, "Invokes lazily only for B-rep or STEP export", "Isolated Worker / dynamic lib")
    Rel(stageWorker, store, "Reads inputs and writes content-addressed blobs", "OPFS or IndexedDB / file calls and read-only mapping")
    Rel(orchestrator, store, "Checks fencing tokens and atomically commits manifests", "Manifest swap / rename")
    Rel(orchestrator, registry, "Fetches missing weights", "HTTPS")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Assumptions and Open Evidence Gaps

- **Nothing has been benchmarked:** Latency, memory, and bundle figures are published ones. No physical iOS or Android device is available, so mobile memory ceilings, `inflight_cap`, driver behaviour, accelerators and mobile timings, live capture sessions, and depth-sensor accuracy stay `unverified` under `A-120`.
- **Territory status of Phase 1 weights:** No source here audits the territory terms of the datasets behind them, so each is withheld until `T-002` clears it, and its slot uses the weight-free component of `A-122`, whose quality on real photos is unmeasured.
- **Training-dataset provenance (user decision D1):** The restricted ancestors listed under `A-034`, and a non-binding December 2026 commercial-use note on `BiRefNet`, are allowed and disclosed (`A-096`).
- **Weak copyleft on signed platforms (user decision D2):** No reviewer is available to clear a relink kit for a store-signed iOS application, neither permissive kernel that `T-007` tried passes the conformance fixture, and no commercial licence has been bought. That application stays unpublished until one of these changes (`A-016`); iOS users have the browser application meanwhile.
- **Start-up code of Visual C++ (user decision D4):** Microsoft's linker puts it into every Windows library, and Rust's Windows target links the same code. The [terms of Visual Studio](https://visualstudio.microsoft.com/vs2026-ga-pro-enterprise/), pinned in the manifest, let the applications that hold it be distributed, but never call that right irrevocable, and Microsoft may end them on grounds of trade law. The risk is accepted for this code alone (`A-034`).
- **ARCore (user decision D5):** The Android sensor bridge uses `com.google.ar:core`, whose [additional terms](https://developers.google.com/ar/develop/terms) and the [Google APIs terms](https://developers.google.com/terms) Google may end at any time, and which grant no right to modify it. The risk is accepted for this library alone (`A-034`), on condition that the application states what the terms require it to tell its users and uses neither Cloud Anchors nor the Geospatial API. It takes effect with the maintainer's signed approval of its record.
- **Android neural accelerators:** An Eigen-free LiteRT build (user decision D3) has run on the emulator with a test plug-in only, and the vendor libraries that it needs are uncleared, so Android may ship without a working neural-accelerator path (`A-129`).
- **Builds without evidence:** Native OCCT on iOS and Windows until the suite `occt` of `T-007` has run there; `manifold` and `Clipper2` on iOS and Android until `T-006`; Tauri v2, `swift-bridge`, `diplomat`, and service-worker eviction until `T-010`.
- **Dense route port:** Its size and accuracy are unknown (`A-150`).
- **Custom models:** No sized proxy meets the mobile size target (`A-069`), and Phase 2 has no base checkpoint, dataset, or proxy. OpenRealCAD, the only audited real-photo parametric dataset with permissive metadata, must still pass `T-002`.
- **Thresholds:** Every value marked `default` is a design judgement that a measurement may change.
