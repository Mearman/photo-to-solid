# Image-to-3D Printable Model System Architecture

## Purpose and Scope

This document specifies a modular system that turns one or more photographs of an object into a solid, 3D-printable model (organic meshes, parametric mechanical parts, or both) in desktop browsers, mobile browsers, and native installed applications.

Normative requirements are uniquely identified, falsifiable claims of the form `A-NNN`, each stating one assertion. Claims under the heading "Implementation-Agnostic Architecture" name no programming language, library, operating system, browser API, file-format brand, model product, or cloud vendor in the claim sentence, its decision record, or its fallback; `evidence:` items may. Claims under the heading "Technology-Specific Realisation" name the chosen technologies. `PLAN.md` pins this file's SHA-256 digest and traces every claim to a task that verifies it.

Conventions used throughout:

- Indented items below a claim qualify it. `definition:` fixes the meaning of its terms, `evidence:` supports its feasibility, `fallback:` states the conservative behaviour where that support is missing, and `decision:` names the claim whose rejected alternatives, reasons, and reopen trigger it shares.
- Names in backticks such as `scale_error_max` are keys of the table under "Thresholds and Tolerances", which is the only place their values are stated.
- `notes/` abbreviates `updated-notes/` and `audit/` abbreviates `audit/`.

## Requirements and Constraints

The first seven items are the user's requirements; the last gives the source of the empirical figures.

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
| `image_bytes_max` | 100 MB | default, configurable | Largest encoded image accepted before decoding |
| `image_pixels_max` | 100 megapixels | default, configurable | Largest header width times height accepted before decoding |
| `scale_error_max` | 1% | default | Worst-case relative linear-dimension error over the acceptance fixtures (exclusive) |
| `scale_conflict_max` | 2% | default | Largest accepted disagreement between two scale signals (difference divided by the smaller factor), so two signals that each meet `scale_error_max` do not block each other |
| `measurement_span_min` | 80% | default | Share of the object's extent along the chosen major axis that a user measurement must span |
| `corner_error_max` | 0.5 pixels | default | Largest distance between a detected scale-target corner and the same corner from the reference detector or the render |
| `focal_error_max` | 2% | default | Largest relative error of a focal length recovered from one view of a scale target |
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
| `support_depth_max` | 1% of `D` | default | Largest disagreement between a surface region and an accepted calibrated depth prior that supports it, and between a depth prior and the features or second view that check it |
| `relief_images_min` | 4 images | sourced, `notes/Non-Photogrammetric Alternatives for 3D Printing.md` | Images of one fixed viewpoint under different lighting |
| `normal_error_max` | 10 degrees | default | Mean angular error of the weight-free relief component on rendered matt objects with known normals |
| `mask_iou_min` | 0.90 | default | Overlap with the known mask that the weight-free segmenter must reach on plain-background fixtures |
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
| `mobile_chunk_max` | 64 MiB | sourced, half the 128 MiB WebGPU default binding | Exclusive upper bound of one intermediate tensor chunk in a mobile browser |
| `inflight_cap` | 512 MiB | default | Live compute allocations on a mobile host that reports no free-memory telemetry; a committed device record may raise it to at most half the lowest ceiling recorded |
| `desktop_memory_bound` | 4 GiB | default | Memory budget assumed on any other host that reports no free-memory telemetry |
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
| Normal maps | Mean angular error of 1 degree |
| Camera poses | 0.1 degrees rotation, 0.1% of `D` translation |
| Calibration scale factor | 0.1% relative |
| Fields and meshes | 95th-percentile surface deviation of 0.2% of `D` |
| Printability metric values | 1% relative |
| Evaluation metrics (errors, losses, overlaps, rates, and rewards) | 1% relative |
| Verdicts, topology checks, provenance tags, routes, diagnostics, and job states | Exact match |

## Attempt Outcomes

Every stage attempt ends in one of the ways below. This table fixes the precedence between recovery claims: where a row applies, no other recovery claim overrides it. The attempt marker is a record in the job manifest (`A-019`). It names the fencing token, stage, step kind, last attempted step, memory tier, and backend. On relaunch the orchestrator acquires job ownership (`A-113`) and reconciles the committed manifest (`A-052`) before it acts on an unfinished marker.

| Row | How the attempt ends | Marker | Outcome |
| --- | --- | --- | --- |
| 1 | Its complete final output is committed | Cleared | Stage succeeds |
| 2 | It reports a diagnosed failure | Cleared | The diagnostic is shown and no tier changes |
| 3 | The user cancels | Cleared | Row 1 applies to the stage if its output was already committed, otherwise the stage is `cancelled`; the job is `cancelled` either way (`A-021`, `A-052`) |
| 4 | It times out, except as in rows 5, 6, and 14 | Cleared | Row 1 if its output was already committed, otherwise stage and job are `timed-out` (`A-021`, `A-052`) |
| 5 | Exact boundary-representation export times out, fails, or loses its worker | Cleared | Only the attempt ends; stage and job await the user's choice under `A-064` |
| 6 | Parametric compilation times out or loses its worker | Cleared | `A-023` diagnostic |
| 7 | Storage rejects or loses data | Cleared | Job enters `storage-exhausted`, `storage-error`, or `artefact-evicted` and later resumes at the same tier (`A-017`, `A-101`, `A-045`) |
| 8 | The GPU or accelerator context is lost | Kept | Same attempt continues under `A-020` |
| 9 | The host reports an allocation failure, except in rows 5 and 14 | Cleared | New attempt one memory tier lower (`A-106`); at the minimum tier, one CPU retry unless already on the CPU (`A-107`), then the clean halt (`A-108`) |
| 10 | Worker, tab, or process dies during a step not covered by rows 5, 6, and 11 to 14 | Left unfinished | Resumes one memory tier lower (`A-106`); at the minimum tier, as row 9 |
| 11 | Process dies during parametric compilation | Left unfinished | `A-023` diagnostic naming the last attempted step, with a retry only if the user confirms it (`A-109`) |
| 12 | Process dies during image decoding | Left unfinished, naming the image digest | That image alone is retried at the lowest tier and marked `rejected` if the process dies again (`A-109`) |
| 13 | Process dies during exact boundary-representation export | Left unfinished | Stage and job await the user's choice under `A-064` (`A-109`) |
| 14 | An image decoder traps, dies, reports exhausted memory, or finishes no image within `heartbeat_timeout`, while the orchestrator survives | Cleared | That image is `rejected` with that reason, the decoder restarts, and the batch continues at the same tier (`A-114`) |

## Implementation-Agnostic Architecture

### Capability Parity, Compute Backends, and Resource Governor

- A-001: Desktop browser, mobile browser, and native installed deployment targets expose the identical set of user-visible capabilities.
  - definition: The capabilities are image ingestion, click-guided masking, explicit scale calibration, organic reconstruction, parametric reconstruction, hybrid reconstruction, relief reconstruction, manual route override, solidifying repair, printability reporting, printable-solid export, and user-selectable exact boundary-representation export.
  - rejected-alternatives: Dropping hybrid, relief, or exact export from the smallest targets (the user ruled out gating capability by device).
  - rationale: One capability list lets every target share one pipeline and one parity suite.
  - reopen-trigger: Only if the user accepts a reduced target.
  - evidence: The user asked for desktop and mobile browsers plus a native application, with performance gating speed and quality rather than capability. Optional native depth and pose sensors are input signals, not capabilities: metric scale is available on every target through user calibration, while pose priors only assist routes that otherwise recover poses or use the small-set fallbacks.
- A-120: A deployment target, accelerator path, depth-sensor model, or store-signed weak-copyleft distribution is advertised as supported only when a committed evidence record for that class exists.
  - definition: An evidence record names the class, build digest, host, date, and passing checks, and counts only once a maintainer has approved the change that adds it. A deployment target needs a full parity-suite run on that class of device or operating system, an accelerator path needs a run that reports execution on the accelerator, a depth-sensor model needs an `A-089` accuracy run, and a store-signed weak-copyleft distribution needs a recorded licence clearance by a qualified person.
  - rejected-alternatives: Advertising support from emulator or simulator results alone (they do not reproduce device memory ceilings, drivers, or sensors); removing a capability until evidence exists (breaks `A-001`).
  - rationale: Some facts can only be established by a physical device or a person. Gating the advertisement keeps the capability in every build while making no unproven promise.
  - reopen-trigger: If emulated results are shown to predict device results for a class.
  - fallback: Without a record the class is labelled `unverified` in the application and release notes, its capabilities remain in the build, a depth sensor's signal is refused as a scale source (`A-090`), and a store-signed distribution that carries a weak-copyleft module is not published.
- A-002: Every deployment target completes the reconstruction pipeline on a CPU fallback backend whenever GPU compute is unavailable or unusable.
  - definition: Unusable means initialisation failure, a missing required operator, shader or pipeline creation failure, a device validation error, adapter buffer or binding limits below `tile_min`, or context loss that `A-020` does not recover.
  - rejected-alternatives: Requiring a GPU (excludes hosts without one, and strands a job whose GPU fails); sending work to a server (uploads the user's photographs and needs a connection).
  - rationale: A CPU is the only compute resource present on every target.
  - reopen-trigger: If every supported host exposes a GPU that never fails the conditions above.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` (WebSfM CPU depth fallback) and `notes/Browser and On-Device 3D Models.md` (single-stage CPU execution when GPU operators are absent) show CPU fallback for individual stages. Neither shows a complete neural pipeline on CPU, CPU fallback on mobile or native hosts, or fallback on the other triggers; `T-003` and `T-010` test those.
  - fallback: If the minimum tier exhausts host memory on the CPU backend, the job ends in the `A-108` clean halt. `configs/benchmark.json` names one baseline job for each reconstruction route and mode and for exact export, and every one of them must complete without that halt on every target at its named minimum memory. Only a larger job may halt.
- A-071: For identical inputs, build, and host, the CPU fallback backend produces byte-identical canonically serialised stage artefacts whatever the worker count or scheduling order.
  - rejected-alternatives: Accepting results that vary with scheduling (a parity failure could then not be told from noise).
  - rationale: The CPU backend is the reference that `A-037` and `A-077` compare against, so its own output must not vary.
  - reopen-trigger: If order independence is what keeps the compute workload below `multicore_ratio_min`.
  - evidence: No cited demonstration; `T-003` tests it with differing worker counts and forced scheduling orders.
  - fallback: A kernel that cannot be made order-independent runs single-threaded. The kernels of the `A-080` compute workload may not use this fallback, since they must also meet the multi-core bar.
- A-072: CPU fallback outputs agree across instruction sets within the parity tolerance manifest.
  - rejected-alternatives: Requiring identical bytes on every instruction set (forbids fused and wide vector instructions); keeping a separate reference per instruction set (hides drift between targets).
  - rationale: Every target compares itself with one CPU reference under `A-077`.
  - reopen-trigger: If a supported instruction set cannot meet the tolerances even with scalar kernels.
  - evidence: No cited demonstration; `T-003` tests it on each supported instruction set.
  - fallback: A vector kernel outside tolerance is replaced by the scalar kernel on that instruction set.
- A-073: CPU fallback after a GPU failure runs at the performance governor's lowest resolution and precision tier.
  - rejected-alternatives: Keeping the tier that the GPU ran (may take many times longer on a CPU without warning); asking the user first (stalls an unattended job).
  - rationale: It bounds the time of an unplanned fallback; the user may choose a higher tier and rerun.
  - reopen-trigger: If the CPU backend runs a higher tier within the compute budget on the slowest supported host.
  - evidence: Unmeasured design choice; `T-003` tests the selection.
- A-074: A stage running on the CPU fallback backend emits progress reports whose completed fraction never decreases and whose estimated remaining duration is finite.
  - rejected-alternatives: An activity indicator without a fraction (cannot tell slow from hung).
  - reopen-trigger: If completed work proves a poor predictor of remaining time.
  - evidence: Progress is counted per completed tile, view, or stage step, which the contract of every heavy stage must expose (`A-111`).
- A-003: The performance governor responds to a measured host memory or compute budget by selecting runtime quality parameters, never by withdrawing a capability.
  - definition: The parameters are grid resolution, numerical precision, sampling step count, tile size, and model weight tier. The compute budget and every configuration's cost are expressed in the same estimated work count, in multiply-accumulate operations. Each budget has its own ladder of four levels, `minimum`, `reduced`, `balanced`, and `full`: the memory tier and the quality tier step down independently.
  - rejected-alternatives: Disabling multi-view, parametric, or high-detail reconstruction on mobile hosts; one fixed desktop memory profile (crashes constrained devices); static device-class presets (cannot follow background memory pressure or differing adapters within a class); one combined ladder (a job short of memory alone would also lose sampling steps it has time for); stepping down only after running out of memory (wastes compute and risks the host ending the process first).
  - rationale: Capability parity requires scaling fidelity and latency in graduated steps inside the available limits rather than gating features by device class.
  - reopen-trigger: If the minimum tier fails to produce a valid closed solid on a baseline job inside a recorded device memory ceiling, or if measured budgets neither reduce out-of-memory failures nor raise the achieved tier relative to static presets. For the separate ladders, if recorded jobs nearly always step both down together.
  - evidence: `notes/Browser and On-Device 3D Models.md` documents mobile storage-binding limits, 32-bit address ceilings, FP32 widening when half precision is absent, quantised weight sizes, and reduced-step distilled checkpoints (separate weights; reducing steps on unmodified weights is not benchmarked). No source shows that hosts expose a usable memory budget, storage-binding limits are not memory budgets, and browsers do not report free GPU memory.
  - fallback: Where a host exposes no memory or compute telemetry, use the documented conservative bound for the missing budget (`inflight_cap` for memory on a mobile host, `desktop_memory_bound` for memory elsewhere, `work_budget_default` for compute) and keep adapting in graduated steps within it.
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
  - rejected-alternatives: Relying on unmeasured estimates (an underestimate ends the host process).
  - reopen-trigger: If every host enforces a per-stage allocation limit itself.
  - evidence: Unmeasured until `T-003` and `T-008` compare estimates with allocator records.
  - fallback: An overrun raises that kernel's recorded estimate to the measured peak before the next selection.
- A-121: On a mobile host that reports no free-memory telemetry, live compute allocations never exceed `inflight_cap`.
  - rejected-alternatives: Allocating until a request fails (may end the tab or process first).
  - reopen-trigger: If mobile hosts report free memory, or a device record contradicts the default.
  - evidence: No device ceiling has been measured, so the cap is a fixed conservative default rather than a derived figure.
  - fallback: Weights larger than the remaining headroom are streamed from the artefact store block by block instead of being held whole.
- A-004: Native installed hosts execute the same versioned core stage contracts as browser hosts.
  - rejected-alternatives: Separate browser and native codebases; limiting native applications to the browser compute ceiling.
  - rationale: One core contract prevents semantic drift while letting installed applications use dedicated resources behind narrow override seams.
  - reopen-trigger: If a native-only capability cannot be expressed as an equivalent slower or user-calibrated browser stage under `A-001`.
  - evidence: The user asked for a native application that uses resources better, not for a different product.
- A-077: Matched inputs, calibration, and quality configuration produce matching results on every target.
  - definition: Stage order, routes, verdicts, provenance tags, diagnostics, and job states match exactly; numeric outputs match within the parity tolerance manifest.
  - rejected-alternatives: Testing each target only against its own earlier results (targets could drift apart unseen).
  - reopen-trigger: If a target cannot be forced to one shared quality configuration.
  - evidence: Unmeasured until `T-010` compares every target with the CPU reference backend at one forced configuration.
- A-037: Optional native hardware-acceleration and memory-mapping overrides keep stage outputs within the parity tolerance manifest of the portable and CPU reference backends.
  - rejected-alternatives: Native-only pipeline forks that bypass stage contracts; vendor-specific numerics without a shared tolerance check.
  - rationale: Fixed tolerances stop acceleration from silently changing results.
  - reopen-trigger: If no accelerator on a supported platform can keep stage outputs within the manifest.
  - evidence: No accelerator parity has been measured.
  - fallback: An override that breaches tolerance for a stage on a host is disabled for that stage, which runs on the portable or CPU reference backend.
- A-080: Each enabled native override meets its speed bar on its named benchmark workload.
  - definition: The overrides are native GPU and neural-accelerator backends, memory mapping, and multi-core CPU scheduling. For the first three the bar is time within `override_ratio_max` of the portable baseline on the same host, over only the kernels that the override registers. For multi-core scheduling it is a throughput with four workers of at least `multicore_ratio_min` times that of one worker. The application measures each ratio on the user's own host, before the first job that could use the override and again after a change of build, driver, or operating system.
  - rejected-alternatives: Enabling every override that passes parity (it may be slower); enabling by platform list, or by a ratio measured on another machine (hosts within a platform differ).
  - rationale: The native application exists to use native memory, processor cores, and accelerators, and only a measured gain shows that it does.
  - reopen-trigger: If workload ratios do not predict the ratios measured on the benchmark multi-view job.
  - evidence: Unmeasured until `T-003` (compute and processor cores) and `T-004` (memory mapping) record the ratios.
  - fallback: An override that misses its bar on a host, or has no measured ratio there, is disabled there; without multi-core scheduling, one worker runs.
- A-038: Optional local depth and camera-pose sensors supply external input priors outside the with-and-without override parity requirement.
  - definition: A pose prior replaces image-based registration in the small-set route once features matched between the views agree with it within `hull_reprojection_max`; otherwise it is discarded and registration runs. A depth prior, scaled to the camera poses unless `A-090` accepts its own scale, narrows the depth search of the measured route and lets silhouette carving open concavities that silhouettes cannot show. A view's depth is used only if every triangulated inlier feature that the view sees agrees with it within `support_depth_max`, and a single reading only if another view's depth confirms it within the same bound. Depth that fails, or that no feature can check, is discarded and reported.
  - rejected-alternatives: Making depth or pose sensors mandatory (breaks `A-001`); trusting a pose prior without the feature check (a drifted pose shears the hull); using pose priors to replace registration in the measured route as well (its many matches fix poses more tightly than a phone sensor does); using depth without its checks (a wrong reading would carve away material that nothing restores); adding depth readings to the surface as samples (their error of about 1 cm would be printed); treating camera-pose priors as a scale signal (the metric-pose results cited under `A-011` still show 1% to 2% scale error, which does not meet its accuracy bar).
  - rationale: Sensors add capture data rather than compute acceleration, so they change inputs, not backends. Under `A-011`'s exclusive list a qualified depth prior can set scale and a camera-pose prior never can.
  - reopen-trigger: Never for browser parity; revisit the pose-only rule if camera-pose priors alone meet `scale_error_max` on the `A-089` fixtures, and a prior's use in reconstruction if `T-011` shows no lower surface error with it.
  - evidence: `notes/Printable Watertight Mesh Production.md` records one phone depth-sensor accuracy study (about 1 cm absolute error, about 5 cm detection limit). Native depth and pose capture is otherwise unverified. At that error the checks refuse depth on small objects. What both priors gain in reconstruction is unmeasured until `T-011`.
  - fallback: When a sensor is absent or fails, or its prior is refused or discarded, the job uses user calibration, image-derived camera poses, and reconstruction without depth.

### Modular Stage Pipeline, Isolation, and Replaceable Contracts

- A-005: Execution is decomposed into five discrete pipeline stages: ingestion and masking, camera and scale calibration, geometry reconstruction, solidifying and printability verification, and export.
  - definition: The first four are the heavy stages.
  - rejected-alternatives: One monolithic process holding every intermediate tensor, point cloud, and mesh; per-operator process boundaries (multiply serialisation without isolating the heavy peaks); fewer, merged stages (combine incompatible memory peaks in one worker).
  - rationale: Stage decomposition isolates peak memory across incompatible workloads and lets models and kernels be replaced independently.
  - reopen-trigger: If a benchmark shows that two adjacent stages must share memory to meet an accuracy gate.
  - evidence: `notes/Browser and On-Device 3D Models.md` infers, without a benchmark, that multi-stage pipelines above 4 GB fit a 32-bit browser runtime only by releasing one session per stage.
- A-081: A stage that uses more than one model releases each model before it loads the next.
  - rejected-alternatives: Keeping a stage's models resident together (adds their memory peaks, which is what stage isolation avoids).
  - rationale: The largest single model then sets the peak, not the sum.
  - reopen-trigger: If a benchmark shows that a stage must keep two models resident together to meet its accuracy gate.
  - evidence: The same inference as `A-005`; `T-001` tests the rule with mock models and `T-008` with real multi-model stages.
- A-039: Stages exchange data exclusively as versioned, immutable, content-addressed artefacts persisted in a local artefact store.
  - rejected-alternatives: In-memory hand-offs (prevent crash recovery and tier step-down from completed checkpoints); a mutable path-keyed store (risks stale reads and silent partial overwrites).
  - rationale: Persistent immutable hand-offs enable crash resumption, deterministic replay, and tier step-down from the last committed checkpoint.
  - reopen-trigger: If inter-stage serialisation (manifest access, hashing, encoding, and storage I/O) exceeds `serialise_share_max` of the benchmark multi-view job in `configs/benchmark.json`. A breach reopens only the persistence mechanism, not stage isolation.
  - evidence: Storage capability and its sources are recorded under `A-018`, `A-027`, and `A-131`; hand-off overhead is unmeasured until `T-010` records it.
  - fallback: Storage rejection, write errors, and eviction follow `A-017`, `A-101`, and `A-045`.
- A-006: Each heavy stage executes in a dedicated disposable memory boundary that has ended before the next heavy stage or retry allocates working memory, however the stage exited.
  - rejected-alternatives: Persistent warm worker pools; a shared allocator reset between heavy stages.
  - rationale: Destroying the boundary reclaims the memory that a shared allocator retains or fragments.
  - reopen-trigger: If a reusable boundary returns to its pre-stage memory footprint after every heavy stage on the most constrained supported hosts.
  - evidence: `notes/Browser and On-Device 3D Models.md` reports post-processing exhausting a 4 GiB heap on large subjects. Allocator retention across stages is an assumption.
  - fallback: Where a host cannot isolate heavy stages, they run in process one memory tier lower, and the allocator is destroyed and native-library and accelerator allocations released between stages and before any retry. Memory not confirmed reclaimed, including that of a thread retired under `A-021`, is deducted from the next stage's budget, and `A-106` applies if allocation still fails.
- A-082: Printable-solid export holds a peak buffer within `export_buffer_max` whatever the mesh or output size.
  - rejected-alternatives: A disposable boundary for export as for the heavy stages (its start-up and hand-off buy nothing once the buffer is bounded); building the file in memory (its size grows with the mesh).
  - rationale: A bounded buffer lets export run in the orchestrator's own memory.
  - reopen-trigger: If an export format cannot be written in one pass within the bound.
  - evidence: Unmeasured until `T-006` exports meshes of increasing size.
  - fallback: A destination that cannot seek or accept a stream receives the committed file (`A-018`) in bounded chunks.
- A-083: Optional exact boundary-representation export runs in its own isolated worker.
  - rejected-alternatives: Running it inside the orchestrator (a kernel crash would end the job); reusing a heavy stage's boundary (`A-006` has already ended it).
  - reopen-trigger: If an exact kernel contains its own crashes and hangs.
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
  - definition: One accepted photo selects single-image generation. From two photos up to one fewer than `dense_views_min` select sparse-view conditioned generation. With `dense_views_min` or more, registration is attempted, and measurement-first reconstruction runs when the registered views meet `dense_views_min`, `dense_spread_min`, and `dense_overlap_min` together. A set that misses any of these follows the fallback below.
  - rejected-alternatives: Treating every multi-image input as single-view hallucination; manual selection only (users cannot judge registered coverage); refusing small photo sets (the user asked for one or more images); permanent silhouette carving for small sets (never shows a concavity, and needs well-spread views that many sets lack).
  - rationale: Measured reconstruction preserves dimensional truth, whereas generative completion invents unseen regions, so the route should match the evidence in the photos.
  - reopen-trigger: If one learned model shows dimensional error below `scale_error_max` and 95th-percentile surface deviation on measured regions below `support_depth_max` for both dense and single-photo captures, on a benchmark named before the comparison.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` distinguishes measuring methods, grounded sparse-view generation, and single-image methods that ignore extra user photos. Its WebSfM evaluation does not cover small tabletop objects, and checking single-view output against secondary views is a design choice with no cited feasibility evidence.
  - fallback: When registration of such a set fails or its registered coverage is insufficient, the system diagnoses it and offers the sparse-view route, which starts only if the user accepts and then follows the sparse-view rules whatever the photo count. When no sparse-view model is available, the job uses silhouette carving if it meets `hull_views_min`, `hull_spread_min`, `hull_reprojection_max`, and `hull_silhouette_min`, warning that concavities stay filled unless a depth prior shows them. Otherwise it generates from the primary view and checks every registered secondary view for scale within `scale_conflict_max` and silhouette overlap of at least `secondary_iou_min`, reporting each mismatch and each view that cannot be registered.
- A-084: An explicit user selection of relief reconstruction dispatches a fixed-view, multi-lighting photo set to the relief component, bypassing the automatic route selection.
  - definition: Relief is an organic sub-route. A set below `relief_images_min` is refused with a diagnostic, and a relief set is never dispatched to the measured or sparse-view routes.
  - rejected-alternatives: Detecting lighting stacks automatically (indistinguishable from failed multi-view captures without user intent).
  - rationale: Several images of one viewpoint carry no parallax, so count-based dispatch would choose a route that must fail.
  - reopen-trigger: If a lighting-stack detector separates the two cases without error on a named fixture set.
  - evidence: `notes/Non-Photogrammetric Alternatives for 3D Printing.md` describes photometric stereo as needing at least four stationary images and yielding only a single-view normal map.
- A-041: A user's manual route selection replaces the dispatcher's automatically selected route on any job.
  - definition: Provenance tagging, the topological gate, and the printability report apply to an overridden route unchanged. A route whose minimum inputs are missing is refused with a diagnostic.
  - rejected-alternatives: Automatic routing only (strands a job that the heuristics misclassify); a manual route that skips the checks (would export unverified geometry).
  - reopen-trigger: If recorded overrides almost never improve a result.
  - evidence: Handles reflective, thin, or ambiguous captures that coverage heuristics misclassify.
- A-051: The dispatcher forwards every accepted view to the selected route without pruning any at dispatch.
  - rejected-alternatives: Keyframe selection at dispatch (discards features visible only in secondary views).
  - rationale: Routes may downsample or batch for memory, but forwarding every view prevents silent loss of user-supplied evidence.
  - reopen-trigger: If the minimum tier cannot retain all supplied views even when they are batched and downsampled.
  - evidence: The user asked for reconstruction from multiple images. Holding every view at the minimum tier is unmeasured until `T-008`.
  - fallback: When a tier cannot hold every view at once, the route processes them in sequential batches or at reduced resolution, and follows `A-106` if allocation still fails.
- A-094: Every job reports, per accepted view digest, whether the view was `conditioned`, `checked`, or `unused`.
  - definition: `conditioned` means the view was an input to the reconstruction, `checked` means it was compared with the result, and `unused` means it could not be registered and carries a diagnostic.
  - rejected-alternatives: Reporting only the views that were rejected (hides accepted views that had no effect).
  - reopen-trigger: If every route conditions on every accepted view.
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
  - rejected-alternatives: One accuracy bar averaged over all signal types (hides a poor one behind good ones).
  - reopen-trigger: If printed parts show that a different bar decides whether they fit.
  - evidence: Unmeasured until `T-005`. The marker and manual-scaling results cited under `A-011` show that the bar is demanding.
  - fallback: A signal type that misses the bar in some capture condition is refused in that condition with guidance to recapture or measure by hand.
- A-090: A native depth prior is refused as a scale signal unless its sensor model's qualified error bound at the capture range is below `scale_error_max` of the object's size.
  - definition: Qualification is a recorded accuracy run for that sensor model at stated ranges and surfaces, held as an evidence record under `A-120`.
  - rejected-alternatives: Accepting any prior with calibration metadata (metadata does not state accuracy); qualifying by sensor class (error differs by model and range).
  - reopen-trigger: If sensors report a per-reading error bound that qualification runs confirm.
  - evidence: The one audited sensor study would fail this bar on small parts (`notes/Printable Watertight Mesh Production.md`).
  - fallback: No sensor model is qualified until a record exists. Its depth still guides reconstruction as `A-038` defines, and scale comes from user calibration.
- A-091: Scale calibration refuses every invalid signal with a diagnostic.
  - definition: Invalid means non-finite or non-positive values, degenerate endpoints or marker corners, a measurement shorter than `measurement_span_min`, a missing marker size, or missing depth calibration metadata.
  - rejected-alternatives: Correcting a bad value automatically (guesses at a dimension only the user knows); ignoring it and using another signal silently (hides the mistake).
  - reopen-trigger: If recorded refusals show that a rule rejects signals that would have met `scale_error_max`.
  - evidence: Such values otherwise produce silently mis-scaled parts.
- A-036: Export stays blocked while two accepted calibration signals disagree by more than `scale_conflict_max`, until the user resolves the conflict.
  - definition: Every pair of signals is compared, of the same or different types. A measurement is compared through endpoints marked on a posed view before reconstruction, or through the reconstructed major axis before export.
  - rejected-alternatives: Automatic precedence between signal types (silently picks one of two conflicting scales); averaging (yields a scale neither signal supports).
  - rationale: Only the user can tell which measurement is wrong.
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
  - definition: The gate requires a solid that is watertight, a two-manifold, consistently outward-oriented, free of self-intersection, free of degenerate elements, and of positive volume. Degenerate means an edge below `edge_min`, a face below `area_min`, duplicate vertices within `edge_min`, or adjacent faces folded beyond `fold_angle_max`. Positive volume means above `volume_min`. Coincident faces with zero clearance count as self-intersection. Predicates are decided exhaustively with exact arithmetic, never by sampling, on the coordinates as the target format will store them, since rounding can fold or cross faces. The fourth stage therefore repairs the solid, rounds it for the chosen or default format, checks it, and analyses it (`A-013`) in its own disposable boundary, where the recovery claims for heavy stages apply, and commits the rounded solid, its verdict, and its report as one artefact. The orchestrator hands an exporter only such an artefact with a passing verdict, so a replacement exporter cannot bypass the gate. Choosing another format later runs the stage again.
  - rejected-alternatives: Leaving the check to slicers (each repairs differently and silently); running the gate in the orchestrator (a crash or hang on a dense mesh would end the job without a step-down); sampling self-intersection on constrained hosts (can miss a defect).
  - rationale: A solid that fails any predicate has no well-defined interior, so it cannot be printed predictably.
  - reopen-trigger: If printing toolchains define a different validity contract for solid input.
  - evidence: `notes/Printable Watertight Mesh Production.md` documents generators and extractors that emit open boundaries, non-manifold edges, or self-intersections, and `notes/Multi-View Object Reconstruction for 3D Printing.md` notes that photos of an object on a table say nothing about its base. Evaluating the predicates on exact solids and the cost of the exhaustive self-intersection check on dense meshes are both unmeasured until `T-006` and `T-007`.
  - fallback: An exact solid is checked by the kernel's validity test at tolerance `edge_min` and by the full gate on its tessellation at `tess_chord_max` and `tess_angle_max`, which runs in a disposable boundary as part of the export attempt, so rows 5 and 13 of the attempt-outcome table cover it. A check that fails or cannot complete blocks that export, and a blocked exact export proceeds to `A-064`.
- A-042: An organic or other repairable solid that fails the topological gate is repaired automatically and must pass the gate again before export.
  - rejected-alternatives: Local surface repair that preserves untouched facets (no closure guarantee on open or tangled input); asking the user before every repair (interrupts the common case without giving a better choice).
  - rationale: Re-voxelising to a closed field is deterministic and always yields a closed result, and the deviation check catches the detail it can lose.
  - reopen-trigger: If a permissively licensed local repair passes the same fixtures with lower surface deviation.
  - evidence: `notes/Printable Watertight Mesh Production.md` describes winding-number and flood-fill re-voxelisation as standard routes, with winding numbers needing consistent triangle orientation. The realisation is `A-139`.
  - fallback: If orientation cannot be made consistent, use flood fill. If repair moves the surface by more than `repair_deviation_max` or still fails the gate, block printable export, show the defect report, and offer a thickened-shell rebuild that runs only if the user confirms it, warns that openings, clearances, and small parts may close or vanish, and must itself pass the gate.
- A-013: Every exported printable solid and exact boundary-representation solid is accompanied by a geometric printability report.
  - definition: The report gives minimum wall thickness, unsupported overhang zones against the declared build orientation, separate solid bodies, and static base stability as a toppling angle at uniform density, with verdicts against the user-configured `wall_min`, `overhang_max`, `components_max`, `topple_min`, and `build_volume`. Faces within `contact_epsilon` of the build plate are contact, not overhang. Enclosed voids are listed separately from solid bodies. A solid whose centre of mass lies outside its base, or whose base contact has no area, reports a toppling angle of zero; with several bodies, stability is reported per body. An exact solid is measured on its gate tessellation. Export fails if its report cannot be produced.
  - rejected-alternatives: Relying on the topological gate alone (closed solids can still be unprintable); leaving printability to slicers (the user learns of a thin wall only after export, and each slicer judges differently); neural printability estimation (an unexplained verdict that needs a cleared weight).
  - rationale: Closed solids can still be unprintable, and these four properties follow from geometry without a neural model.
  - reopen-trigger: If representative print failures show a defect class that the four metrics cannot detect.
  - evidence: `notes/Printable Watertight Mesh Production.md` notes that closure does not guarantee printability and that all four checks are plain geometry (design inference).
- A-092: The printability analyser returns exactly identical reports for repeat runs on the same solid, build, and host.
  - rejected-alternatives: Random sampling (a verdict near its threshold could flip between runs).
  - reopen-trigger: If a metric can only be estimated by random sampling.
  - evidence: Sample positions are derived from the geometry with no random source; tested in `T-006`.
- A-043: On an uncalibrated job, the printability report differs from a calibrated job's report only in marking every millimetre-based verdict `blocked (uncalibrated)`.
  - definition: Wall thickness and build-volume fit are millimetre-based. Overhang, body count, and stability are not.
  - rejected-alternatives: Withholding the whole report (hides the verdicts that need no scale); showing millimetre verdicts at an assumed scale (would be meaningless).
  - rationale: One schema lets interfaces stay uniform.
  - reopen-trigger: If a further metric that depends on absolute size joins the report.
  - evidence: Overhang, body count, and toppling angle do not change under uniform scaling, which is plain geometry.

### Licensing and Compliance Boundaries

- A-014: Every distributed code module and model weight, and every dataset, base checkpoint, and teacher used directly or transitively to produce a distributed weight, carries zero UK or EU territory exclusions.
  - definition: Distributed means bundled, optional, or fetched on demand. An exclusion that reaches outputs or derivatives counts.
  - rejected-alternatives: Bundling excluded models behind geolocation flags (still distributes them); separate regional builds or geo-fenced downloads (split compliance and testing across variants).
  - rationale: The user is likely in the UK or EU, and an excluded ancestor can taint outputs even when it is never shipped.
  - reopen-trigger: Only if the user opts into a build target outside the UK and EU or buys a licence that removes the restriction.
  - evidence: `notes/Image-to-3D Printing in the Browser.md` lists UK- and EU-excluded code and models, and `notes/Browser and On-Device 3D Models.md` and `audit/arxiv-2611.34141.md` record output and derivative restrictions. None of these files audits the territory terms of the training datasets behind any Phase 1 neural checkpoint.
  - fallback: Unknown, unaudited, unresolved, or conflicting territory terms count as excluded. An item is cleared only when the published terms of it and of every ancestor are pinned by URL, retrieval date, and digest in the manifest and contain no exclusion. Until then the weight is not distributed and its slot follows `A-122`.
- A-034: Every default code module and model weight carries a commercially usable licence.
  - definition: Default means bundled, or fetched and used without an explicit opt-in to a non-commercial component. Commercially usable means irrevocable worldwide commercial use, redistribution, modification, and unrestricted output use, with no revenue, user-count, or usage cap. An exact kernel bought under the `A-016` fallback passes instead on a recorded grant of worldwide commercial use, redistribution, and unrestricted output use that covers every distributed copy. A vendor runtime that a distribution bundles or fetches must pass like any other module; one that the host's operating system or driver supplies is not distributed, and the manifest lists it as host-provided. This gate does not apply to training datasets in any phase (user decision D1).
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
  - definition: The choice is made at build time. The segmenter is clean-room code with a provenance record like that of `A-060`, since the audited graph-cut library is copyleft (`A-062`). A weight that is cleared but not yet downloaded leads to `A-119` instead, so quality never drops silently.
  - rejected-alternatives: Leaving the slot empty until a weight is cleared (drops a capability); shipping uncleared weights with a warning (breaks `A-014`).
  - rationale: The licence gate fails closed, so a capability that depended only on neural weights could disappear for reasons no engineering can fix.
  - reopen-trigger: If every slot has held at least two cleared weights across a full release cycle.
  - evidence: The methods are textbook algorithms named under "Phase 1 Components". `T-011` checks them on rendered fixtures with known answers; their quality on real photos is unmeasured until the `T-008` baseline report.
- A-015: No distribution contains a strong-copyleft component.
  - definition: Strong copyleft means `GPL-1.0`, `GPL-2.0`, `GPL-3.0`, `AGPL-1.0`, and `AGPL-3.0`, in their `-only` and `-or-later` forms, whether bundled, optional, or fetched on demand. In a licence expression, `AND` passes only if every operand passes. `OR` passes if at least one operand passes and the manifest records that operand as elected. `WITH` passes only for an allowlisted licence and exception pair and otherwise takes its base licence's class. No GPL or AGPL exception pair is allowlisted.
  - rejected-alternatives: Isolating strong-copyleft tools in optional workers or on-demand downloads; running them on a server (uploads the user's photographs, and AGPL duties reach network use); licensing the whole application as strong copyleft (puts its source duties on every commercial user, whom `A-034` protects); rejecting every `OR` expression (refuses a permission the licensor grants); accepting linking exceptions on strong-copyleft licences (their scope varies and needs legal judgement).
  - rationale: Client delivery distributes executables to end users and triggers source-disclosure duties across combined works.
  - reopen-trigger: Only if the whole application adopts a compatible strong-copyleft licence, a commercial alternative is bought, or a required component exists solely under such an exception pair.
  - evidence: `audit/browser-cad-kernels-n2.md` documents a GPL-2.0 client-side trigger for contour vectorisers, and `notes/Printable Watertight Mesh Production.md` records GPL-3.0 and AGPL-3.0 licences on repair and photogrammetry libraries. Licence texts: [GPL-2.0](https://www.gnu.org/licenses/old-licenses/gpl-2.0.txt) ([snapshot](http://web.archive.org/web/20261221152820/http://www.gnu.org/licenses/old-licenses/gpl-2.0.txt)), [GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.txt) ([snapshot](http://web.archive.org/web/20261221152303/http://www.gnu.org/licenses/gpl-3.0.txt)), and [AGPL-3.0](https://www.gnu.org/licenses/agpl-3.0.txt) ([snapshot](http://web.archive.org/web/20261219083306/https://www.gnu.org/licenses/agpl-3.0.txt)).
  - fallback: Any licence identifier outside the allowlist fails, except an LGPL module that meets `A-016`, a purchased grant recorded under `A-034`, and a non-commercial licence inside the separate `A-153` profile.
- A-016: Every distributed weak-copyleft component is an external module that the user can replace without rebuilding the core application.
  - definition: Weak copyleft means any LGPL version or `MPL-2.0`. Replaceable means, in a browser, swapping the module behind its pinned wrapper; on a native desktop, swapping the dynamic library in place, with local re-signing where the operating system enforces signatures; and on native mobile, a shipped kit that rebuilds, relinks, and re-signs a modified module with the user's own identity and runs it without core source or vendor keys.
  - rejected-alternatives: Linking weak-copyleft kernels statically into the core or merging them into the primary bundle; static linking with relinkable object files (cannot be replaced in a running browser distribution or loaded only when needed); omitting weak-copyleft kernels (forfeits exact boundary-representation export, for which the audit found no permissive equivalent).
  - rationale: Separation and replaceability are conditions of weak-copyleft compliance, alongside the notices and source duties of `A-044`.
  - reopen-trigger: If a permissively licensed exact kernel passes the shared conformance fixture of `A-146`, or a commercial grant or relicensing removes the obligations.
  - evidence: [LGPL-2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt) ([snapshot](http://web.archive.org/web/20261114143951/https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt)), [LGPL-2.0](https://www.gnu.org/licenses/old-licenses/lgpl-2.0.txt) ([snapshot](http://web.archive.org/web/20261219151347/http://www.gnu.org/licenses/old-licenses/lgpl-2.0.txt)), [LGPL-3.0](https://www.gnu.org/licenses/lgpl-3.0.txt) ([snapshot](http://web.archive.org/web/20261215005817/http://www.gnu.org/licenses/lgpl-3.0.txt)), and [MPL-2.0](https://www.mozilla.org/en-US/MPL/2.0/) ([snapshot](http://web.archive.org/web/20261222232631/https://www.mozilla.org/en-US/MPL/2.0/)). Signing: [macOS distribution signing](https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac) ([snapshot](http://web.archive.org/web/20261017213312/https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac/)), [Windows signing tools](https://learn.microsoft.com/en-us/windows/win32/seccrypto/cryptography-tools) (no snapshot available), [iOS provisioning profiles](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles) ([snapshot](http://web.archive.org/web/20261217022358/https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles)), and [Play App Signing](https://support.google.com/googleplay/android-developer/answer/9842756) ([snapshot](http://web.archive.org/web/20261223120646/https://support.google.com/googleplay/android-developer/answer/9842756)). Whether a relink kit satisfies LGPL-2.1 section 6 on a store-signed platform is a legal question that no source here settles. The one permissive candidate found is [`truck`](https://github.com/ricosjp/truck) (Apache-2.0, no snapshot available), whose published crates cover modelling, Booleans, and [STEP files](https://crates.io/crates/truck-stepio) (no snapshot available), while its [changelog](https://github.com/ricosjp/truck/blob/master/CHANGELOG.md) (no snapshot available) lists fillets only as unreleased and no chamfers.
  - fallback: A store-signed distribution is not published with a weak-copyleft module until `A-120` holds a licence clearance for it. While no clearance exists, or once it is refused, or if an operating system blocks a re-signed swap, that distribution fills the exact-kernel slot with a permissively licensed kernel or one under a commercial licence, keeping exact export, and is published once that kernel passes the shared conformance fixture. `T-007` proves the slot and tries the permissive candidates; buying a licence is a step that only the user can take.
- A-097: No weak-copyleft module is fetched or loaded by a job that does not use it.
  - rejected-alternatives: Loading the exact kernel with the application (imposes a multi-megabyte download on organic jobs).
  - rationale: Only jobs that export exact geometry need the module.
  - reopen-trigger: If a permissive exact kernel replaces it.
  - evidence: The exact kernel's browser size is recorded under `A-029`.
- A-098: `MPL-2.0` components are absent from every default build, including as separate external modules.
  - definition: The rule covers code in any language, header-only libraries included, that is compiled or linked into, packaged with, or fetched by a shipped artefact, resolved per target. Build-time tools whose code reaches no shipped artefact are disclosed in the manifest and not banned.
  - rejected-alternatives: Shipping it as a replaceable external module like other weak copyleft (would satisfy `A-016`, but user decision D3 rules it out); banning it in build-only tools too (they reach no user).
  - rationale: D3 keeps file-level source duties out of every shipped graph, and permissive binding generators exist for each mobile platform.
  - reopen-trigger: If the user withdraws D3.
  - evidence: The crates.io record for [`uniffi` 0.33.0](https://crates.io/api/v1/crates/uniffi/0.33.0) (no snapshot available) lists `MPL-2.0`, which is why the mobile bindings do not use it. The bundled native libraries were read on 24 December 2026. [LiteRT's CMake build](https://github.com/google-ai-edge/LiteRT/blob/main/tflite/CMakeLists.txt) ([snapshot](http://web.archive.org/web/20251030174912/https://github.com/google-ai-edge/LiteRT/blob/main/tflite/CMakeLists.txt)) links Eigen, whose [sources](https://gitlab.com/libeigen/eigen/-/blob/48f0b66cb2c41a392f88be7485205f71b97b1a16/Eigen/src/Core/Matrix.h) (no snapshot available) are `MPL-2.0`. [OCCT's build](https://github.com/Open-Cascade-SAS/OCCT/blob/master/CMakeLists.txt) (no snapshot available) has Eigen as an option that is off by default. The file trees of `manifold`, `Clipper2`, `opencascade.js`, and OpenVINO, and OpenVINO's [runtime notices](https://github.com/openvinotoolkit/openvino/blob/master/licensing/runtime-third-party-programs.txt) (no snapshot available), name neither Eigen nor `MPL-2.0`; their submodules and the Cargo graphs are checked by `T-002`.
  - fallback: A dependency that contains such code is built without it, or else replaced, or else withheld from that target, where the fallback of the claim that names the dependency applies.
- A-044: Every distributed third-party component ships with a complete compliance bundle.
  - definition: The bundle holds the component's copyright notices, licence text, and any notice file, packaged with the application or with a weight fetched on demand, and shown in the application's licence list. For a weak-copyleft component it also holds the text of any linking or runtime exception, the corresponding source with pinned commit, patches, and build scripts, and terms that permit modification for the user's own use and reverse engineering for debugging those modifications. A written offer may stand in for the source except on native mobile, where the source and build scripts are packaged.
  - rejected-alternatives: Linking to the upstream project for source and licence texts (the link can vanish, and upstream omits one of the texts); a written offer on every target (cannot serve a user who must rebuild and re-sign on mobile).
  - rationale: The licence duties fall on whoever distributes the component, and permissive licences too require their notices to be kept.
  - reopen-trigger: For the source and exception texts, if no distribution carries a weak-copyleft module; for the notices, if no distributed licence asks for them.
  - evidence: `audit/browser-cad-kernels-n2.md` confirms that `replicad-opencascadejs` 1.2.1 ships the LGPL-2.1 text but omits the Open CASCADE exception text, so the bundle must add it. The licence texts are cited under `A-016`.
  - fallback: A component whose bundle is incomplete is not distributed.

### Failure Modes and Recovery Contracts

- A-017: When persistent storage rejects a write for lack of capacity, the job enters a recoverable `storage-exhausted` state that names every rejected artefact, input, or weight.
  - definition: Metadata space for the state record is reserved before each stage launches. The job resumes from the last committed checkpoint at the same tier once capacity returns.
  - rejected-alternatives: Failing the job (the user can fix a full or failing store); evicting older artefacts automatically (destroys user data without consent); reporting every write error as lack of capacity (freeing space would not help).
  - reopen-trigger: If hosts can guarantee before launch that a job's writes will succeed.
  - evidence: [WHATWG Storage Standard](https://storage.spec.whatwg.org/) ([snapshot](http://web.archive.org/web/20261221140553/https://storage.spec.whatwg.org/)) and [MDN storage quotas](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria) ([snapshot](http://web.archive.org/web/20261220200156/https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria)) document browser quota rejection. Out-of-space behaviour on native hosts and the usability of reserved metadata space on each backend are unproven until `T-004`.
  - fallback: In this state the system offers the `A-100` reclaim list. If the state record itself cannot be written, relaunch probes free capacity before it treats an unfinished marker as memory exhaustion.
- A-099: A rejected or failed persistent write leaves every previously committed artefact intact.
  - decision: Recorded under `A-018`.
- A-100: The reclaim list lets the user delete any stored job, cached weight, or unreferenced blob, each shown with its size.
  - definition: A blob is unreferenced when no job manifest names it and no unfinished attempt, input intake, or bundle import wrote it. Each instance stages unpublished data in its own area under a lock like that of `A-113`, and whatever is left there counts as unreferenced once that lock is free, since a killed process cannot clean up. Unreferenced blobs are also collected automatically when a job ends and when the store opens; cached weights never are. Deleting anything that a retained job references needs confirmation.
  - decision: Recorded under `A-017`.
- A-101: A persistent-storage write error other than lack of capacity ends in a recoverable `storage-error` state that names the affected item and the error.
  - decision: Recorded under `A-017`.
  - evidence: Device, permission, and backend errors are distinct from quota errors in the storage interfaces cited under `A-018`.
- A-045: When a stored artefact, input, or weight is missing or unreadable and its job manifest is intact, the job enters a recoverable `artefact-evicted` state that names every missing item.
  - definition: Unreadable includes bytes rejected under `A-103`, which are quarantined and removed from their address first. Where a host separates purgeable from durable private storage, only weights, which can be downloaded again, are kept in the purgeable part.
  - rejected-alternatives: Failing the job or restarting it from its inputs (both waste the artefacts that survive); keeping job data in purgeable storage (the host may delete photographs that nothing can restore); keeping weights in durable storage (gigabytes that the host cannot reclaim).
  - reopen-trigger: If every supported host can exempt a job's data from eviction, or if purged weights often stop jobs.
  - evidence: [WebKit storage policy](https://webkit.org/blog/14403/updates-to-storage-policy/) ([snapshot](http://web.archive.org/web/20261210125746/https://webkit.org/blog/14403/updates-to-storage-policy/)) and the quota pages cited under `A-017` document eviction of script-writable storage. Removal of native application caches under storage pressure is an assumption.
  - fallback: Browsers may evict a whole origin at once, which removes the manifest too and cannot be told apart from a first launch. The application then starts with an empty job store and offers job-bundle import and fresh input.
- A-102: An `artefact-evicted` job resumes, once capacity allows, by re-running or re-requesting every missing item from the earliest affected stage.
  - decision: Recorded under `A-045`.
  - evidence: The manifest records each artefact's producing stage and inputs (`A-039`).
- A-018: Every persistent write becomes visible only through one atomic publication step.
  - definition: Persistent writes cover stage artefacts, inputs, cached weights, the job manifest, which holds the attempt markers, and every finished export with its sidecar. Data is staged under an unpublished name, and publication is an atomic rename or a single-transaction manifest swap. An export is delivered to the user's destination only from its committed copy, the sidecar first, each file under a temporary name that is renamed once its digest matches. A failed or interrupted delivery leaves no partial file under a final name, is reported with its destination and error, and can be repeated from the committed copy without running a stage.
  - rejected-alternatives: Writing an export straight to the user's destination (a failure part-way leaves a file that looks finished); writing in place with a completion flag (a reader can observe a torn file whose flag survived).
  - rationale: Interrupted writes from closed tabs, killed processes, or power loss must never look complete.
  - reopen-trigger: If a supported storage backend offers neither atomic rename nor transactions.
  - evidence: [MDN IndexedDB](https://developer.mozilla.org/en-US/docs/Web/API/IndexedDB_API) ([snapshot](http://web.archive.org/web/20261221054017/https://developer.mozilla.org/en-US/docs/Web/API/IndexedDB_API)), [MDN `IDBTransaction.durability`](https://developer.mozilla.org/en-US/docs/Web/API/IDBTransaction/durability) ([snapshot](http://web.archive.org/web/20261202122058/https://developer.mozilla.org/en-US/docs/Web/API/IDBTransaction/durability)), [POSIX `rename`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/rename.html) ([snapshot](http://web.archive.org/web/20261219223247/https://pubs.opengroup.org/onlinepubs/9799919799/functions/rename.html)), and [Windows `MoveFileEx`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexa) ([snapshot](http://web.archive.org/web/20261222012800/https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexa)). Atomic visibility after power loss is not evidenced for any native file system here.
  - fallback: Writers flush data before publishing and request the strictest durability the backend offers. The last commit may be lost with power, and anything torn is rejected on read by `A-103`. A destination that the application cannot rename or replace atomically, such as a browser download or a mobile document picker, takes a hand-over instead: the application says that the file was handed over, not that it was saved, and offers it again.
- A-104: No persistent write changes the bytes at a committed address.
  - definition: A committed address is a content-addressed blob key, not the manifest head, which is replaced atomically. Writing digest-valid bytes to an address vacated by quarantine or eviction is not an overwrite.
  - decision: Recorded under `A-039`.
- A-105: A persistent write is committed only after its stored bytes match their reference digest.
  - definition: A blob's reference digest is its address, or the per-chunk digests in the manifest. The manifest carries its own embedded digest, which also covers its attempt markers. A weight's reference digests, one per `store_chunk_max` chunk, come from the trust anchor shipped with the application, so no weight is ever held whole to be checked.
  - decision: Recorded under `A-103`.
- A-103: No read of persistent data returns bytes that fail their reference digest.
  - rejected-alternatives: Checking only at commit (misses later corruption); hashing only the bytes in memory (misses write faults); trusting the storage backend (none promises to detect silent corruption).
  - reopen-trigger: If every supported storage backend authenticates what it returns.
  - fallback: A rejected blob is handled under `A-045`. The previous manifest generation is kept until the next commit succeeds, so a rejected manifest falls back to it; if both fail, the job is reported lost and its inputs are requested again.
- A-019: The orchestrator persists an in-flight attempt marker before it launches any heavy stage or exact boundary-representation export.
  - definition: The marker's contents and clearing rules are those of the attempt-outcome table. The last attempted step is updated before each parametric compile step, each image decode, and each feature of an exact export, so a crash or hang leaves it named.
  - rejected-alternatives: Classifying the cause of termination first (hosts do not reliably report why a tab or process ended); retrying once at the same tier (risks repeating the same out-of-memory kill).
  - rationale: Treating an unexplained death as memory exhaustion guarantees progress towards a tier that fits, at the cost of an occasional needless step-down.
  - reopen-trigger: If hosts expose a reliable termination cause, or if deaths unrelated to memory are shown to cause most step-downs.
  - evidence: Heap exhaustion is cited under `A-006`. Marker durability across tab and operating-system kills is unproven until `T-004`, and the benefit of stepping down is assumed.
  - fallback: If the marker cannot be written, the stage does not launch and `A-017` or `A-101` applies.
- A-106: An attempt that runs out of memory or dies, as rows 9 and 10 of the attempt-outcome table define, resumes from the last committed checkpoint at the next lower memory tier.
  - definition: This repeats until the stage completes or the minimum tier is reached.
  - decision: Recorded under `A-019`.
- A-109: An unfinished marker whose step is parametric compilation, image decoding, or exact boundary-representation export leads to that step's own outcome instead of a memory step-down.
  - definition: Rows 11 to 13 of the attempt-outcome table give the outcomes.
  - rejected-alternatives: Applying the memory rule to every death (hides compiler and decoder faults behind quality loss).
  - rationale: Crashes in third-party parsers and kernels depend on the input, not on the memory tier.
  - reopen-trigger: If most real inputs that killed such a step succeed when replayed at a lower memory tier.
  - evidence: `audit/arxiv-2412.14042.md` documents kernel crashes and leaks during parametric compilation.
- A-107: A stage that exhausts memory at the minimum tier on any backend but the CPU is retried once on the CPU backend at that tier.
  - definition: Rows 9 and 10 of the attempt-outcome table count as exhaustion.
  - rejected-alternatives: Halting at once (host memory may suffice where adapter memory did not); repeated retries (repeat the same failure); discarding the halted job (loses its committed stages).
  - reopen-trigger: If recorded CPU retries rarely succeed, or a host can enlarge a job's memory on request.
  - evidence: The benefit of the retry on real stages is unmeasured.
- A-108: A stage that exhausts memory with no retry left brings its job to a clean halt.
  - definition: A clean halt keeps the last committed checkpoint, never relaunches itself, and reports the failed stage's estimated peak at the minimum tier in bytes with its derivation. It offers export of completed intermediate geometry, labelled as non-printable diagnostic data and unitless on uncalibrated jobs, and of the job bundle (committed manifest plus artefacts) for a host with more memory. An imported bundle is untrusted input: its manifest must match the schema, its blobs their digests, and its weights the application's own trust anchor, and nothing in it is executed or used as a file path.
  - decision: Recorded under `A-107`.
- A-020: After GPU or neural-accelerator context loss, the stage resumes from its last committed checkpoint on a device re-acquired by a single attempt, or on the CPU backend if that attempt fails or the context is lost again.
  - definition: The single attempt is counted per stage. Completed tiles or views are reused only if they were durably committed at the same tier and precision with valid digest and fencing token.
  - rejected-alternatives: Unlimited re-acquisition (can loop on a faulty driver); immediate CPU fallback (slow after a transient reset).
  - rationale: One retry covers transient resets while bounding the work lost to a faulty device.
  - reopen-trigger: If recorded losses show that a second re-acquisition usually succeeds.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` records a browser device-loss bug that skipped remaining depth maps until a fix. It gives no evidence on native accelerators, submission abort, or re-acquisition.
  - fallback: An opaque error (one the backend adapter cannot classify as context loss) or a dispatch that the backend cannot abort ends the worker and continues on the CPU backend. A host without a terminable boundary retires the affected thread as in `A-021` and runs the CPU fallback outside it.
- A-110: No output of a submission that was in flight at context loss is ever committed.
  - definition: Every device acquisition gets a generation number that is never reused within the attempt. A submission carries the number it was made under, and its output is discarded unless that number is still current.
  - rejected-alternatives: Relying on the fencing token (row 8 of the attempt-outcome table continues the same attempt, so its token stays valid); relying on the device to drop lost work (a late completion can still arrive).
  - reopen-trigger: If every backend guarantees that a lost submission never completes.
  - evidence: No backend's behaviour after loss is evidenced here; tested by injected loss in `T-003`.
- A-021: On user cancellation or stage timeout, the active worker boundary has ended and its uncommitted buffers, handles, and scratch files are reclaimed before the stage and then its job are marked terminal.
  - definition: A boundary has ended when its exit is observed, or when termination was issued on a host that cannot observe exit. Rows 3 to 6 of the attempt-outcome table give the resulting states.
  - rejected-alternatives: Marking the job terminal at once and reclaiming later (starves the next job of memory); cooperative cancellation everywhere (a hung kernel never reaches a checkpoint).
  - reopen-trigger: If a host guarantees reclamation without ending the boundary.
  - evidence: [MDN `Worker.terminate()`](https://developer.mozilla.org/en-US/docs/Web/API/Worker/terminate) ([snapshot](http://web.archive.org/web/20261202035434/https://developer.mozilla.org/en-US/docs/Web/API/Worker/terminate)) states that a worker is stopped at once, and browsers give no exit event. Native process exit is observable by the parent; reclamation timing is untested until `T-004`.
  - fallback: A scratch file that cannot be deleted is quarantined and deleted once exit is observed or on restart. Where a stage runs in a thread that cannot be ended from outside, it checks for cancellation between work units at least every `cancel_interval_max`, and a thread that returns within that time has ended like any other boundary. One that does not is retired, which is the only case in which the terminal state is set before the boundary ends: its attempt's commits are rejected at once, it takes no further work, no other attempt reads its buffers or scratch files, both count as unreclaimed memory under `A-006`, and both are reclaimed when it returns or the process restarts.
- A-111: A stage that exceeds its time limit is timed out by a watchdog outside the stage's worker.
  - definition: Every heavy stage reports completed work units and is limited only by `heartbeat_timeout` of active time without newly completed work, so a slow host that keeps progressing is never stopped. The export stage reports none and has a deadline of active time instead: `brep_timeout` for an exact boundary-representation export and `stage_deadline` for a printable one. Each limit is configurable, and every timeout offers a rerun with a longer one.
  - rejected-alternatives: A timer inside the worker (a hung worker never fires it); a deadline on a stage that is still progressing (takes a capability from slow hosts instead of only slowing it); counting suspended time (times out healthy stages on wake).
  - reopen-trigger: If most recorded timeouts end stages that were still progressing.
- A-112: Time during which the host is suspended or the application is backgrounded does not count towards a stage timeout.
  - definition: Backgrounded means hidden or paused by a browser or mobile host. Native desktop applications use the fallback.
  - decision: Recorded under `A-111`.
  - evidence: [MDN Page Visibility API](https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API) ([snapshot](http://web.archive.org/web/20261222235545/https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API)) documents visibility events and timer throttling in background tabs. Background notices on mobile hosts are unverified until `T-004`.
  - fallback: Where suspension cannot be detected, any gap between two watchdog ticks counts as at most one `watchdog_tick`.
- A-035: A reply or commit that carries a superseded, cancelled, or timed-out attempt's fencing token is rejected.
  - definition: Tokens increase strictly per job and are persisted before each attempt starts, including every export attempt. Only the orchestrator commits manifests; workers hand it their digests.
  - rejected-alternatives: Timestamps (clocks can repeat or go backwards); trusting worker termination alone (replies already queued still arrive); letting each worker commit its own results (every worker would need the token check and the job lock).
  - rationale: Delayed replies race with cancellation and retries, and only a durable monotonic token orders them.
  - reopen-trigger: If a supported host cannot persist the token before launch.
- A-113: At most one orchestrator instance owns a job at a time.
  - definition: Ownership is an exclusive lock that the host releases when the instance ends. Another instance opens the job read-only and acts on an unfinished marker only after acquiring the lock.
  - rejected-alternatives: Lease files with expiry times (a suspended owner can wake after its lease expired).
  - rationale: Without ownership, a second instance would treat a live attempt as a crashed one.
  - reopen-trigger: If a supported host offers no lock that is released on process death.
  - evidence: [MDN Web Locks API](https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API) ([snapshot](http://web.archive.org/web/20261221131644/https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API)) gives origin-wide exclusive locks. Release on tab or process death is tested in `T-004`.
  - fallback: Where no such lock exists, a second instance stays read-only until the user confirms that the first has closed.
- A-052: Before it marks a stage `timed-out` or `cancelled`, the orchestrator adopts any digest-valid commit of the stage's complete final output made under the active attempt's token.
  - definition: Adoption and token retirement are one atomic manifest update. A partial commit of tiles or views does not complete a stage.
  - rejected-alternatives: Discarding the commit (repeats finished work); adopting partial commits as well (a stage would pass with regions missing).
  - reopen-trigger: If a supported store cannot make adoption and token retirement one update.
  - evidence: As for `A-018`.
- A-022: The ingestion stage marks every unreadable, unsupported, or over-bound image `rejected` before allocating its pixel buffer.
  - definition: The supported encodings are the set declared in `T-005`, decoded by the same code on every target. Over-bound means above `image_bytes_max` or `image_pixels_max`. Corruption that shows only during decoding also marks the image `rejected` and releases its buffer.
  - rejected-alternatives: Using each platform's own decoders (the accepted set and the decoded pixels would differ between targets, against `A-001` and `A-077`); starting to decode and handling the failure (an oversized header can exhaust memory first).
  - rationale: One set with one decoder gives every target the same inputs.
  - reopen-trigger: If a further encoding gains a decoder that passes the licence gate in a default build and compiles for every target.
  - evidence: User photo sets mix corrupt files, unsupported encodings, and oversized images, and headers state dimensions before decoding. HEIC, which phones commonly write, stays outside the set until such a decoder is found; users convert those files first.
- A-114: No rejected, crashing, or metadata-poor image causes another valid image in its batch to be dropped.
  - rejected-alternatives: Failing the whole batch (loses good photographs to one bad file); retrying every faulting image at a lower tier (a corrupt file faults again).
  - rationale: A decoder fault depends on the file that caused it.
  - reopen-trigger: If most images rejected by a decoder fault decode when submitted again.
  - evidence: Decoder isolation is unverified until `T-005`.
  - fallback: Each image is decoded in an isolated decoder that is restarted after a fault. Where the host cannot isolate a decoder, it runs in a thread: a fault that the orchestrator survives still follows row 14 of the attempt-outcome table, with a hung thread retired as in `A-021`, and row 12 retries the suspect image alone after a process death and rejects it only if the process dies again. An image rejected for time or memory can be submitted again under a longer limit or with more memory free.
- A-046: The ingestion stage marks an accepted image that lacks lens or scale metadata `uncalibrated`.
  - rejected-alternatives: Rejecting such images (most shared photographs lack metadata); assuming a default lens (gives false scale).
  - reopen-trigger: If a cleared estimator recovers lens and scale from pixels within `scale_error_max`.
  - evidence: Messaging and social applications routinely strip lens metadata from usable photographs.
- A-047: A batch with no valid image ends in a diagnosed failure that names every submitted input with its own rejection reason.
  - rejected-alternatives: A single generic error (does not tell the user which file to replace).
  - reopen-trigger: If batches grow too large to list.
  - evidence: Continuing without an accepted image would only produce misleading downstream errors.
- A-023: Every failed parametric compilation surfaces a diagnostic that states the failure reason.
  - definition: Failure means an error, crash, or timeout; an empty solid; a volume below `volume_min`; a non-finite coordinate; extents beyond `build_volume` on a calibrated job; a failed topological gate; or a partial solid, in which any declared feature failed, is missing, or had no geometric effect above `volume_min`. When the compiler reports an error on a declared feature, or the per-feature check flags one, the diagnostic names that feature and its operation. Otherwise it names the last attempted step.
  - rejected-alternatives: Exporting a partial solid with a warning (functional parts would silently miss features).
  - rationale: Parametric output is used for parts that must fit, so a user needs to know which feature failed.
  - reopen-trigger: If real-photo compilation failure falls below `cad_invalid_max` on every route.
  - evidence: `audit/arxiv-2410.03417.md` (34.7% real-photo invalidity), `audit/arxiv-2608.30617.md` (48.72%), and `audit/arxiv-2609.34494.md` (23% even on synthetic input after reinforcement learning).
- A-115: The parametric stage makes at most `repair_retries_max` grammar-constrained repair retries per compilation before it reports failure.
  - definition: Each retry gives the compiler's error to the component that produced the representation. Every retry, its error, and its result are recorded in the compile report artefact.
  - rejected-alternatives: No retry (a single repairable error ends the job); retrying until success (an input that cannot compile never stops).
  - rationale: A fixed limit bounds the wait before the user sees the reason for failure.
  - reopen-trigger: If recorded retries show that a further one often succeeds, or that the last allowed one almost never does.
  - evidence: `audit/arxiv-2609.34494.md` supports retry loops in principle; the limit is an unvalidated default until real decoder output is measured in `T-009`.
- A-116: The result of a failed parametric compilation is never exported or repaired as geometry.
  - rejected-alternatives: Repairing the failed result as an organic solid (would erase the features that make the part functional); exporting it marked as a draft (the mark is lost once it is sliced).
  - reopen-trigger: If a repair can show that every declared feature survived it.
  - evidence: Solidifying repair would erase the exact features that make the part functional.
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
  - rejected-alternatives: Trusting digests served by the registry (a compromised registry can serve a matching pair); caching first and verifying later.
  - rationale: Captive networks and outages are common in workshops, and a poisoned cache would outlive them.
  - reopen-trigger: If the application adopts signed registry metadata whose key is part of the trust anchor.
  - evidence: [MDN `Request.cache`](https://developer.mozilla.org/en-US/docs/Web/API/Request/cache) ([snapshot](http://web.archive.org/web/20261216223020/https://developer.mozilla.org/en-US/docs/Web/API/Request/cache)) documents that `no-store` neither reads nor updates the browser cache. Native client cache behaviour is unverified until `T-008`.
  - fallback: Where a platform cache cannot be bypassed, downloads use an HTTP client that has no cache.
- A-118: A failed weight download is retried only on the user's action, from a queue that survives relaunch.
  - rejected-alternatives: Automatic retry loops (waste metered connections and hide outages).
  - rationale: Only the user knows whether the connection is worth using now.
  - reopen-trigger: If hosts report reliably that a connection is unmetered.
  - evidence: The queue is stored in the job store.
  - fallback: Queue writes follow `A-018`, `A-017`, and `A-045`.
- A-053: Without network access, every route whose own weights and inputs are stored locally still completes.
  - rejected-alternatives: Requiring a connection to start or finish a job (every stage runs locally, so nothing in it needs one).
  - rationale: A design addition, not a separate user requirement: it follows from running the whole pipeline in the browser and in an installed application.
  - reopen-trigger: If a stage gains a component that can only run remotely.
  - evidence: Stages read only stored artefacts (`A-039`), so they need no connection once their inputs are present; tested with networking disabled in `T-008`.
  - fallback: A cached weight that proves unreadable or evicted while offline counts as missing.
- A-119: A job that no locally available route can serve because weights are missing ends in a resumable `missing-weights` state.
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

    System(i2p, "Image-to-3D Printable System", "Runs identically in desktop browsers, mobile browsers, and native apps to generate verified organic or parametric printable solids (A-001, A-002, A-005, A-008, A-033)")

    System_Ext(registry, "Model Weight Registry", "Serves licence-cleared weights on demand, verified against shipped digests (A-014, A-024)")
    System_Ext(sensors, "Optional Native Capture Sensors", "Provides optional depth priors, usable for scale only when qualified, and pose-only camera priors (A-038, A-090)")
    System_Ext(slicer, "3D Printer Slicer or CAD Tool", "Consumes gated solids, printability reports, and optional exact CAD exports (A-012, A-013, A-083)")

    Rel(maker, i2p, "Submits photos, selects mode, enters scale measurement, inspects printability report")
    Rel(mlEng, i2p, "Publishes contract-compliant stage modules and provenance manifests")
    Rel(i2p, registry, "Downloads missing UK/EU-clean weight artefacts for local caching")
    Rel(sensors, i2p, "Supplies optional depth priors (A-090) and pose-only camera priors (A-038)")
    Rel(i2p, slicer, "Exports verified watertight solid geometry, printability diagnostics, and optional B-rep CAD")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Technology-Specific Realisation

Replacing any choice below leaves the claims above intact.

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
- A-026: Wherever the host's GPU is usable, every compute kernel that no native backend takes runs on it as WGSL through `wgpu` 31.0.1.
  - definition: Usable is the converse of unusable under `A-002`. Compute kernels are those behind `ComputeBackend`: every neural operator, and the matching and depth kernels of the dense route. Browser hosts have no native backend, so there all of them run on the GPU. The CPU runs that `A-020`, `A-037`, `A-066`, and `A-107` allow are the only exceptions.
  - rejected-alternatives: ONNX Runtime Web default operators on every target (no sparse 3D convolution, naive `Conv3d`, patchy `grid_sample`, 32-bit WebAssembly only); direct WebGPU bindings (duplicate the native abstraction that `wgpu` provides); WebGL2 (no general compute shaders or storage buffers); WebNN (uneven browser availability for sparse 3D and custom attention); Burn or Candle unmodified (design judgement, not evaluated: no evidence yet that either supports the fused sparse-3D and tiled INT4 kernels needed here).
  - rationale: One portable GPU floor serves desktop and mobile browsers and native hosts without a separate shader pipeline per platform.
  - reopen-trigger: If ONNX Runtime Web ships 64-bit WebAssembly plus fused sparse-3D and tiled-attention kernels that run the `T-003` workload at least as fast as these on every browser engine; if Burn or Candle runs those kernels within the parity tolerances; or if the browser compute module exceeds `gpu_bundle_max`.
  - evidence: The crates.io record for [`wgpu` 31.0.1](https://crates.io/api/v1/crates/wgpu/31.0.1) (no snapshot available) gives its MIT OR Apache-2.0 licence; see also its [documentation](https://docs.rs/wgpu/31.0.1/wgpu/) (no snapshot available). [ONNX Runtime PR 25181](https://github.com/microsoft/onnxruntime/pull/25181) ([snapshot](https://web.archive.org/web/20261222155209/https://github.com/microsoft/onnxruntime/pull/25181)) removed incomplete 64-bit builds. [WebNN implementation status](https://webmachinelearning.github.io/webnn-status/) ([snapshot](http://web.archive.org/web/20261205214301/https://webmachinelearning.github.io/webnn-status/)) shows its browser coverage. Bundle size and mobile browser behaviour are unmeasured until `T-003`.
  - fallback: Where WebAssembly SIMD or shared-memory threads are missing, CPU kernels run scalar and single-threaded.
- A-124: Before dispatch, the portable backend requests the adapter's buffer and binding limits and plans every allocation within the granted values.
  - rejected-alternatives: Assuming the default limits (wastes capable adapters and still fails on lesser ones); requesting the adapter's maximum without planning for less (fails when it grants less).
  - reopen-trigger: If the specification guarantees one fixed limit on every adapter.
  - evidence: The [WebGPU specification](https://www.w3.org/TR/webgpu/) ([snapshot](https://web.archive.org/web/20261222154614/https://www.w3.org/TR/webgpu/)) defaults `maxBufferSize` to 256 MiB and `maxStorageBufferBindingSize` to 128 MiB, and [web3dsurvey](https://web3dsurvey.com/webgpu/limits/maxStorageBufferBindingSize) ([snapshot](https://web.archive.org/web/20261222154704/https://web3dsurvey.com/webgpu/limits/maxStorageBufferBindingSize)) shows 41% of Android and 82% of iOS reports reaching 1 GiB.
  - fallback: An adapter whose limits fall below `tile_min` is unusable under `A-002`.
- A-125: The portable backend widens FP16 weights to FP32 per tile whenever the adapter lacks `shader-f16`.
  - rejected-alternatives: Widening the whole model at load (doubles its memory); refusing adapters without the feature (drops them to the CPU).
  - reopen-trigger: If every supported adapter offers `shader-f16`.
  - evidence: [web3dsurvey](https://web3dsurvey.com/webgpu/features/shader-f16) ([snapshot](https://web.archive.org/web/20261222160302/https://web3dsurvey.com/webgpu/features/shader-f16)) reports about 94% availability.
- A-126: In a mobile browser, every intermediate tensor chunk is smaller than `mobile_chunk_max`.
  - definition: A mobile browser is one on an iOS, iPadOS, or Android host, detected without relying on a user agent that may request desktop sites. A browser whose host class cannot be determined counts as mobile. The rule holds whether or not `shader-f16` is present. Installed applications plan from the granted limits and from `A-075` or `A-121` instead.
  - rejected-alternatives: Sizing chunks from each adapter's granted binding limit (that limit says nothing about free memory, and a phone that grants 1 GiB can still end the tab); one chunk size for every host (slows desktops, and holds installed mobile applications to the browser floor).
  - rationale: A fixed bound is safe before any device has been measured.
  - reopen-trigger: If device records show that a larger chunk fits on every mobile class, or that this one fails on any.
  - evidence: The bound is half the default binding limit cited under `A-124`, so several tile buffers fit beside runtime overhead. Device measurements that contradict it revise the value.
- A-056: Native builds dispatch every kernel that the selected native backend implements through the shared `ComputeBackend` trait.
  - definition: Each kernel goes to the first enabled backend that registers it: the neural-accelerator path, the native GPU backend, `wgpu` on the GPU, then the CPU backend.
  - rejected-alternatives: Running native builds only through `wgpu`; separate per-vendor inference paths (break stage replaceability under `A-007`).
  - rationale: Native backends can use matrix units and neural accelerators directly while one contract keeps results comparable under `A-037`.
  - reopen-trigger: If `wgpu` on native hosts matches native kernels on the `T-003` workload.
  - evidence: The vendor interfaces are documented under `A-128` and `A-129`. No dispatch has been built.
  - fallback: Where a native backend is unavailable or fails to initialise, use `wgpu`, then the CPU backend.
- A-127: `ComputeBackend` signatures expose no vendor-specific type.
  - rejected-alternatives: Exposing vendor handles through the trait (ties callers to one backend and breaks `A-007`).
  - reopen-trigger: If a required kernel cannot be expressed without a vendor type.
  - evidence: Checked over all Cargo features by a source rule proven with an injected violation in `T-003`.
- A-128: Every native platform family ships its required native GPU backend.
  - definition: The required backends are Metal with MPS on Apple platforms, CUDA or Vulkan on desktop Linux and Windows, and Vulkan on Android. Vulkan is bound through `ash`. The CUDA backend loads only the interface that the user's NVIDIA driver installs, and ships no NVIDIA library. TensorRT is deferred until profiling shows that CUDA misses its workload targets.
  - rejected-alternatives: `wgpu` alone on native hosts (cannot reach vendor matrix units); bundling NVIDIA runtime libraries (NVIDIA may terminate their licence, so `A-034` rejects them); TensorRT now (another proprietary runtime with no measured need).
  - rationale: Each platform family has one interface that reaches its GPU matrix units.
  - reopen-trigger: If a required backend misses `override_ratio_max` on every host of its family.
  - evidence: [Apple Metal](https://developer.apple.com/metal/) ([snapshot](http://web.archive.org/web/20261222091141/https://developer.apple.com/metal/)), [CUDA Toolkit EULA](https://docs.nvidia.com/cuda/eula/index.html) ([snapshot](http://web.archive.org/web/20261221183010/https://docs.nvidia.com/cuda/eula/index.html)), [`ash`](https://github.com/ash-rs/ash) (`0.38.0+1.3.281`, MIT OR Apache-2.0, [snapshot](http://web.archive.org/web/20260629180204/https://github.com/ash-rs/ash)), and [Vulkan](https://www.vulkan.org/) ([snapshot](http://web.archive.org/web/20261221144205/https://www.vulkan.org/)).
- A-129: Every native platform family ships one neural-accelerator execution path, used where the host exposes such an accelerator.
  - definition: The paths are Core ML on Apple platforms, LiteRT delegates on Android, Windows ML on Windows, and OpenVINO on Linux. Each implements `ComputeBackend` and passes the same contract tests as the GPU backends. Core ML belongs to the operating system, and on Windows the path calls the shared Windows ML system package that the user has installed, so both runtimes are host-provided under `A-034`; the application names a missing package but never installs it. It is reached from Rust through bindings that `windows-bindgen` generates from the package's metadata, and joined to the process by the package manifest or, on Windows 11, by the operating system's dynamic-dependency call, so no Microsoft file is bundled. OpenVINO is bundled under Apache-2.0. So is LiteRT, built from source without its CPU kernels, which compile in Eigen (`MPL-2.0`, banned by `A-098`), so it only passes graphs to an accelerator plug-in. A vendor plug-in for either is used only where the host supplies it.
  - rejected-alternatives: Deferring neural accelerators outside Apple platforms (the user's native requirement names them); NNAPI (deprecated in Android 15) and DirectML (in sustained engineering, with new work moved to Windows ML) as the long-term paths; LiteRT from Google Play services (host-provided, but [its guide](https://ai.google.dev/edge/litert/android/play_services), [snapshot](http://web.archive.org/web/20260510173436/https://ai.google.dev/edge/litert/android/play_services), sends applications that need a neural accelerator to the bundled runtime).
  - rationale: The native requirement names neural accelerators, so a GPU-only minimum on Android, Windows, and Linux would silently narrow it.
  - reopen-trigger: If a vendor retires one of these runtimes or a licence change makes it undistributable.
  - evidence: [Core ML](https://developer.apple.com/documentation/coreml) ([snapshot](http://web.archive.org/web/20261216214612/https://developer.apple.com/documentation/coreml)); [NNAPI migration guide](https://developer.android.com/ndk/guides/neuralnetworks/migration-guide) ([snapshot](http://web.archive.org/web/20261221144725/https://developer.android.com/ndk/guides/neuralnetworks/migration-guide)); [LiteRT](https://github.com/google-ai-edge/LiteRT) (Apache-2.0, [snapshot](http://web.archive.org/web/20261212043434/https://github.com/google-ai-edge/LiteRT)); [DirectML status](https://learn.microsoft.com/en-us/windows/ai/directml/dml) ([snapshot](http://web.archive.org/web/20261213181138/https://learn.microsoft.com/en-us/windows/ai/directml/dml)); [Windows ML](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/overview) ([snapshot](http://web.archive.org/web/20261222055436/https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/overview)); [Windows ML deployment modes](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/distributing-your-app) ([snapshot](http://web.archive.org/web/20261125070456/https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/distributing-your-app)); [OpenVINO](https://github.com/openvinotoolkit/openvino) (Apache-2.0, [snapshot](http://web.archive.org/web/20261208121107/https://github.com/openvinotoolkit/openvino)). None has been run here. The deployment page offers the shared package to C++/WinRT but not to plain C or C++. A [`windows-rs` issue](https://github.com/microsoft/windows-rs/issues/3863) (no snapshot available) describes generating the Windows ML bindings with `windows-bindgen`, and [`TryCreatePackageDependency`](https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-trycreatepackagedependency) ([snapshot](http://web.archive.org/web/20250819235659/https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-trycreatepackagedependency)) needs Windows 11. The licence in the [`Microsoft.Windows.AI.MachineLearning` 2.6.93 package](https://www.nuget.org/packages/Microsoft.Windows.AI.MachineLearning/2.6.93) (no snapshot available) permits redistribution but grants no right to modify, so a bundled runtime would fail `A-034`. The route has not been run from Rust.
  - fallback: Where no accelerator hardware is available to test, the path runs on its runtime's CPU device, or for LiteRT on a test plug-in, and stays unadvertised under `A-120`. An Eigen-free LiteRT build has not been tried: if it fails, Android ships without LiteRT, reports its neural path as withheld, and runs those kernels on the Vulkan or CPU backend until a permissively licensed runtime passes the contract tests. Where a host lacks the runtime, or the accelerator lacks a kernel, the GPU or CPU backend runs instead. The same applies if the shared Windows package cannot be called from Rust, and on older Windows versions to an application installed without a package manifest.
- A-057: The `wgpu` and CPU SIMD backends execute versioned block-wise INT4 and INT8 weights and FP16 weights tile by tile, without widening a whole model.
  - definition: One project format holds all three precisions: a header with the format version, then each tensor in FP16 or in INT4 or INT8 blocks with their scales, laid out so that a tile can be read alone.
  - rejected-alternatives: Widening INT4 or INT8 weights to FP32 at load (exceeds mobile memory); an existing container (GGUF blocks follow matrix rows rather than sparse 3D tiles, ONNX ties weights to one runtime's operators, and `safetensors` defines no block-quantised layout; design judgements); leaving INT8 Phase 1 checkpoints unsupported.
  - rationale: Per-tile dequantisation fits compact custom tiers and INT8 Phase 1 checkpoints inside mobile memory.
  - reopen-trigger: If per-tile dequantisation falls below `dequant_ratio_min` or breaches the parity tolerances on a mobile adapter class, or an existing container can hold these tiles.
  - evidence: INT4 and INT8 per-tile kernels are unmeasured here. `notes/Browser and On-Device 3D Models.md` reports naive int8 and int4 quality failures in a native-runtime ONNX port of TripoSG, and slower weight-only quantisation of Step1X-3D on a desktop GPU; neither was measured in a browser.
  - fallback: Where an INT4 or INT8 kernel fails its gate on a backend, the same model runs from FP16 weights, widened per tile where needed, at a lower governor tier. For a weight published only in a quantised form, the build writes the FP16 form by dequantising it.
- A-130: Every backend rejects a weight file with an incompatible format version before executing it.
  - rejected-alternatives: Converting old files at load (needs memory for two copies and a converter for each version).
  - reopen-trigger: If a published checkpoint can no longer be re-exported.
  - evidence: The format header carries its version; tested in `T-003`.
- A-027: Browser hosts store artefact data through Origin Private File System synchronous access handles, or as chunked IndexedDB blobs where those handles are unavailable.
  - definition: In both cases the job manifest lives in IndexedDB, and one strict-durability transaction publishes staged data. Unavailable means that the interface is absent or that creating a handle is refused.
  - rejected-alternatives: `localStorage` or whole in-memory blobs (too small, or exhaust tab memory).
  - rationale: Synchronous handles are fast and seekable, and IndexedDB covers every other browser context.
  - reopen-trigger: If a supported browser drops synchronous handles, or IndexedDB quotas prove too small for jobs at the `balanced` tiers.
  - evidence: [MDN `FileSystemSyncAccessHandle`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemSyncAccessHandle) ([snapshot](http://web.archive.org/web/20261212140229/https://developer.mozilla.org/en-US/docs/Web/API/FileSystemSyncAccessHandle)) documents the dedicated-worker and secure-context conditions. [ONNX Runtime large models](https://onnxruntime.ai/docs/tutorials/web/large-models.html) ([snapshot](https://web.archive.org/web/20261222154642/https://onnxruntime.ai/docs/tutorials/web/large-models.html)) documents the 4 GiB WebAssembly and roughly 2 GiB `ArrayBuffer` limits that force chunking. [MDN `StorageManager.persist()`](https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/persist) ([snapshot](http://web.archive.org/web/20261220195925/https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/persist)) notes that browsers may refuse persistence.
  - fallback: The application requests persistent storage before the first job, tells the user when it is refused, and then relies on `A-045`.
- A-131: Native hosts write artefacts through error-returning file calls into physically preallocated files.
  - rejected-alternatives: Writable memory mapping (a full disk or truncated file kills the process instead of returning an error); extending files as they are written (a multi-gigabyte artefact fails near its end, after its stage has done the work).
  - rationale: Reserving the space first turns a full disk into an error before any data is written.
  - reopen-trigger: If a supported platform offers mapped writes that report capacity errors, or preallocation costs more time than late failures lose.
  - evidence: [`posix_fallocate`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/posix_fallocate.html) ([snapshot](http://web.archive.org/web/20260730161535/https://pubs.opengroup.org/onlinepubs/9799919799/functions/posix_fallocate.html)), [Apple `fcntl` preallocation](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html) ([snapshot](http://web.archive.org/web/20261214213519/https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html)), and [Windows `SetFileInformationByHandle`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle) ([snapshot](http://web.archive.org/web/20261206120654/https://learn.microsoft.com/en-us/windows/win32/api/FileAPI/nf-fileapi-setfileinformationbyhandle)).
  - fallback: Where a file system cannot preallocate, writes still return capacity errors and `A-017` applies.
- A-132: Native hosts memory-map only committed artefacts, read-only, in application-private storage that no other process can truncate.
  - definition: A committed artefact on removable, networked, or user-visible storage, or one whose job this instance does not own, is read through error-returning calls and never mapped.
  - rejected-alternatives: Mapping any file and recovering from the fault (needs process-wide handlers that differ per platform).
  - rationale: Reading past the end of a truncated file is fatal, so only files that cannot shrink are mapped.
  - reopen-trigger: If mapped reads miss `override_ratio_max` against error-returning reads on every native host.
  - evidence: [Linux `mmap`](https://man7.org/linux/man-pages/man2/mmap.2.html) ([snapshot](http://web.archive.org/web/20261220235223/https://man7.org/linux/man-pages/man2/mmap.2.html)) documents `SIGBUS` beyond the end of a file, and [Windows file views](https://learn.microsoft.com/en-us/windows/win32/memory/reading-and-writing-from-a-file-view) ([snapshot](http://web.archive.org/web/20260903030141/https://learn.microsoft.com/en-us/windows/win32/memory/reading-and-writing-from-a-file-view)) document `EXCEPTION_IN_PAGE_ERROR` when the backing store fails.
- A-058: Browser hosts run each heavy stage in a disposable Web Worker that is terminated when the stage exits.
  - rejected-alternatives: One long-lived worker for all stages (retains fragmented heaps).
  - rationale: Ending the worker is the only heap reclamation a browser page can request.
  - reopen-trigger: If browsers ship a memory-reclaiming worker reset.
  - evidence: The termination semantics are cited under `A-021`. How soon each engine returns the memory is unmeasured.
  - fallback: Unreclaimed memory counts in the next stage's estimate (`A-079`).
- A-133: Native hosts run each heavy stage in a disposable helper process wherever the host sandbox permits one.
  - definition: A host permits one when it can launch a bundled helper whose memory limit is known to hold a heavy stage. From version 26 iOS can launch an application's own extension in a new process, but that extension's memory limit is unmeasured, so every iOS version counts as not permitting one until a device record (`A-120`) shows the limit. Such a host uses in-process threads under the `A-006` fallback.
  - rejected-alternatives: Requiring helper processes on every host (some mobile sandboxes forbid them); using an iOS extension process without a record (one that passes an unknown limit is killed in mid-stage).
  - rationale: Process exit reclaims memory and contains native crashes.
  - reopen-trigger: If every supported host permits helper processes, or a device record shows that an iOS extension holds a heavy stage or the exact kernel.
  - evidence: [Apple `AppExtensionProcess`](https://developer.apple.com/documentation/extensionfoundation/appextensionprocess) ([snapshot](http://web.archive.org/web/20261104010336/https://developer.apple.com/documentation/extensionfoundation/appextensionprocess)), which creates a new process on iOS 26.0 and later, [Apple App Sandbox](https://developer.apple.com/documentation/security/app-sandbox) ([snapshot](http://web.archive.org/web/20261205143127/https://developer.apple.com/documentation/security/app-sandbox)), [Android services](https://developer.android.com/guide/components/services) ([snapshot](http://web.archive.org/web/20231202231927/https://developer.android.com/guide/components/services)), and [Android SELinux](https://source.android.com/docs/security/features/selinux) ([snapshot](http://web.archive.org/web/20261220215156/https://source.android.com/docs/security/features/selinux)).
- A-059: Every persistent-data digest is SHA-256.
  - definition: Browser hosts compute it with Web Crypto `SubtleCrypto.digest()` and native hosts with a native implementation, behind one digest trait.
  - rejected-alternatives: Non-cryptographic hashes such as xxHash (no collision resistance against hostile downloads); BLAKE3 (no Web Crypto support); SHA-512 (longer keys without need).
  - rationale: SHA-256 is built into every target and standard audit tooling.
  - reopen-trigger: If digest work exceeds `hash_share_max` of stage I/O time, or SHA-256 collision resistance is broken.
  - evidence: [MDN `SubtleCrypto.digest()`](https://developer.mozilla.org/en-US/docs/Web/API/SubtleCrypto/digest) ([snapshot](http://web.archive.org/web/20261221081131/https://developer.mozilla.org/en-US/docs/Web/API/SubtleCrypto/digest)) documents SHA-256 support, the secure-context condition, and the lack of streaming input.
- A-134: Every payload larger than `store_chunk_max` is stored in chunks no larger than it, each with its own digest in the manifest.
  - rejected-alternatives: One digest per payload (`A-059` hashes in one shot, so the whole payload would sit in memory).
  - reopen-trigger: If every host's digest interface accepts streaming input.

### Solid Geometry, Parametric Kernels, and Export

- A-028: Default solid Booleans use `manifold-3d` 4.0.0 (Apache-2.0) through adapter crates outside the pure core.
  - definition: Browsers load its 0.57 MiB WebAssembly module and native builds link the upstream `manifold` C++ library. Together with the `A-135` offset module, the uncompressed browser payload stays within `kernel_payload_max`.
  - rejected-alternatives: `@jscad/modeling` (pure JavaScript, less robust on complex meshes, and outside Rust under `A-025`); `manifold-rust` (not yet shown to pass the same fixtures, kept as a build fallback).
  - rationale: It is the smallest audited permissive kernel that guarantees manifold Boolean output, and it runs on every target.
  - reopen-trigger: If a Rust kernel with no copyleft obligation passes the same fixtures at no larger size.
  - evidence: `audit/browser-cad-kernels-n2.md`, [`elalish/manifold`](https://github.com/elalish/manifold) ([snapshot](http://web.archive.org/web/20261222154920/https://github.com/elalish/manifold)), and the [`manifold-3d` package](https://www.npmjs.com/package/manifold-3d) ([snapshot](http://web.archive.org/web/20261222155738/https://www.npmjs.com/package/manifold-3d)). Mobile C++ builds are unproven until `T-006`.
  - fallback: If the C++ library fails a target build, that target uses `manifold-rust` once it passes `T-002` and the same fixtures, or a clean-room Rust kernel.
- A-135: Default 2D offsetting and polygon Booleans use `Clipper2` (`BSL-1.0`) through adapter crates outside the pure core.
  - definition: Browsers load `clipper2z.wasm` (0.20 MiB, excluding its loader) from `clipper2-wasm` 0.4.0. Native builds vendor `Clipper2_2.0.1`, the last release of the original, now archived, repository.
  - rejected-alternatives: the 2D offsetting inside `manifold-3d` (ties contour work to the Boolean kernel, so neither could be replaced alone under `A-007`); `clipper2-ts` 3.0.1 (duplicates geometry outside Rust under `A-025`); `Clipper2` 3.0.0 from the continuation at `PolyClipping/Clipper2` (no browser package of it was audited, and both builds should share one major version); `clipper2-rust` 2.0.4 (`BSL-1.0`, a Rust port of 3.0.0 whose claimed equal output has not been checked here), `i_overlay` 9.5.0, and `cavalier_contours` 0.9.0 (both MIT OR Apache-2.0, with other offset algorithms and no comparison with `Clipper2` here).
  - rationale: It is small, permissive, and the only audited stand-alone offsetter with a WebAssembly build, and the archived release is complete enough to vendor and patch.
  - reopen-trigger: If `clipper2-rust` or another Rust offsetter passes the `T-006` offset fixtures on every target, or a defect in the vendored release cannot be patched locally.
  - evidence: `audit/browser-cad-kernels-n2.md`, [`Clipper2_2.0.1`](https://github.com/AngusJohnson/Clipper2/releases/tag/Clipper2_2.0.1) ([snapshot](http://web.archive.org/web/20260807122432/https://github.com/AngusJohnson/Clipper2/releases/tag/Clipper2_2.0.1)), the archived [repository](https://github.com/AngusJohnson/Clipper2) (its latest snapshot predates the archiving), its [continuation](https://github.com/PolyClipping/Clipper2) (no snapshot available), the crates.io records for [`clipper2-rust`](https://crates.io/crates/clipper2-rust) (no snapshot available), [`i_overlay`](https://crates.io/crates/i_overlay) ([snapshot](http://web.archive.org/web/20261127074425/https://crates.io/crates/i_overlay)), and [`cavalier_contours`](https://crates.io/crates/cavalier_contours) ([snapshot](http://web.archive.org/web/20260817163131/https://crates.io/crates/cavalier_contours)) read on 24 December 2026, and the [`clipper2-wasm` 0.4.0 registry record](https://registry.npmjs.org/clipper2-wasm/0.4.0) (no snapshot available).
  - fallback: If a target cannot build the C++ library, that target uses `clipper2-rust` once it passes `T-002` and the same fixtures.
- A-060: 2D contour vectorisation uses a clean-room Rust Marching Squares tracer in `crates/cad-ir`.
  - definition: Clean-room means that a committed provenance record names the sources consulted and confirms that none was copyleft code.
  - rejected-alternatives: `esm-potrace-wasm` (GPL-2.0); `imagetracerjs` 1.2.6 (JavaScript only, outside Rust under `A-025`); OpenCV.js `findContours` (Apache-2.0, but a 12.68 MiB payload for contour extraction alone).
  - rationale: The algorithm is small, and owning it avoids both copyleft and a disproportionate payload.
  - reopen-trigger: If the tracer fails a contour fixture that `imagetracerjs` passes.
  - evidence: `audit/browser-cad-kernels-n2.md` records the GPL-2.0 trap and suggests a small custom Marching Squares or Moore-Neighbour tracer as a permissive option.
- A-136: The contour tracer's output for one raster is byte-identical across repeat runs, `wasm32`, and native builds.
  - rejected-alternatives: Floating-point interpolation (may differ in the last bit between instruction sets).
  - reopen-trigger: If fixed-point precision limits a contour fixture.
  - evidence: The tracer works on integer pixel coordinates with fixed-point interpolation, so no instruction-set difference applies; unverified until `T-007`.
- A-061: Printable 3MF and binary STL files are written by Rust code in `crates/solid-engine` using `zip` 9.10.1 and `quick-xml` 0.43.0.
  - rejected-alternatives: `@jscad/3mf-serializer` and `@jscad/stl-serializer` (JavaScript only, outside Rust under `A-025`).
  - rationale: One writer gives the same files on every target.
  - reopen-trigger: If either crate gains a disallowed dependency, or a smaller permissive crate passes the same round-trip fixtures.
  - evidence: [3MF specification](https://3mf.io/specification/) ([snapshot](http://web.archive.org/web/20260114103806/https://3mf.io/specification/)), [3MF core](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md) ([snapshot](http://web.archive.org/web/20261116001140/https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md)), [STL format](https://www.loc.gov/preservation/digital/formats/fdd/fdd000504.shtml) ([snapshot](http://web.archive.org/web/20261213055303/https://www.loc.gov/preservation/digital/formats/fdd/fdd000504.shtml)), and the crates.io records for [`zip` 9.10.1](https://crates.io/api/v1/crates/zip/9.10.1) and [`quick-xml` 0.43.0](https://crates.io/api/v1/crates/quick-xml/0.43.0) (no snapshots available). No `wasm32`, iOS, or Android build of either crate has been run.
  - fallback: If either crate fails a target build, a clean-room Rust writer emits uncompressed stored-entry 3MF containers and their XML.
- A-142: Serialising the same mesh yields byte-identical 3MF and STL files across repeat runs and targets.
  - definition: Archive timestamps, entry order, and number formatting are fixed. Geometry computed separately on two targets need only agree within the parity tolerance manifest.
  - rejected-alternatives: Comparing files by parsed content only (gives no stable digest for the sidecar or for comparing targets).
  - reopen-trigger: If a format requires a field that must vary, such as a creation time.
  - evidence: Unverified until `T-006`.
- A-141: Every solid export carries its `A-040` tags in a sidecar provenance manifest bound to the exported file's digest.
  - definition: Tags are keyed by facet index in a printable file, and by the position of each face among the faces listed in an exact file.
  - rejected-alternatives: Encoding tags in STL attribute bytes (no standard meaning, and slicers discard them); encoding them as STEP colours or names (readers rewrite or drop these).
  - rationale: Binary STL has no provenance field, so one sidecar serves every format alike.
  - reopen-trigger: If the export formats gain a standard provenance field.
  - evidence: The STL format page cited under `A-061` shows its fixed per-facet record. Matching the faces of an exact file after it is read back is unverified until `T-007`.
  - fallback: A face of an exact file that matches no tagged face within `edge_min`, or several with different tags, is tagged `inferred`.
- A-137: Self-intersection detection is an exhaustive clean-room Rust test in `crates/solid-engine`.
  - definition: Every pair of facets whose bounds overlap is tested with exact predicates. Constrained hosts process pairs in smaller batches and never sample.
  - rejected-alternatives: Testing a sample of pairs on constrained hosts (can miss a defect); third-party C++ checkers (`A-062` excludes each audited one by name and reason).
  - reopen-trigger: If a permissively licensed exhaustive test passes the same fixtures in fewer pair tests.
  - evidence: Cost on dense meshes is unmeasured until `T-006`.
  - fallback: A check that cannot finish blocks export under `A-012`.
- A-138: Wall thickness is measured by clean-room Rust ray casting at sample spacings no wider than `wall_spacing_max`, with error within `wall_error_max` at each sample.
  - definition: The report states the sample count and spacing. Constrained hosts process samples in smaller batches, never at wider spacing.
  - rejected-alternatives: Thickness from the canonical field alone (cannot resolve walls thinner than its grid); third-party mesh toolkits (`PyMeshLab`, `libigl`, and `MeshLib`, all excluded by `A-062`); wider spacing on constrained hosts (can miss a thin wall).
  - rationale: A ray measures the wall on the exported surface itself, and owning a short algorithm adds no licence risk.
  - reopen-trigger: If a permissively licensed measure meets `wall_error_max` on the same fixtures with fewer samples, or recorded thin-wall failures pass this one.
  - evidence: `notes/Printable Watertight Mesh Production.md` describes inward ray casting as a design inference.
  - fallback: If sampling cannot finish, the wall-thickness verdict is `incomplete`, never a pass.
- A-139: Solidifying repair re-voxelises the input into a closed field by winding number or flood fill, using clean-room Rust code in `crates/solid-engine`.
  - rejected-alternatives: Third-party C++ repair tools (`A-062` excludes each audited one by name and reason); the MIT library `sideeffects/WindingNumber` (computes winding numbers only, and its threading and vector code would need porting to `wasm32`).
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
  - definition: Excluded for strong copyleft: `esm-potrace-wasm`, CGAL Alpha Wrapping, `MeshFix`, `PyMeshLab`, `PyMaxflow`, `TetGen` (including an `fTetWild` build without `-DGEOGRAM_WITH_TETGEN=OFF`), `OpenMVS`, and `BiNI`. Excluded under `A-098` as `MPL-2.0`: `libigl` and `fTetWild` itself. Excluded as non-commercial: `ManifoldPlus` and `MeshLib`. Excluded as a Python runtime outside `A-025`: browser `CadQuery` with `cadquery-ocp`, `casadi`, `nlopt`, `numba`, and `trame-vtk`. Excluded as JavaScript geometry outside Rust: `imagetracerjs`, `clipper2-ts`, `@jscad/3mf-serializer`, and `@jscad/stl-serializer`.
  - rejected-alternatives: Running strong-copyleft binaries in isolated workers (forbidden by `A-015`); shipping browser `CadQuery` as a lazily loaded module, as `A-016` would allow (it wraps the same kernel as `A-029` at an estimated tens to over 100 MB).
  - rationale: One testable list keeps licence, link-flag, and dependency checks aligned.
  - reopen-trigger: If a listed tool is relicensed permissively, a commercial licence is bought, `A-025` admits JavaScript geometry, or a conformance case needs `CadQuery`.
  - evidence: `audit/browser-cad-kernels-n2.md`, `audit/arxiv-2412.14042.md`, `notes/Image-to-3D Printing in the Browser.md`, `notes/Printable Watertight Mesh Production.md`, and `notes/Non-Photogrammetric Alternatives for 3D Printing.md`.
- A-029: Browser shells export exact boundary representations and STEP through a lazily loaded Web Worker running `replicad` 1.2.2 (MIT) with the replaceable `replicad-opencascadejs` 1.2.1 module.
  - definition: The kernel is the single-threaded build: 22,942,327 bytes of WebAssembly and a 60,483-byte loader. No `replicad_multi` file is shipped. The Rust-to-JavaScript bridge contract is versioned in `crates/cad-ir`, and a mismatched version is rejected before execution.
  - rejected-alternatives: `donalffons/opencascade.js` (stale since 2023, 47.97 to 62.81 MiB); `pythonocc-core` (LGPL-3.0 Python, outside `A-025`); multi-threaded OCCT (needs cross-origin isolation that some hosts cannot provide); binding raw `taucad/opencascade.js` (rebuilds the sketch, fillet, and STEP helpers that `replicad` already offers).
  - rationale: This build is the smallest audited exact kernel for browsers and can be swapped beneath the MIT wrapper.
  - reopen-trigger: For the kernel, as for `A-016`. For the wrapper, if `replicad` cannot express a case of the conformance fixture. For the single-threaded build, if that fixture exceeds `brep_timeout` in a target browser, or the browser cannot run the worker.
  - evidence: `audit/browser-cad-kernels-n2.md` gives the sizes and `notes/Image-to-CAD and Parametric Reconstruction in the Browser.md` the `pythonocc-core` licence. The npm package declares `LGPL-2.1-only` and omits the Open CASCADE exception text, which upstream `taucad/opencascade.js` 3.1.0 ships (see `A-044`). Swapping the module at run time and loading it in a worker without a DOM are unverified until `T-007`, as are peak memory and cold start on mobile browsers.
  - fallback: Where the worker exceeds a browser's memory or `brep_timeout`, `A-064` applies.
- A-143: Browser STEP export runs without cross-origin isolation headers.
  - definition: No `SharedArrayBuffer` is created and no COOP or COEP header is required.
  - decision: Recorded under `A-029`.
  - evidence: [MDN `crossOriginIsolated`](https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated) ([snapshot](http://web.archive.org/web/20261218021739/https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated)) ties shared memory to isolation. That the single-threaded build avoids it is unverified until `T-007`.
- A-063: Native desktop and mobile shells export exact boundary representations and STEP through lazily loaded, dynamically linked native OCCT.
  - definition: OCCT is LGPL-2.1 with the Open CASCADE Exception 1.0, and is built with its optional third-party libraries, Eigen among them (`A-098`), turned off.
  - rejected-alternatives: Running the WebAssembly kernel on every native target (translation overhead); static linking (cannot be loaded only when needed or replaced as `A-016` requires); omitting STEP on signed mobile applications (breaks `A-001` and user decision D2).
  - rationale: Dynamic libraries match operating-system packaging and keep the kernel replaceable.
  - reopen-trigger: As for `A-016`, or if native OCCT cannot be built for a target.
  - evidence: [OCCT licensing](https://dev.opencascade.org/resources/licensing/) ([snapshot](http://web.archive.org/web/20260726180504/https://dev.opencascade.org/resources/licensing)). The signing sources are cited under `A-016`. The native release, library sizes, and Rust bindings are an open gap until `T-007`.
  - fallback: A target for which OCCT cannot be built, linked, or bound runs the `A-029` worker inside its system WebView under the same replaceability terms, so STEP export remains. A store-signed build without a licence clearance follows the `A-016` fallback.
- A-144: Native OCCT runs in an isolated helper process wherever the host sandbox permits one.
  - definition: Desktop hosts and Android use a helper process that loads the dynamic library, which users replace as `A-016` defines for each. iOS does not permit one as `A-133` defines it, so OCCT runs there as a dynamic framework in a worker thread, with row 13 of the attempt-outcome table covering a crash.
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
  - definition: Failure means a crash, a timeout, a failed fillet, chamfer, or Boolean, or a solid that does not pass the topological gate. The prompt names the failing feature, which after a crash or timeout is the last attempted step in the attempt marker. The faceted export has no STEP file and no analytic surfaces. Declining exports nothing and leaves the job open. After a timeout the prompt also offers a rerun with a longer `brep_timeout`.
  - rejected-alternatives: Falling back silently (hides lost features); failing the job (discards a usable mesh).
  - rationale: Only the user can judge whether a faceted part is good enough.
  - reopen-trigger: If users accept the faceted export in nearly every recorded case.
  - evidence: `audit/browser-cad-kernels-n2.md` confirms that `manifold-3d` gives closed meshes without analytic fillets or STEP.
  - fallback: If the mesh compile also fails, the `A-023` diagnostic is shown.
- A-147: When the exact worker is unavailable or disabled by the user, the application reports that STEP is omitted and compiles directly to 3MF or STL without a confirmation prompt.
  - definition: Unavailable means that the module is not cached and cannot be fetched. Every target still ships or offers the worker.
  - rejected-alternatives: Prompting as for a run-time failure (the user has already chosen, or cannot change the outcome); refusing the export (withholds a usable mesh).
  - reopen-trigger: If users report missing that STEP was omitted.
  - evidence: The default mesh compiler needs no network connection.
- A-148: The `manifold-3d` compiler realises fillet and chamfer features as faceted approximations within `tess_chord_max` and `tess_angle_max` and reports the loss of analytic surfaces.
  - rejected-alternatives: Compiling every parametric part through the exact kernel (every such job would load the weak-copyleft module, and none would compile where it is unavailable under `A-147`); dropping fillets and chamfers from mesh export (loses declared features).
  - rationale: A printed layer cannot show a facet within these tolerances, and STEP export keeps the analytic surfaces for users who need them.
  - reopen-trigger: If a permissive exact kernel replaces the `A-029` module, or a fillet fixture cannot be approximated within the tolerances.
  - evidence: Unverified until `T-007`.
  - fallback: A feature that cannot be approximated within tolerance fails compilation under `A-023`.

### Phase 1 Components and Custom Models

Phase 1 uses existing open components and deterministic geometry. Phase 2 and Phase 3 replace two routes with custom models once those models pass their gates. Download sizes are approximate decimal figures.

| Slot | Default component | Alternatives in the same slot | Weight-free component under `A-122` |
| --- | --- | --- | --- |
| Automatic masking | `ormbg` (Apache-2.0, 44 MB int8) | `BiRefNet_lite` (MIT, 114.5 MB fp16), used only when the user selects it | Clean-room graph-cut segmentation with a background model taken from the image border |
| Click-guided masking | `SAM 2.1 tiny` ONNX encoder and decoder (Apache-2.0, 62.0 MB int8) | The 78.0 MB fp16 and 33.7 MB q4f16 variants, chosen by the governor | The same graph cut, seeded by the clicks |
| Dense multi-photo reconstruction | Rust port of `WebSfM` `v1.2.0` (MIT) | None | Already weight-free |
| Single-image organic reconstruction | `TRELLIS v1` (MIT, 2.10 GB) | `TripoSR` (MIT, 485 MB int8) where the memory budget cannot hold `TRELLIS v1`; `MDT-dist` (Apache-2.0, 1.42 GB) as a reduced-step preset the user may select | Silhouette inflation into a closed field, tagged `inferred` |
| Relief reconstruction | `LINO-UniPS` (MIT, 354 MB) | None | Lambertian photometric stereo with estimated light directions |

- A-030: Phase 1 fills each neural and photogrammetry slot with a component that the Phase 1 component table names for it.
  - definition: Every component in the table, including optional and user-selected ones, carries a commercially usable licence. Its UK and EU status is provisional: a weight ships only once `T-002` clears it and its ancestors under `A-014`, and until then its slot follows `A-122`, as it does when no cleared weight beats the slot's weight-free component in the `T-008` baseline report. `MDT-dist` replaces the two `TRELLIS v1` flow models to save compute at lower fidelity, so ample memory alone never selects it.
  - rejected-alternatives: Selection: keeping a cleared weight that loses to the weight-free component (a large download for a worse result), or weighing speed and size against quality (the governor already trades those, and a user cannot recover lost quality). Matting: `BiRefNet_lite` as the default (over twice the download, and no comparison here shows a better mask); `BEN2` (MIT, 219 MB fp16) and `U-2-Net` (Apache-2.0, 176 MB), both larger than either listed model, and `MODNet` (Apache-2.0, a portrait model that is weak on general objects). Click guidance: no other clean click-guided model was audited. Photogrammetry: `DA3-SMALL` and `DA3-BASE` (weak unposed accuracy, an open dataset query, and a GPL-3.0 evaluation dependency). Single image: multi-view diffusion ports (exceed mobile memory) and `InstantMesh` (non-commercial Zero123++ derivative weights and `nvdiffrast`). Weight-free segmentation: colour thresholding (fails where object and background share a colour). Weight-free single image: a flat extrusion of the silhouette (not a rounded solid) and shape from shading (needs a known light and albedo). Weight-free relief: photometric stereo with a general reflectance model (more unknowns than a few images fix). Relief: `Depth Pro` ([README](https://github.com/apple/ml-depth-pro) and [model card](https://huggingface.co/apple/DepthPro) state conflicting licences; no snapshots available).
  - rationale: Open components give every route a first implementation without waiting for custom training.
  - reopen-trigger: If an open component that passes `T-002` beats an incumbent on that slot's quality metric in the `T-008` baseline report without exceeding its size or memory, if a larger one beats it there on hosts whose memory budget holds it, or if another deterministic method beats a weight-free component there. A removed weight returns when a later baseline shows it ahead.
  - evidence: `notes/Image-to-3D Printing in the Browser.md`, `notes/Browser and On-Device 3D Models.md`, `notes/Multi-View Object Reconstruction for 3D Printing.md`, and `notes/Non-Photogrammetric Alternatives for 3D Printing.md`. Component pages: [`TRELLIS-webgpu`](https://huggingface.co/needle-tools/TRELLIS-webgpu) ([snapshot](http://web.archive.org/web/20261222155105/https://huggingface.co/needle-tools/TRELLIS-webgpu)); [`MDT-dist`](https://github.com/Zanue/MDT-dist) ([snapshot](http://web.archive.org/web/20250905144643/https://github.com/Zanue/MDT-dist)); [`ormbg-ONNX`](https://huggingface.co/onnx-community/ormbg-ONNX) ([snapshot](http://web.archive.org/web/20261222160010/https://huggingface.co/onnx-community/ormbg-ONNX)); [`sam2.1-hiera-tiny-ONNX`](https://huggingface.co/onnx-community/sam2.1-hiera-tiny-ONNX) ([snapshot](http://web.archive.org/web/20261116143803/https://huggingface.co/onnx-community/sam2.1-hiera-tiny-ONNX)). The SAM sizes were read on 24 December 2026 from the [Hugging Face file listing](https://huggingface.co/api/models/onnx-community/sam2.1-hiera-tiny-ONNX?blobs=true) (no snapshot available): vision encoder and prompt decoder with their data files total 67,320,429 plus 10,683,815 bytes for fp16, 53,013,511 plus 8,951,901 for int8, and 28,859,844 plus 4,807,566 for q4f16. The notes record that `MDT-dist` lowers sampling cost and worsens `FD-DINOv2` against its teacher. They give no browser or mobile run and no peak memory for `LINO-UniPS`, and no download size, phone run, or small-object accuracy for `WebSfM`; `T-008` and `T-010` measure these.
  - fallback: A component that cannot run on the GPU of a target runs on the CPU backend under `A-002`, and halts under `A-108` if memory still fails.
- A-149: The manifest `manifests/deps.json` pins every Phase 1 component's version, precision, and digest.
  - rejected-alternatives: Pinning by name and version only (a registry can change the file behind a version).
  - reopen-trigger: If every source offers immutable, digest-addressed releases.
  - evidence: `T-002` defines the manifest and `T-008` fills and checks the entries, including `WebSfM` `v1.2.0` and all three `SAM 2.1 tiny` variants.
- A-150: The dense measured route runs its track building, depth filtering and fusion, and export in Rust on every target.
  - rejected-alternatives: Running upstream `WebSfM` unchanged (its JavaScript stages break `A-025`, and native hosts would need a WebView to run geometry); COLMAP on native hosts only (separate pipelines per target, with GPL and AGPL options in its default build).
  - rationale: Upstream WebSfM keeps these stages in JavaScript, so the dense route would otherwise exist only in browsers.
  - reopen-trigger: If upstream moves these stages to Rust.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` lists the JavaScript stages. Fidelity to upstream is unverified until `T-011`, and accuracy on small tabletop objects until the `T-008` baseline report.
  - fallback: Until the port passes its fixtures the dense route does not ship on any target, and dense photo sets follow the small-set rules of `A-066`.
- A-065: Phase 1 single-view parametric jobs trace the object's 2D contour and extrude it to the user-entered depth of `A-095`.
  - rejected-alternatives: Non-commercial or EU-excluded parametric models before Phase 3 ships (break `A-034` or `A-014`).
  - rationale: Contour extrusion is deterministic, exact in its sketch plane, and clean in licence.
  - reopen-trigger: If the Phase 3 decoder passes its gate under `A-068`.
  - evidence: `notes/Image-to-CAD and Parametric Reconstruction in the Browser.md` documents contour tracing, `clipper2-wasm`, and `manifold-3d` producing manifold meshes from known contours. No commercially usable, UK- and EU-clean multi-view parametric or hybrid model exists in the 115 audited papers.
- A-151: Phase 1 multi-view parametric jobs intersect per-view contour extrusions when calibrated poses or user-assigned orthographic view axes are available.
  - rejected-alternatives: Extruding only the primary view when others are posed (ignores evidence the user supplied); fitting primitives to a silhouette hull (gives no sketch to edit under `A-010`).
  - rationale: Each view's contour is an exact sketch, and their intersection is deterministic and stays in the parametric representation.
  - reopen-trigger: If a promoted `A-068` decoder replaces it, or most real multi-view jobs end in the fallback below.
  - evidence: Multi-view contour intersection has no cited feasibility evidence until `T-008` tests it.
  - fallback: With neither poses nor axes, or when the intersection is empty or fails, the primary view is extruded under `A-095`, secondary views are checked for scale and contour, and unverified surfaces are tagged `inferred`. If that extrusion fails, `A-023` and `A-048` apply.
- A-152: Phase 1 hybrid jobs compose their sub-route solids by `manifold-3d` Booleans that preserve each region's provenance tag.
  - rejected-alternatives: Joining in the field representation (rounds the parametric part's edges to the grid); exporting separate bodies (breaks `A-093`).
  - rationale: Mesh Booleans keep the parametric faces exact to their tessellation and carry a tag for each face.
  - reopen-trigger: If recorded compositions often fail the gate, or a joint model replaces the sub-routes.
  - evidence: Hybrid Boolean composition has no cited feasibility evidence until `T-008` tests it.
  - fallback: A failed composition blocks export and follows `A-023` and `A-048`.
- A-066: Until Phase 2 passes its gate, small photo sets use silhouette carving where it is eligible and checked primary-view generation otherwise.
  - definition: Eligibility and checks are those in the `A-008` fallback. Camera poses and reprojection errors come from the registration part of the dense route, without dense reconstruction, when no pose prior passes the `A-038` check. The primary view is the accepted photo with the largest closed silhouette clear of the image border, with ties broken by digest order. Branch choice and carving are deterministic, and generation uses a pinned seed.
  - rejected-alternatives: Refusing small sets (as for `A-008`); discarding secondary views silently (hides photographs that contradict the result).
  - rationale: Gives grounded small-set output while the custom model is developed.
  - reopen-trigger: If the Phase 2 generator passes its gate under `A-031`.
  - evidence: `notes/Multi-View Object Reconstruction for 3D Printing.md` covers silhouette carving and its limits only. Pinned-seed repeatability of `TripoSR` and `TRELLIS v1` across backends is unmeasured until `T-008`.
  - fallback: Where a backend's pinned-seed output leaves the parity tolerance manifest, the primary-view model is rerun on the CPU backend.
- A-067: No registry, whether default, optional, or on-demand, contains a territory-restricted checkpoint.
  - definition: A registry lists what a build distributes; a manifest entry that only records an exclusion is not in one. The checkpoints are Hunyuan3D models and ports, FlashVDM, TripoSG, Llama 3.2 Vision, UltraShape 1.0, Spe3DUp, and Pixal3D while its EU flag is unresolved, plus any other checkpoint that fails `A-014`.
  - rejected-alternatives: Opt-in flags or geo-fenced downloads (still distribute the excluded artefact).
  - rationale: An on-demand registry entry distributes the artefact as surely as a bundle does.
  - reopen-trigger: If an upstream clarification removes the restriction and the item then passes `T-002`.
  - evidence: `notes/Image-to-3D Printing in the Browser.md` and `audit/arxiv-2611.34141.md`.
- A-153: Non-commercial checkpoints are distributed only in a separate research build profile that the user explicitly selects.
  - definition: These include RMBG, DUSt3R, MASt3R, CAD-Recode, cadrille weights, and `DA3-LARGE-1.1` while its licence statements conflict. The profile is a separate build with its own manifest and its own list of accepted non-commercial licences, is never published as a default or offered from a default build, and still obeys `A-014` and `A-015`.
  - rejected-alternatives: Listing them as optional downloads in default builds (invites accidental commercial use); banning them outright (exceeds the licensing requirement, see `A-034`).
  - rationale: Keeps the opt-in that `A-034` allows without mixing licence classes in one registry.
  - reopen-trigger: If a listed checkpoint is relicensed for commercial use.
  - evidence: `notes/Image-to-3D Printing in the Browser.md` and `notes/Multi-View Object Reconstruction for 3D Printing.md`.
- A-031: A custom compact sparse-view generator replaces the `A-066` route behind the same contracts only after it passes the Phase 2 promotion gate.
  - definition: The gate, whose metrics, splits, and threshold keys are fixed in `configs/eval.json` before training starts, requires a sparse-view held-out split of at least `split_objects_min` objects that shares no object with training, surface error within `field_error_max`, a closed two-manifold rate of at least `field_closed_min`, and lower surface error than the `A-066` route on that split.
  - rejected-alternatives: Depending permanently on single-view encoders that ignore secondary photos; refining only silhouette carving (no refinement shows a concavity to a silhouette); promoting a checkpoint that does not beat Phase 1 (a download for no gain); training compact tiers without a teacher (no stronger signal than the scarce clean data itself).
  - rationale: The audits found no open sparse-view generator that is both compact and clean in the UK and EU. Conditional replacement means Phase 1 never regresses, and distillation from a cleared teacher makes better use of limited clean data.
  - reopen-trigger: If an open, cleared generator within `mobile_weight_max` passes the same gate, if no candidate converges, or if an undistilled candidate matches the distilled one.
  - evidence: The capability gap is described in `notes/Multi-View Object Reconstruction for 3D Printing.md`. Phase 2 has no named base checkpoint, dataset, or size proxy yet; `T-009` selects them and clears them through `T-002`.
  - fallback: The `A-066` route stays active, including when no base checkpoint, teacher, or dataset can be cleared.
- A-068: A custom real-photo parametric decoder replaces the `A-065` and `A-151` parametric routes behind the same contracts only after it passes the Phase 3 promotion gate.
  - definition: The replacement also serves the parametric part of hybrid jobs, whose composition stays with `A-152`. The gate, fixed in the same way as that of `A-031`, is judged separately on single-view and multi-view held-out splits of real photographs, each with at least `split_objects_min` objects that share none with training. The two splits may use the same objects. On each split, first-decode compilation failures through the default mesh compiler with no repair retries stay within `cad_invalid_max`, mean solid overlap reaches `cad_iou_min`, and both beat the Phase 1 route and the checkpoint before reinforcement learning.
  - rejected-alternatives: Supervised fine-tuning without execution feedback (never penalises a program that fails to compile); synthetic training data only (the audited gap between renders and real photos, see `A-010`); unconstrained decoding (ruled out by `A-085`); depending permanently on contour extrusion (cannot recover depth, or a feature that no silhouette shows); training without a teacher (as for `A-031`).
  - rationale: Execution feedback and real photographs target the cause of the reported real-photo invalidity, and distillation carries that into a mobile size. Conditional replacement protects Phase 1 reliability.
  - reopen-trigger: If an open, cleared, grammar-constrained decoder passes the same gate, if validity plateaus below it, or if no cleared real-photo dataset fills the splits.
  - evidence: `audit/arxiv-2412.14042.md` (CAD-Recode with `Qwen2-0.5B`: point-cloud input, no photo evaluation, an estimated 300 to 400 MB at 4 bits, and a 1.4 to 2.4 IoU gap to the 1.5B model that is a model-size ablation, not a quantisation result); `audit/arxiv-2609.34494.md` (ConCAD with Apache-2.0 `Qwen3-VL-2B-Instruct` and `ADSKAILab/Zero-To-CAD` data, 23% invalidity on synthetic input after reinforcement learning, no real photos); `audit/arxiv-2410.03417.md` (compact wireframe transformer); `audit/arxiv-2608.30617.md` (OpenRealCAD: 392 printed parts photographed from four views, Apache-2.0 metadata). Zero-to-CAD programs also use lofts, sweeps, shells, and patterns that `A-010` excludes ([arXiv:2604.24479v1](https://arxiv.org/html/2604.24479v1), [snapshot](http://web.archive.org/web/20260517180258/https://arxiv.org/html/2604.24479v1)).
  - fallback: The Phase 1 parametric routes stay active. No photo collection is assumed: without a cleared real-photo dataset large enough for the splits, the decoder is not promoted.
- A-069: Every custom mobile checkpoint is smaller than `mobile_weight_max`.
  - rejected-alternatives: A 300 to 500 MB cap (design judgement, not benchmarked: a larger download and peak on constrained hosts, although the smaller sized proxy would fit it).
  - rationale: Mobile storage and memory limit what a browser can hold.
  - reopen-trigger: If no candidate below the cap passes the other gates.
  - evidence: Both sized parametric proxies cited under `A-068` exceed the cap (an estimated 300 to 400 MB and 1.2 to 1.5 GB at 4 bits), the third publishes no size, and the sparse-view tier has no proxy. The target is unsubstantiated until `T-009` measures a candidate.
  - fallback: The Phase 1 routes stay active on mobile when no candidate passes.
- A-154: Every custom mobile checkpoint uses the `A-057` block-wise INT4 format.
  - rejected-alternatives: INT8 or FP16 mobile weights (larger download and memory).
  - rationale: INT4 is the smallest format that the backends execute.
  - reopen-trigger: As for `A-069`.
  - evidence: As for `A-057` and `A-069`.
- A-155: Every custom mobile checkpoint runs with a measured peak allocation within `inflight_cap`.
  - definition: A candidate above the cap is not promoted; it does not fail the training task.
  - rejected-alternatives: Judging by file size alone (activations can exceed the weights); streaming blocks from storage to fit a larger checkpoint (slows every step on phones).
  - reopen-trigger: If device records raise `inflight_cap`.
  - evidence: Unmeasured until `T-009`, whose emulated hosts report allocator peaks but not real device ceilings.
- A-156: Every custom mobile checkpoint loses at most `mobile_loss_max` on each gate metric against its FP16 parent.
  - rejected-alternatives: No bound beyond the promotion gate (a checkpoint could pass it while hiding a faulty quantisation); requiring no loss at all (four-bit weights cannot promise that).
  - rationale: A fixed loss separates damage done by quantisation from the quality of the parent model.
  - reopen-trigger: If no candidate within the bound fits `mobile_weight_max`, or printed parts show that a smaller loss is visible.
  - evidence: Unmeasured until `T-009`.
- A-070: Every custom desktop or native tier beats the corresponding mobile tier on every comparison metric fixed for it before training.
  - definition: The metric is surface error on the sparse-view split for `A-031`, and compilation validity and solid overlap on the single-view and multi-view splits separately for `A-068`. Splits are never pooled.
  - rejected-alternatives: Shipping a larger tier that does not measurably improve on mobile (a longer download for no gain).
  - rationale: A second tier is worth its download only if it buys fidelity.
  - reopen-trigger: If one checkpoint meets every tier's gates.
  - evidence: The proxies cited under `A-068` cover parametric decoding only. No source shows a larger sparse-view tier beating a compact one.
  - fallback: Desktop and native hosts run the promoted mobile checkpoint, or the Phase 1 routes when none is promoted.
- A-157: No custom tier contains a vision encoder of `encoder_params_max` parameters or more.
  - rejected-alternatives: Retraining encoders of that size (too large for browsers and compact local installs).
  - rationale: Keeps every tier inside one compact, local-first architecture.
  - reopen-trigger: If such an encoder fits the measured desktop memory budget, or every smaller encoder fails the desktop gates.
  - evidence: `notes/Image-to-3D Printing in the Browser.md` lists the 26.86 GB encoder that RealCAD needs.
- A-158: Printed scale targets are detected by a clean-room Rust detector in `crates/fiducial` that accepts `ArUco` dictionary `DICT_6X6_250` and `AprilTag` family `tag36h11`.
  - definition: A detection gives the corners within `corner_error_max`. Where an image has no lens metadata, the calibration solver recovers the focal length from one oblique detection within `focal_error_max`, assuming square pixels and a centred principal point.
  - rejected-alternatives: Binding OpenCV (a multi-megabyte dependency for one detector) or the AprilTag C library (a further cross-compilation risk) as the shipped detector; QR codes (poor sub-pixel corners at oblique angles); plain checkerboards (large print area, ambiguous when cropped); `ChArUco` boards only (too large for small parts).
  - rationale: Both families have compact 6x6 codes, wide support in printable generators, and published bit tables, and a Rust detector compiles for every target.
  - reopen-trigger: If the detector misses the `A-089` bar or reports a false positive on the negative fixtures while the reference detectors do not.
  - evidence: [OpenCV ArUco](https://docs.opencv.org/4.x/d5/dae/tutorial_aruco_detection.html) ([snapshot](http://web.archive.org/web/20260208114436/https://docs.opencv.org/4.x/d5/dae/tutorial_aruco_detection.html)), whose dictionaries are Apache-2.0, and [`AprilRobotics/apriltag`](https://github.com/AprilRobotics/apriltag) (BSD-2-Clause, [snapshot](http://web.archive.org/web/20261118132926/https://github.com/AprilRobotics/apriltag)). Both serve as reference detectors in `T-005` tests.
  - fallback: If the clean-room detector fails its fixtures, the AprilTag C library is bound in an adapter crate behind the same contract. A view too close to frontal to fix the focal length is reported, and the user is asked for an oblique one.

### Host Applications

- A-032: Thin host applications wrap the compiled Rust core: a TypeScript Progressive Web App in browsers, Tauri v2 2.13.1 on desktops, `swift-bridge` 0.1.59 bindings on iOS, and `diplomat` 0.18.1 or thin JNI bindings on Android.
  - definition: Shells hold only user interface, file pickers, storage adapters, sensor bridges, and accelerator hooks that contain no kernel code. The Tauri build pins a patched `dirs-sys` that removes `option-ext`.
  - rejected-alternatives: Separate native rewrites (multiply maintenance and risk parity drift; design judgement); `uniffi` 0.33.0 (`MPL-2.0`, ruled out by user decision D3); [Electron](https://www.electronjs.org/docs/latest/tutorial/process-model) ([snapshot](http://web.archive.org/web/20261212130245/https://www.electronjs.org/docs/latest/tutorial/process-model)) (ships a browser engine in every install); [`egui`](https://github.com/emilk/egui) ([snapshot](http://web.archive.org/web/20261222052143/https://github.com/emilk/egui)) and [`slint`](https://github.com/slint-ui/slint) ([snapshot](http://web.archive.org/web/20261222013834/https://github.com/slint-ui/slint)) (weaker mobile pickers and accessibility; design judgement); Tauri on mobile (adds a WebView bridge over camera and depth interfaces; design judgement); a server-assisted or non-installable web application (loses offline use).
  - rationale: Thin shells keep one core, one pipeline, and permissive licences while using each platform's own interface.
  - reopen-trigger: If a system WebView or browser cannot host the interface, workers, or storage that this design needs; if mobile binding overhead on the benchmark job exceeds `binding_copy_max` or `binding_delay_max`; or if a shell dependency cannot be kept within `A-098`.
  - evidence: [Tauri v2](https://v2.tauri.app/) ([snapshot](http://web.archive.org/web/20261220155635/https://v2.tauri.app/)), [Progressive Web Apps](https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps) ([snapshot](http://web.archive.org/web/20261220225416/https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps)), [Diplomat](https://rust-diplomat.github.io/diplomat/) ([snapshot](http://web.archive.org/web/20261207191936/https://rust-diplomat.github.io/diplomat/)), and [`swift-bridge`](https://github.com/chinedufn/swift-bridge) (no snapshot available). Resolving Tauri 2.13.1 with Cargo on 24 December 2026 for macOS, Windows, and Linux showed one `MPL-2.0` crate linked into the application, `option-ext` 0.2.0, reached through `dirs` 7.0.0 and `dirs-sys` 0.5.0. The `MPL-2.0` crates `cssparser`, `cssparser-macros`, `selectors`, and `dtoa-short` are reached only through the build-time macro crate `tauri-codegen` and are disclosed under `A-098`. No shell has been prototyped.
  - fallback: If an `MPL-2.0` crate cannot be removed from a shipped desktop graph, that desktop shell binds the system WebView directly from an adapter crate. The Progressive Web App serves every platform while a native shell is unverified.
- A-159: After one complete online visit, the installed browser application starts offline for as long as its service worker and caches are retained.
  - rejected-alternatives: Loading the application from the network on each start (makes `A-053` useless in a browser).
  - rationale: A design addition, not a separate user requirement: without it an installed browser application would depend on a server that its jobs do not need.
  - reopen-trigger: If browsers stop offering service workers to installed applications.
  - evidence: [MDN Service Worker API](https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API) ([snapshot](http://web.archive.org/web/20261221152933/https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API)). Eviction behaviour on each browser is untested until `T-010`.
  - fallback: After a loss that spares the job store, the next online visit explains what was lost, provisions the application and chosen weights again, and restores offline start. The loss of the whole origin looks like a first launch, so `A-045` applies: the application provisions itself again and offers job-bundle import. The application recommends a native install where eviction recurs.

### C4 Container Diagram (Technology-Specific Realisation)

```mermaid
C4Container
    title Container diagram for Image-to-3D Printable Model System

    Person(maker, "Maker or Designer", "Provides 1+ photos, measurements, or fiducial targets")

    System_Boundary(i2p, "Image-to-3D Printable System") {
        Container(webShell, "Browser PWA Shell", "TypeScript / PWA", "Desktop and mobile UI, file input, and preview canvas (A-001, A-032, A-159)")
        Container(nativeShell, "Native Host Shell", "Tauri v2 / Swift (swift-bridge) / Kotlin (diplomat or JNI)", "Thin desktop and mobile shell exposing sensors, files, and accelerators with no shipped MPL-2.0 crate (A-004, A-032, A-038, A-098)")
        Container(orchestrator, "Stage Orchestrator and Core", "Rust (wasm32 / native libraries)", "Dispatcher, governor, calibration, recovery state machine, watchdog, and sole manifest writer (A-003, A-008, A-011, A-019, A-021, A-025, A-033, A-035, A-039, A-052, A-111, A-113)")
        Container(stageWorker, "Disposable Stage Workers", "Web Workers / helper processes / threads where the sandbox forbids processes", "Isolated boundary ended after each heavy stage (A-006, A-058, A-133)")
        Container(computeLayer, "Compute Backends", "wgpu and WGSL / CPU SIMD / Metal, CUDA, Vulkan / Core ML, LiteRT, Windows ML, OpenVINO", "Portable GPU floor, tiled INT4, INT8, and FP16 kernels, CPU fallback, and native overrides (A-002, A-020, A-026, A-037, A-056, A-057, A-128, A-129)")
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
    Rel(sensors, nativeShell, "Supplies optional depth and pose-only priors", "OS SDK")
    Rel(orchestrator, stageWorker, "Spawns, heartbeats, and terminates per heavy stage", "postMessage / channels")
    Rel(stageWorker, computeLayer, "Submits tiled neural and photogrammetry kernels", "ComputeBackend trait")
    Rel(stageWorker, solidEngine, "Runs extraction, repair, Booleans, gate, and report", "WASM / Rust FFI")
    Rel(orchestrator, solidEngine, "Writes 3MF/STL within a bounded buffer (A-082)", "WASM / Rust FFI")
    Rel(orchestrator, cadWorker, "Invokes lazily only for B-rep or STEP export", "Isolated Worker / dynamic lib")
    Rel(stageWorker, store, "Reads immutable inputs and writes content-addressed blobs", "OPFS or IndexedDB / error-returning writes and read-only mapping")
    Rel(orchestrator, store, "Checks fencing tokens and atomically commits manifests", "Manifest swap / rename")
    Rel(orchestrator, registry, "Fetches uncached UK/EU-clean weights and manifests", "HTTPS")

    UpdateLayoutConfig($c4ShapeInRow="3", $c4BoundaryInRow="1")
```

## Assumptions and Open Evidence Gaps

- **Nothing has been benchmarked:** Latency, memory, and bundle figures come from model cards, papers, and package metadata read on 22 December 2026. No physical iOS or Android device is available, so emulators, simulators, and browser engines verify behaviour, and any fact that needs a device keeps its target `unverified` under `A-120`. This covers mobile memory ceilings, `inflight_cap`, driver behaviour, neural-accelerator execution on phones, depth-sensor accuracy, and mobile timings of the exact CAD worker.
- **Territory status of Phase 1 weights:** No source here audits the territory terms of the datasets behind the Phase 1 weights, so each stays out of every distribution until `T-002` clears it (`A-014`), and its slot uses the weight-free component of `A-122` meanwhile. The quality of those components on real photos is unmeasured until `T-008`.
- **Training-dataset provenance (user decision D1):** `ormbg` lists datasets with non-commercial mattes, `SAM 2.1 tiny` derives from the research-only `SA-1B`, and `BiRefNet` carries a non-binding December 2026 commercial-use note. D1 allows these for commercially licensed weights. They are disclosed under `A-096`, and their territory terms are still checked.
- **Weak copyleft on signed platforms (user decision D2):** Whether a dynamic OCCT framework with source, build scripts, and a relink kit satisfies LGPL-2.1 section 6 on a store-signed iOS application needs legal judgement, and no reviewer is available. That application therefore needs the replacement kernel of the `A-016` fallback. No permissive kernel is known to pass the conformance fixture, and no commercial licence has been bought, so it stays unpublished until one of these changes; iOS users have the browser application meanwhile.
- **Native OCCT builds:** The release version, library sizes, Rust bindings, and mobile cross-compilation have no build evidence until `T-007`.
- **Host shells (user decision D3):** Tauri v2, `swift-bridge`, `diplomat`, and service-worker eviction have not been prototyped; `T-010` tests them.
- **Cross-compilation:** `manifold-3d` and `Clipper2` C++ builds for iOS and Android are unproven until `T-006`, with Rust replacements described under `A-028` and `A-135`.
- **Dense route port:** The Rust port of WebSfM's JavaScript stages is new work of unknown size. `T-011` shows how faithful it is to upstream, and `T-008` measures its accuracy on small tabletop objects.
- **Custom models:** The mobile size target exceeds what either sized proxy shows to be possible, and Phase 2 has no base checkpoint, dataset, or proxy. OpenRealCAD is the only audited real-photo parametric dataset with permissive metadata; it holds 392 controlled captures of printed parts from four views and must still pass `T-002`. If no candidate passes its gate, Phase 1 remains the product.
- **Thresholds:** Every value marked `default` is a design judgement. A measurement that contradicts one changes the table and `configs/limits.json` together.
