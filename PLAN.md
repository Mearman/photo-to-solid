# Image-to-3D Printable Model System DAG Implementation Plan

architecture-sha256: a97822d0f3765b90999439ccd1de50fb8def1a11c3808394513e596f0e131db9

Every claim in `ARCHITECTURE.md` maps to an independently verifiable task. Threshold names in backticks such as `scale_error_max` are keys of the architecture's threshold table.

## Verification Conventions

- `python3 scripts/verify_task.py T-NNN --env <environment>` runs that task's suites for one environment and writes a report for the current commit. `python3 scripts/verify_task.py T-NNN` then collects those reports and reads every test named in the task's section of this file. It exits 0 only when every one of those tests passed, and failed under its seeded faults, in every environment listed for its suite, no test in those suites was ignored, skipped, or filtered out, and every listed environment has a report for the same commit. A suite whose environment is `collected` runs once in that second step, after every other report has arrived. A test whose text names particular environments or hosts is required only there. A missing environment, adapter, fixture, weight, or library is a failure. `T-001` builds it; `T-002` has no dependency on it and names its own command.
- `scripts/setup_env.sh <environment>` installs everything an environment needs from pinned versions, starting from a plain hosted runner image or a plain machine of that kind. On Linux it installs the Android Emulator and grants the runner access to KVM. No step relies on a tool, hook, or credential that a contributor happens to have.
- `.github/workflows/verify.yml` runs every hosted environment and uploads its reports and bundles as workflow artefacts, which `scripts/verify_task.py` fetches by commit. A hosted report counts only when GitHub's API attributes it to a run of that workflow in this repository at that commit. `mac-local`, `arm-gpu`, and `slurm-gpu` are private hosts whose reports count only when signed by a key listed in `configs/report_signers`.
- Private hosts run only commits that are on the main branch or that a maintainer has approved at that exact commit, never an unapproved contribution. A contributor without them runs the hosted environments, and a maintainer supplies the remaining reports.
- For a proposed change, `scripts/verify_task.py` takes the suite tables, thresholds, tolerances, benchmark jobs, licence allowlist, clearance records, support evidence, seeded faults, expected lists, report signers, workflow files, and checker scripts from the base commit. It lists every edit the change makes to them and exits non-zero until a maintainer approves the change. An input that the base commit lacks is taken from the change and listed, but needs no approval, so the task that first creates it can be verified.
- A maintainer approves a change by pushing a signed tag `approve/<commit>` for exactly that commit. `configs/report_signers` is an SSH allowed-signers file, and `scripts/verify_task.py` accepts the tag only if `git verify-tag` passes against the base commit's copy, so anyone can check an approval.
- A claim test is written as the claim, then `suite::test`, then what the test asserts. A task may define a prefix for several suites, and its tests must pass in each. Where several tasks list one claim, each proves the part its own test names, and the claim is established when all of them have passed.
- Every threshold is read from `configs/limits.json` and every cross-backend tolerance from `configs/parity_tolerances.json`. No test restates a value.
- Every test a task names must pass clean and fail under seeded faults. The default faults remove or disable each behaviour that the test's text asserts, one at a time, or inject a violation of it where the test rejects something, and are not written out. `Fault:` adds a wrong implementation that those would miss; it belongs to the test or tests whose text it directly follows, and faults separated by semicolons are applied one at a time. `tests/faults/index.json` lists each test's asserted behaviours and every fault with its patch. Wherever a test is required, `scripts/verify_task.py` requires its own assertion to fail under each fault alone, and rejects a test or a written fault that the index lacks; a fault applies only where the assertion, host, or interface it names exists. `T-002` uses its rejected cases instead, and `T-009` applies `eval` faults to stored outputs without retraining.
- `scripts/build_dist.sh <target> [--manifest <file>]` empties `dist/<target>/`, builds there everything that target ships at the current commit according to that manifest (by default `manifests/deps.json`), and lists each file with its digest. The targets are `pwa`, `linux`, and `android`, built on `linux-ci`, `windows` on `windows-ci`, and `macos` and `ios` on `macos-ci`. `licence` suites run on `linux-ci`, which rebuilds its own targets and accepts another environment's bundle only if its digests and commit match that environment's report. Each such suite is a Python test module in which every `licence::` test calls `scripts/check_licences.py` on those bundles, first requiring that they contain the files its text concerns. A test that adds or removes something does so on a copy.
- Playwright drives desktop engines only. Mobile Safari and Chrome on Android are driven through WebdriverIO in a `webmobile` suite. Where a task has both, `web::` tests run in both suites, and `webmobile::` tests only in the second.
- A clean-room record names its component's directory and entry point, every source file covered, the sources consulted with their licences, and the confirmation that none was copyleft code. Its test fails on an empty field, a named file that does not exist, a source file in that directory that the record omits, or an entry point defined in a file it does not cover.
- Photographic fixtures are openly licensed photographs whose source, licence, and digest are recorded in `tests/fixtures/PHOTOS.json`. No task needs a new photo shoot.
- Facts that only a physical device or a qualified person can establish are never a pass condition. They are recorded through `A-120`, and until a record exists the class stays `unverified` and unadvertised while its capability stays in the build.

| Environment | Host | What it exercises |
| --- | --- | --- |
| `linux-ci` | GitHub Actions Linux runner | Playwright Chromium, Firefox, and WebKit; software Vulkan adapter; Android Emulator with Chrome and a native test host; OpenVINO CPU device |
| `windows-ci` | GitHub Actions Windows runner | Playwright Chromium and Firefox; Windows builds, file system, and process behaviour; Windows ML on its CPU device |
| `macos-ci` | GitHub Actions macOS runner with Xcode | Playwright WebKit; iOS Simulator with Mobile Safari through WebDriver and a native test host; macOS builds |
| `mac-local` | Apple Silicon Mac with Xcode selected through `DEVELOPER_DIR` | Metal, MPS, and Core ML on real hardware; WebGPU in desktop browsers on a real GPU. It can stand in for `macos-ci` simulator runs once a simulator runtime is downloaded |
| `arm-gpu` | aarch64 Linux with an NVIDIA GPU | CUDA and Vulkan on real hardware; aarch64 CPU kernels |
| `slurm-gpu` | SLURM cluster with H100 or H200 GPUs | Training, quantisation, and model evaluation |

Emulators and simulators prove behaviour, not device memory ceilings, drivers, sensors, or phone performance. "All browsers" below means Chromium, Firefox, and WebKit on `linux-ci`, Mobile Safari on `macos-ci`, and Chrome on the Android Emulator. "All hosts" means native Linux, Windows, macOS, the Android Emulator test host, and the iOS Simulator test host. "Real GPUs" means `mac-local` and `arm-gpu`.

Browser GPU cases must run on a WebGPU adapter in Chromium on both `linux-ci` (software adapter) and `mac-local`. On `linux-ci`, Chromium starts under `xvfb-run` with `--enable-unsafe-webgpu`, `--enable-features=Vulkan`, `--use-vulkan=swiftshader`, `--use-angle=swiftshader`, and `--enable-unsafe-swiftshader`. The [luma.gl test workflow](https://github.com/visgl/luma.gl/actions/runs/51506468542) runs WebGPU this way with Playwright on a GitHub-hosted Ubuntu runner. Any other engine runs them where it exposes an adapter and otherwise must complete the same cases on the CPU backend and report that it did. An engine whose GPU cases have never run on an adapter cannot be advertised as GPU-accelerated under `A-120`.

## Order and Critical Path

`arch_plan.py order PLAN.md` gives six waves: `T-001 T-002`, then `T-004`, then `T-003 T-005 T-006`, then `T-007 T-011`, then `T-008`, then `T-009 T-010`. Two chains are longest, `T-001 -> T-004 -> T-003 -> T-011 -> T-008` and `T-001 -> T-004 -> T-006 -> T-007 -> T-008`, each followed by either `T-009` or `T-010`, so compute with the dense-route port and solid geometry with the exact kernel decide the schedule together.

## Dependency Edge Rationale

Every `depends:` edge consumes a concrete output of its upstream task:

- `T-003` uses the `ComputeBackend` contract, tier types, and configuration files of `T-001`, and the worker teardown, attempt markers, and checkpoints of `T-004` for context-loss recovery.
- `T-004` hosts the stage contracts of `T-001` and implements its storage, digest, and lock traits.
- `T-005` uses the contracts and artefact schemas of `T-001`, and the isolated workers, attempt markers, and test-host applications of `T-004`.
- `T-006` uses the mesh, field, and provenance schemas and the orchestrator of `T-001`, the licence gate of `T-002`, and the stage runtime, attempt markers, and test-host applications of `T-004`.
- `T-007` uses the contracts of `T-001`, the weak-copyleft rules of `T-002`, the isolated worker runtime and test-host applications of `T-004`, and the solid kernel, topological gate, printability analyser, and boundary checker of `T-006`.
- `T-011` uses the reconstruction and segmenter contracts of `T-001`, the licence gate of `T-002` for its ported and clean-room code, the compute kernels of `T-003`, and the test-host applications of `T-004`.
- `T-008` uses the contracts of `T-001`, the manifest and gate of `T-002`, the governor and backends of `T-003`, the runtime and store of `T-004`, ingestion and calibration of `T-005`, solidifying and export of `T-006`, the parametric compiler of `T-007`, and the measured and weight-free routes of `T-011`.
- `T-009` uses the contracts of `T-001`, the clearance records of `T-002`, the INT4 format and kernels of `T-003`, the test-host applications of `T-004`, the compiler of `T-007` as its reward, and the Phase 1 routes of `T-008` as baseline and fallback.
- `T-010` uses the licence gate of `T-002`, the native backends and governor of `T-003`, the storage and isolation adapters of `T-004`, the sensor-prior ingest of `T-005`, the exact CAD worker and replacement-kernel slot of `T-007`, and the complete pipeline of `T-008`.

## Tasks

### T-001 Core stage contracts, artefact store, and Rust workspace
depends: -
implements: A-005 A-007 A-018 A-025 A-035 A-039 A-040 A-055 A-059 A-081 A-103 A-104 A-105 A-123 A-134
verify: `python3 scripts/verify_task.py T-001` exits 0, and `python3 scripts/verify_task.py --self-test` exits 0 after proving that each of these makes it exit non-zero: a removed, ignored, skipped, filtered-out, or failing test; a test absent from one suite of its prefix; a test that passes under its fault; a fault that is missing, does not apply, or only breaks the build; a missing environment report; a report from another commit, from an unknown workflow run, or with a missing or unlisted signature; an edit to any input taken from the base commit that has no approval, one for another commit, or one by an unlisted key. The self-test works in a throwaway repository with throwaway keys, where the approved edit passes

Build the Rust workspace that every other task extends.

- `crates/core-contracts` holds the five stage traits, the nine component contracts of `A-007`, and versioned schemas for raw and rejected inputs, masks, calibration signals, camera poses, depth priors, normal maps, signed-distance and occupancy fields, meshes, parametric representation, diagnostics, per-region provenance tags, and exports. It exports the capabilities, routes, signal types, and job states as enumerations. Every stage contract declares its estimated peak allocation (bytes and derivation) and its estimated work count. The four heavy stages also report progress in completed work units, and the export stage has the `A-111` deadline instead.
- `MemoryTier` and `QualityTier`, each `minimum`, `reduced`, `balanced`, or `full`, step down independently, and CPU backend selection is separate from the minimum tier.
- `crates/artefact-store` defines host-neutral storage, digest, and lock traits. The store supports atomic rename and single-transaction manifest swap, chunks payloads, embeds a digest in each manifest generation, and keeps the previous generation until the next commit succeeds.
- `crates/orchestrator` is the only manifest writer, and every commit is fenced by a strictly increasing per-job token. Its stage runner owns one model slot, which records each load and release and refuses a load while it is occupied.
- Every stage that reconstructs, repairs, remeshes, composes, or exports geometry tags each output region, keeps existing tags, and marks a region without the support `A-040` requires `inferred`.
- `configs/limits.json` and `configs/parity_tolerances.json` hold the architecture's two threshold tables. `configs/benchmark.json` names the desktop reference host (`mac-local`), the mobile reference profile (the Android Emulator image with its memory limit), the benchmark multi-view job (30 photos at 12 megapixels with both tiers `balanced`), and the baseline jobs of `A-002`: single-photo, small-set, dense, and relief organic jobs, single-view and multi-view parametric jobs, a hybrid job, and an exact export, with each target's minimum memory.
- `scripts/check_purity.sh` runs Clippy disallowed types and methods, `cargo-deny` bans, a source rule against platform `cfg` gates and target-specific dependency tables, and a source rule that only `crates/orchestrator` calls the manifest commit. `scripts/check_targets.sh` runs `cargo check --lib` per crate for `wasm32-unknown-unknown`, `aarch64-apple-ios`, `aarch64-linux-android`, and the desktop hosts. `scripts/setup_env.sh`, `scripts/verify_task.py`, `scripts/build_dist.sh`, and `.github/workflows/verify.yml` implement "Verification Conventions"; `scripts/verify_task.py` applies each seeded fault to a scratch copy.

| Suite | Command | Environments |
| --- | --- | --- |
| `contracts` | `cargo test -p core-contracts` | `linux-ci` |
| `store` | `cargo test -p artefact-store` | `linux-ci`, `windows-ci`, `macos-ci` |
| `orch` | `cargo test -p orchestrator` | `linux-ci` |
| `purity` | `scripts/check_purity.sh --self-test core-contracts artefact-store orchestrator`, with violations in `tests/fixtures/purity/` | `linux-ci` |
| `targets` | `scripts/check_targets.sh core-contracts artefact-store orchestrator`, then `scripts/build_dist.sh` for each target of that environment | `linux-ci`, `windows-ci`, `macos-ci` |
| `setup` | `scripts/setup_env.sh <environment>` in a fresh hosted image or an empty user prefix, then `scripts/setup_env.sh --check <environment>` | `linux-ci`, `windows-ci`, `macos-ci`, `mac-local`, `arm-gpu`, `slurm-gpu` |

Claim tests:

- A-005 `orch::five_stage_order`: a mock job runs exactly the five stages in order, each through its own trait.
- A-007 `orch::swap_each_component`: for each of the nine contracts, a mock in a separate crate replaces the default with no edit to the orchestrator or sibling crates. `contracts::version_compat`: every component contract and inter-stage schema accepts another minor version in both directions and rejects another major version.
- A-018 `store::interrupted_publish`: a fault at every write step, under both rename and transaction publication, exposes no partial artefact or manifest.
- A-025 `purity::rust_only_workspace`: no JavaScript, TypeScript, Swift, or Kotlin source exists in the core crates.
- A-035 `orch::stale_token_rejected`: tokens rise strictly across reopenings of the store, and late replies and commits with an older token change nothing. `purity::single_manifest_writer`: only the orchestrator commits manifests.
- A-039 `orch::artefact_only_exchange`: a stage's inputs are content addresses that resolve to bytes in the store, and a stage given an in-memory buffer or a path fails to compile or is rejected.
- A-040 `contracts::provenance_round_trip`: `measured` and `inferred` tags survive serialisation, and an added region defaults to `inferred`.
- A-055 `targets::core_crates`: every listed crate compiles for every target.
- A-059 `store::sha256_vectors`: the digest trait matches published SHA-256 vectors, and a store built with any other digest is rejected.
- A-081 `orch::release_before_next_model`: a mock stage with two models that uses the runner's model slot logs the first release before the second load, and one that loads early is refused.
- A-103 `store::bit_flip_read`: a flipped bit in a blob, chunk, manifest, or attempt marker returns no bytes, and a damaged manifest falls back to the previous generation.
- A-104 `store::no_overwrite`: writing different bytes to a committed address fails, and writing digest-valid bytes to a vacated address succeeds.
- A-105 `store::bit_flip_commit`: a same-length payload with a flipped bit is never committed.
- A-123 `purity::core_crates`: the core crates pass every purity rule.
- A-134 `store::chunk_bound`: a payload above `store_chunk_max` is stored only in chunks within it, and corrupting one chunk fails that chunk's own digest while the others verify.

Further tests, required in the same way:

- `contracts::expected_names`: every schema listed above, the nine component contracts, and the capabilities, routes, signal types, and job states that `A-001`, `A-008`, `A-011`, and the failure claims define exist under the names in `tests/fixtures/contracts/expected.json`, with nothing further, and a populated example of each schema survives a round trip.
- `contracts::limits_match_architecture`: both configuration files equal the architecture's tables.
- `contracts::benchmark_jobs`: `configs/benchmark.json` names both reference hosts, the benchmark multi-view job, and every baseline job, with a minimum memory for every target.
- `contracts::stage_declarations`: each of the five stage contracts gives a peak estimate with its derivation and a work count, a mock without either is rejected, and so is a heavy stage without work-unit progress.
- `contracts::tier_step_down`: each tier steps down monotonically to its minimum while the other and the chosen backend stay unchanged.
- `targets::bundles`: each target's bundle holds the core crates and a file list whose digests match.
- `setup::pinned_versions`: every tool the environment needs reports its pinned version.

### T-002 UK and EU licence gate and provenance manifest
depends: -
implements: A-014 A-015 A-016 A-034 A-044 A-062 A-067 A-096 A-097 A-098 A-153
verify: `python3 -m unittest -v tests.test_check_licences` exits 0 with zero skipped tests, and every test named below appears as `ok`; unless its text says otherwise, each test runs `python3 scripts/check_licences.py --manifest <manifest> --bundle <directory>` over one case directory per rule under `tests/fixtures/licences/`, asserting exit 0 on the accepted cases and a non-zero exit naming the rule on the rejected ones

Define the provenance manifest `manifests/deps.json` and its schema, and commit the manifest with an entry for every component that the architecture names. Each entry has a distribution status: `shipped` (bundled, optional, or fetched on demand), `build-only`, `host-provided`, or `recorded`, which covers every component that no build distributes, with its reason (excluded, research-only, uncleared, or not chosen). A registry holds the `shipped` entries only. The licence rules below judge `shipped` entries, and a file, registry entry, or fetch of a `recorded` one fails. It covers Rust crates, native C and C++ build manifests, Swift `Package.resolved`, Gradle lockfiles, Python lockfiles, vendored and statically linked libraries, JavaScript and WebAssembly packages, on-demand code and binaries, model weights, and datasets.

- Each weight entry lists its base checkpoints, teachers, and training datasets, transitively, each with its licence and territory terms, or an attested `none` with its basis.
- Each territory clearance pins the item's published terms by URL, retrieval date, and digest, with the scanned verdict. `unknown`, `unaudited`, `unresolved`, `pending`, and conflicting statuses count as excluded.
- An optional legal-review record (reviewer, date, items covered, decision) documents human review. It never overrides a failing verdict, and only `A-120` store-signed distributions with a weak-copyleft module require one.
- `scripts/check_licences.py` resolves the dependency graph per target, inspects built artefacts (chunk graph, preload and precache lists, linkage tables, integrity pins), compares declared licences with package metadata, embedded licence texts, nested notices, source headers, and model-card metadata, and fails on any undeclared file, lockfile entry, weight, or remote fetch.
- Licence expressions follow the rules in `A-015`. The allowlist is `MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `BSL-1.0`, `ISC`, `Zlib`, `0BSD`, `Unicode-3.0`, `CC0-1.0`, and `Unlicense`. LGPL versions pass only as external modules under `A-016`, including `LGPL-2.1-only WITH OCCT-exception-1.0`.
- An entry of kind `purchased-grant` passes only for the exact-kernel slot, with a `LicenseRef-` identifier and a pinned grant that has every term `A-034` requires. An entry of kind `host-provided` names a runtime that the operating system or driver supplies, and passes only while no file of that runtime is in the bundle or fetched by it.
- `--profile research` checks the separate non-commercial build of `A-153`; the default profile is the shipped one. It adds `CC-BY-NC-4.0` and `CC-BY-NC-SA-4.0` to the allowlist for model weights, and nothing else. A checkpoint under any other terms stays out until a maintainer adds its identifier with pinned terms.

Claim tests (all in `tests.test_check_licences`):

- A-014 `test_territory`: accepts a fully cleared weight. Rejects an exclusion on code, weight, base, teacher, dataset, or a grandparent of any of them; an output or derivative exclusion; each unresolved status; a clean declaration without pinned terms; an excluded on-demand entry, although the bundle does not hold it; an exclusion found only in a nested notice, source header, or model card; and an excluded item accompanied by an approving legal-review record.
- A-015 `test_strong_copyleft`: accepts `MIT OR Apache-2.0`, `MIT AND Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, and `MIT OR GPL-3.0-only` with `MIT` recorded as elected. Rejects the last without an election, `MIT AND GPL-3.0-only`, `GPL-2.0-only OR AGPL-3.0-only`, `GPL-2.0-only WITH Classpath-exception-2.0`, a GPL file declared `MIT`, an identifier outside the allowlist, and every strong-copyleft identifier in default, optional, isolated, and on-demand positions.
- A-016 `test_weak_copyleft_module`: accepts an isolated, replaceable LGPL-2.1 module with a complete bundle. Rejects LGPL-2.0, LGPL-2.1, and LGPL-3.0 modules that share core files, are linked statically, or cannot be swapped by their target class's method. `test_purchased_kernel`: accepts a purchased exact kernel with a complete grant. Rejects one whose grant lacks a required term, is capped, or can be revoked for distributed copies, and the same grant on any other component.
- A-034 `test_commercial_default`: accepts a default weight whose disclosed, territory-clean training dataset is non-commercial, in Phase 1, 2, and 3 cases. Rejects default code or weights that are non-commercial, revocable, missing, unknown, pending, or in conflict, capped by revenue, users, or usage, or restricted in output use, redistribution, or modification, including on-demand defaults and defaults mislabelled optional. `test_host_provided`: accepts a declared driver interface that the bundle only references. Rejects one whose library is bundled or downloaded, and an undeclared reference.
- A-044 `test_compliance_bundle`: accepts a complete bundle. Rejects a module that lacks its licence text, exception text, corresponding source or offer, or modification and debugging terms, one whose source lacks its pinned commit, patches, or build scripts, and a native mobile module that carries only a written offer.
- A-062 `test_excluded_tools`: accepts a bundle with none of them. Rejects one case per excluded tool, including a CMake cache without `-DGEOGRAM_WITH_TETGEN=OFF`.
- A-067 `test_restricted_checkpoints`: accepts a manifest that holds them as `recorded` only. Rejects each listed checkpoint as `shipped` in a default, optional, on-demand, or research position.
- A-096 `test_lineage_disclosure`: accepts complete disclosure. Rejects a weight that omits its base, teacher, or dataset field, a listed ancestor or dataset without licence or territory terms, and an attested `none` without a basis.
- A-097 `test_lazy_weak_copyleft`: accepts an LGPL module reachable only from exact export. Rejects one reachable from the entry chunk, preload list, precache list, or start-up linkage.
- A-098 `test_mpl_ban`: accepts a build-only macro dependency that is disclosed. Rejects `MPL-2.0` in a default build when linked, isolated, or fetched on demand, on each target's own graph, and an undisclosed build-only one.
- A-153 `test_research_profile`: accepts a territory-clean checkpoint under each added identifier in the research profile. Rejects the same checkpoint in any default, optional, or on-demand registry of the shipped profile, and rejects in the research profile a non-commercial code module, a territory-excluded checkpoint, and an identifier outside its list.

Further tests in the same module:

- `test_undeclared_items` rejects an undeclared bundle file, lockfile entry, weight identifier, and remote fetch of code, WebAssembly, or a binary.
- `test_every_ecosystem` has one accepted and one rejected case for each kind of source that the manifest covers, the rejected one holding a single undeclared dependency visible only in that source.
- `test_committed_manifest` runs the checker with `--manifest-only` on `manifests/deps.json` itself. It accepts the committed file and rejects copies with one entry or one required field removed.
- `test_component_list` compares that manifest with `tests/fixtures/licences/architecture_components.json`, which is written from `ARCHITECTURE.md` by hand and gives each component with the claim or table row that names it. It fails if a listed component is not named there, if the manifest lacks one, or if the list lacks a component of the Phase 1 table, an item of the lists in `A-062`, `A-067`, and `A-153`, or a package for which the architecture states a version.

### T-003 Compute backends, performance governor, and context-loss recovery
depends: T-001 T-004
implements: A-002 A-003 A-007 A-020 A-026 A-037 A-055 A-056 A-057 A-071 A-072 A-073 A-074 A-075 A-076 A-078 A-079 A-080 A-110 A-121 A-123 A-124 A-125 A-126 A-127 A-128 A-129 A-130
verify: `python3 scripts/verify_task.py T-003` exits 0

Implement the `ComputeBackend` contract of `T-001` in the adapter crate `crates/compute-backend`, which holds the `wgpu` and WGSL backend, the CPU SIMD backend with its scalar fallback, and the native backends. The governor lives in `crates/orchestrator` and reads host probes through a host-neutral trait whose implementations are `crates/probe-web` and `crates/probe-native`. The native memory probe reads the operating system's available-memory figure, on mobile through `os_proc_available_memory` on iOS and `ActivityManager.getMemoryInfo` on Android, and a mobile host counts as having no telemetry only when that call gives none.

- Pin `wgpu` 31.0.1. Negotiate limits before planning allocations, tile kernels down to `tile_min`, and keep every chunk in a mobile browser below `mobile_chunk_max`.
- Define the versioned block-wise INT4 and INT8 weight format (block layout, scales, and format version). Implement tiled attention, dense and sparse 3D convolution, and matrix multiplication for FP16, INT8, and INT4 weights, dequantising per tile on both the `wgpu` and CPU backends.
- Schedule CPU work by work-stealing rather than static partitioning, because uneven tile costs would leave static workers idle. Reopen the choice if static partitioning reaches the same throughput on the named workload.
- `tests/fixtures/compute/dispatch_workload.json` is the named workload: tiled attention, dense and sparse 3D convolution, and FP16, INT8, and INT4 matrix multiplication. `tests/fixtures/compute/cpu_reference/` holds its scalar CPU outputs, which every environment also regenerates and compares.
- Build the GPU backends of `A-128` (Vulkan through `ash`), each registering every kernel of the named workload, and the neural-accelerator paths of `A-129`, each registering at least tiled attention and FP16 matrix multiplication. A kernel that a path does not register runs on the GPU or CPU backend.
- The `native` suite dispatches on Metal and Core ML on `mac-local`, CUDA and Vulkan on `arm-gpu`, Vulkan on a software adapter and OpenVINO on `linux-ci`, Vulkan and LiteRT on the Android Emulator, Windows ML on `windows-ci`, and Core ML on the iOS Simulator, the neural paths outside `mac-local` on their CPU devices. The Vulkan and CUDA backends on `windows-ci` and Metal on the iOS Simulator are also packaged but have no assured adapter, so the workload must complete with or without them. "Each backend" in a `native::` test means those dispatched in that environment.
- Give every device acquisition a generation number and check it before a commit, as `A-110` defines.
- The governor's compute budget is measured in the same work count that stage contracts declare. Where telemetry is missing it uses the bounds that `A-003` names.
- In test builds a wrapper around any backend, including the CPU one posing as a GPU, injects initialisation, shader, validation, and context-loss errors and delays completions, so loss is tested on hosts without an adapter. `backend` tests of the `wgpu` path require an adapter on `linux-ci`, `mac-local`, and `arm-gpu`; on `windows-ci` they cover the CPU and wrapped backends. Allocators in test builds record every request and refuse those beyond a limit the harness sets.

| Suite | Command | Environments |
| --- | --- | --- |
| `backend` | `cargo test -p compute-backend` | `linux-ci`, `windows-ci`, `mac-local`, `arm-gpu` |
| `governor` | `cargo test -p orchestrator --test governor` | `linux-ci` |
| `native` | `scripts/native_dispatch.sh tests/fixtures/compute/dispatch_workload.json` | Real GPUs, `linux-ci`, `windows-ci`, Android Emulator, iOS Simulator |
| `web` | `npx playwright test tests/browser/compute-backend.spec.ts` | Chromium, Firefox, and WebKit on `linux-ci` and `mac-local` |
| `webmobile` | `npx wdio tests/browser/compute-backend.mobile.conf.ts` | Mobile Safari on `macos-ci`, Chrome on the Android Emulator |
| `purity` | `scripts/check_purity.sh --self-test orchestrator` | `linux-ci` |
| `targets` | `scripts/check_targets.sh orchestrator` | `linux-ci`, `windows-ci`, `macos-ci` |

Claim tests:

- A-002 `backend::cpu_fallback_triggers`: initialisation failure, a missing operator, shader or pipeline failure, a device validation error, and limits below `tile_min` each complete the workload on the CPU. `web::cpu_only_scalar`: with the loader made to see WebAssembly SIMD and shared-memory threads as absent, separately and together, the workload completes on scalar single-threaded kernels.
- A-003 `governor::parameters_respond`: driving the memory and compute probes separately changes all five parameters through more than two graduated steps while the capability set stays equal, and missing memory, compute, or both kinds of telemetry uses the bounds of `A-003`. `native::live_probes`: on `linux-ci`, `windows-ci`, and Real GPUs, the memory probe falls after a known allocation and the compute probe falls under a known load. On the iOS Simulator and Android Emulator the memory probe returns the figure that the operating-system call beneath it gave, also when the harness substitutes another, and the governor then budgets from it rather than from `inflight_cap`. `web::live_probes`: the compute probe falls under a known load, and the memory probe reports no telemetry.
- A-007 `backend::swap_compute_backend`: a backend in a separate crate replaces the default with no edit to sibling crates, and another major version is rejected.
- A-020 `backend::context_loss`: on each registered backend and on the wrapped CPU, injected loss leads to one re-acquisition and resumption from the checkpoint, then to the CPU after a failed re-acquisition or a second loss; two successive stages each get one attempt. An opaque error and an unabortable dispatch each end the `T-004` worker before the CPU run. Uncommitted tiles are never reused, and the CPU result is within tolerance of an uninterrupted CPU run. Fault: the attempt is counted per job.
- A-026 `web::wgsl_workload`: wherever the conventions require an adapter, the whole workload runs through `wgpu` with the WebGPU backend reported and no WebGL or CPU substitution, and any other engine reports its CPU run. Fault: a kernel runs on the CPU while WebGPU is reported. `backend::wgpu_pin`: the lockfile resolves `wgpu` to 31.0.1. `web::bundle_size`: the release compute module is within `gpu_bundle_max`, with its compressed size recorded.
- A-037 `native::override_parity`: each native backend's workload output is within tolerance of the portable and CPU outputs, and an override made to breach tolerance is disabled for that stage.
- A-055 `targets::orchestrator`, A-123 `purity::orchestrator`: the governor adds no platform construct and compiles for every target.
- A-056 `native::every_registered_kernel`: each backend registers at least the kernels listed above for its kind, and each registered kernel is dispatched through `ComputeBackend` with that backend reported and no fallback.
- A-057 `backend::tiled_weights`, `web::tiled_weights`: multi-layer INT4, INT8, and FP16 runs match the reference on the `wgpu` and CPU SIMD backends with scratch bounded by one tile and no whole-model widening. On `mac-local` and `arm-gpu`, a quantised path that measures or is slowed below `dequant_ratio_min` is replaced by FP16 weights as `A-057` states; elsewhere the ratio is only recorded.
- A-071 `backend::cpu_deterministic`: outputs are byte-identical for different worker counts and forced steal orders. Fault: a reduction adds tiles in completion order.
- A-072 `backend::cpu_cross_isa`, `web::cpu_cross_isa`: x86-64, aarch64, and `wasm32` SIMD outputs, and the scalar outputs regenerated on each, agree with the stored reference within tolerance.
- A-073 `governor::fallback_lowest_tier`: an injected GPU failure selects the lowest resolution and precision tier.
- A-074 `backend::cpu_progress`: progress never decreases and every duration estimate is finite, including the first.
- A-075 `governor::peak_within_budget`, A-078 `governor::work_within_budget`, A-076 `governor::tightening_is_monotone`: hold over generated budget pairs, including budgets below the minimum tier.
- A-079 `native::measured_peak`: allocator peaks for every tier of the workload stay within their estimates, and an injected overrun raises the recorded estimate.
- A-080 `native::override_ratio`: on Real GPUs each enabled backend is within `override_ratio_max`, and a deliberately slowed one is disabled. `backend::multicore_ratio`: on `mac-local` and `arm-gpu`, four CPU workers meet `multicore_ratio_min` with a non-zero steal count, and a scheduler slowed below it is replaced by one worker.
- A-110 `backend::no_commit_after_loss`: a submission held back until after re-acquisition and then completed under the same fencing token leaves nothing in the store.
- A-121 `governor::inflight_cap`: on a mobile profile with no memory telemetry, an allocation that would pass `inflight_cap` is refused before it happens, and weights larger than the headroom are streamed. Fault: the cap is checked after allocation.
- A-124 `web::limits`: with granted limits reduced by the harness to the defaults and to lower values, every allocation stays within them.
- A-125 `web::f16_present_and_absent`: FP16 kernels are dispatched where the feature is present, and widening is per tile when it is masked.
- A-126 `webmobile::chunk_bound`: every chunk is below `mobile_chunk_max` on iOS and Android with and without `shader-f16`, with a desktop user agent, and in a browser of unknown host. Fault: the host class comes from the user agent.
- A-127 `backend::neutral_signatures`: a source rule over all Cargo features finds no vendor type in a trait signature.
- A-128 `native::required_backends`: Metal with MPS runs on `mac-local`, CUDA and Vulkan on `arm-gpu`, and Vulkan on the software adapters of `linux-ci` and the Android Emulator, each reporting its identity. The Vulkan crates depend directly on `ash`, and no NVIDIA library is linked or packaged. The Windows bundle holds the Vulkan and CUDA backends and the iOS Simulator bundle holds Metal, and there each reports itself unavailable or passes the same tests.
- A-129 `native::neural_paths`: each neural path passes the same contract tests as the GPU backends in the environment stated above and reports which device ran, the Windows bundle holds no Microsoft runtime file, and with the Windows ML package hidden the application names it and the workload completes on another backend. Fault: a path reports an accelerator it did not use.
- A-130 `backend::weight_version`: an incompatible format version is rejected before any dispatch.

### T-004 Disposable stage runtime, storage adapters, and recovery
depends: T-001
implements: A-006 A-017 A-018 A-019 A-021 A-027 A-035 A-037 A-045 A-052 A-055 A-058 A-059 A-080 A-083 A-099 A-100 A-101 A-102 A-103 A-104 A-105 A-106 A-107 A-108 A-109 A-111 A-112 A-113 A-123 A-131 A-132 A-133 A-134
verify: `python3 scripts/verify_task.py T-004` exits 0

Implement the stage runtime and the host adapters for the storage, digest, and lock traits of `T-001` in `crates/stage-runtime`, `crates/store-web`, and `crates/store-native`, which also deliver committed exports to the user's destination as `A-018` defines. The recovery state machine that applies the attempt-outcome table lives in `crates/orchestrator`.

- The mock stages, exact-export worker, parametric compiler, and decoder allocate, hang, crash, or finish on command.
- In test builds a recorder beneath the runtime and adapters, at the operating-system call or browser interface, keeps an ordered log of storage calls, digests, background notices, boundary starts and ends, and mock allocations. There it also pauses for the harness and injects storage errors, which tests the adapter's own classification. A boundary's end is process exit, a browser's `terminate()` call, or, on the threaded iOS host, the thread's return at a checkpoint and its allocator's destruction. A mock there returns within `cancel_interval_max` unless the test makes it hang, which only `runtime::unstoppable_thread` does.
- From outside the application, the harness kills or freezes processes by ID, through a root shell on the Android Emulator and directly elsewhere, including the iOS Simulator. It closes tabs, calls `terminate()` on browser workers, and relaunches on the same store (a persistent profile in Playwright). A second instance is another tab, or another process on that store (`simctl spawn` on iOS). It reads, flips, and deletes stored bytes directly, in browsers from a bare same-origin page.
- `tests/fixtures/storage/mapping_workload.json` is the named mapping workload: one generated 256 MiB artefact read in full from a warm file cache with digests verified, in sequential and seeded random chunk order. The baseline uses error-returning calls, and the worse ratio counts. Every other mapping test forces mapping on.

| Suite | Command | Environments |
| --- | --- | --- |
| `recovery` | `cargo test -p orchestrator --test recovery` | `linux-ci` |
| `runtime` | `scripts/native_stage_runtime.sh` (runs `cargo test -p stage-runtime -p store-native` or a minimal iOS or Android test-host application) | All hosts, `mac-local` |
| `web` | `npx playwright test tests/browser/stage-runtime.spec.ts` | Chromium, Firefox, and WebKit on `linux-ci` |
| `webmobile` | `npx wdio tests/browser/stage-runtime.mobile.conf.ts` | Mobile Safari on `macos-ci`, Chrome on the Android Emulator |
| `purity` | `scripts/check_purity.sh --self-test orchestrator` | `linux-ci` |
| `targets` | `scripts/check_targets.sh orchestrator` | `linux-ci`, `windows-ci`, `macos-ci` |

`host::` tests run in the `runtime`, `web`, and `webmobile` suites.

Claim tests:

- A-006 `host::boundary_ends_first`: after success, error, panic, cancellation, and timeout, the previous boundary's end is logged before the next stage or retry allocates. `runtime::degraded_fallback`: with isolation forced off, every release in the `A-006` fallback is logged, and the next budget is exactly one memory tier lower less unreclaimed memory.
- A-017 `host::storage_exhausted`: rejecting an artefact, an input, and a weight together names all three in the state, recorded with no unreserved capacity left, and relaunch resumes at the same tier. If the record cannot be written, relaunch probes capacity first.
- A-018 `host::torn_publish`: a kill at each write step, on every storage adapter, for artefacts, inputs, weights, and manifests with their markers, leaves no partial bytes under a published name. Each staged file's flush is logged before its publication: `F_FULLFSYNC` on Apple, `FlushFileBuffers` on Windows, `fsync` on Linux and Android, and the handle's `flush()` in browsers. `host::delivery`: an error and a kill at each step of delivering a mock export and its sidecar leave no partial file under a final name and never a solid without its sidecar, the failure is shown with its destination, and a repeat delivers matching digests without running a stage. A browser that offers only a download reports a hand-over. Fault: the final name is opened for writing.
- A-019 `recovery::marker_before_launch`: a kill inside the launch call finds a complete marker, for each heavy stage and exact export, and an unwritable marker prevents the launch. `recovery::marker_cleared`: rows 1 to 7, 9, and 14 of the attempt-outcome table clear it.
- A-021 `host::terminate_and_reclaim`: on cancellation and timeout, the boundary's end, handle release, and scratch deletion are logged before the stage and then the job is marked, on the iOS host for a thread that returns in time. A scratch file that cannot be deleted is quarantined, then deleted once the boundary's exit is observed or, if the process ends first, on restart. `runtime::unstoppable_thread`: on the iOS Simulator, a working thread checks for cancellation within `cancel_interval_max`, and one that hangs is retired: the job is marked while it still runs, its later commit changes nothing, its buffers are neither read by the next attempt nor counted as free, and they are reclaimed once the harness lets it return.
- A-027 `web::opfs_then_indexeddb`: handles are used wherever the harness can create one, an absent interface and a refused handle switch to chunked IndexedDB, and each publication is one strict-durability transaction, all as logged. `web::persistence_requested`: the request precedes the first job, and a refusal raises an event for the shell.
- A-035 `host::late_reply`: replies and commits replayed after cancellation, timeout, and relaunch, including a stage 5 export's, change nothing.
- A-037 `runtime::mmap_parity`: reads logged as mapped and unmapped return identical bytes.
- A-045 `recovery::artefact_evicted`: removing or corrupting artefacts, inputs, and weights names each one and returns no corrupt byte. `web::origin_cleared`: clearing the origin starts an empty store and raises the bundle-import event. `runtime::cache_cleared`: clearing the application's cache directory removes only cached weights: the job enters `artefact-evicted` naming them, and its inputs, artefacts, and manifest are intact.
- A-052 `recovery::adopt_final_commit`: a complete commit just before a timeout or cancellation completes the stage, with only the job `cancelled` in the second case. A partial tile commit does not. A kill at each write step of the adoption leaves a manifest that holds both the adopted output and the retired token, or neither.
- A-055 `targets::orchestrator`, A-123 `purity::orchestrator`: recovery adds no platform construct and compiles for every target.
- A-058 `web::one_worker_per_stage`: each heavy stage starts a new worker, terminated on every kind of exit.
- A-059 `host::sha256_adapter`: the host's digest adapter matches published SHA-256 vectors, in browsers through logged `SubtleCrypto.digest()` calls.
- A-080 `runtime::mmap_ratio`: the workload's ratio is recorded on each host, mapping is enabled there exactly when it is within `override_ratio_max`, and a deliberately slowed mapping is disabled.
- A-083 `recovery::export_worker_isolated`: a mock exact export runs in its own worker, and its timeout or crash ends only that attempt and leaves stage and job awaiting the user's choice.
- A-099 `host::commits_survive_rejection`: injected capacity, permission, and device errors leave earlier commits readable and unchanged. Fault: the old manifest is deleted before the new one is published.
- A-100 `recovery::reclaim`: the list shows jobs, weights, and unreferenced blobs with correct sizes. Deleting one frees space and the exhausted job then resumes. Nothing that a retained job references goes without confirmation. `host::collect_unreferenced`: when a job ends and when the store opens, exactly the blobs that `A-100` calls unreferenced disappear, tried with retained jobs, cached weights, and unfinished attempts, intakes, and imports.
- A-101 `host::storage_error`: permission and device errors enter `storage-error` naming the item and the error, and the job resumes once writes succeed.
- A-102 `recovery::resume_earliest_stage`: with items missing from several stages, work and requests begin at the earliest affected stage.
- A-103 `host::bit_flip_every_path`: a flipped bit is rejected through each read path, logged as used: mapped and unmapped natively, and IndexedDB and any available file handle in browsers.
- A-104 `host::no_overwrite`, A-105 `host::bit_flip_commit`, and A-134 `host::chunk_bound`: the `T-001` conformance cases pass on every storage adapter.
- A-106 `host::step_down`: a reported allocation failure and a mid-stage kill of the worker (where isolated), tab (in browsers), and whole process each resume one tier lower without re-running committed stages, and repeats reach the minimum tier. A kill between commit and marker clearing causes no step-down.
- A-107 `recovery::cpu_retry_once`: exhaustion at the minimum tier on a mock GPU backend retries once on the CPU at that tier, and exhaustion already on the CPU is not retried.
- A-108 `recovery::clean_halt`: exhaustion with no retry left halts without relaunching, keeps the checkpoint, and reports the failed stage's estimated peak in bytes with its derivation. Diagnostic geometry is offered as unitless on an uncalibrated job, with no printable or exact export. An exported bundle resumes on a host with a larger budget without re-running committed stages. `recovery::hostile_bundle`: a bundle with path-like names, a malformed manifest, mismatched blobs, or a self-consistent but unknown weight is refused without writing outside the store.
- A-109 `recovery::step_kind_routing`: process death during a mock parametric compile, an image decode in a thread, and an exact export follows rows 11, 12, and 13, a reported allocation failure during a compile row 9, the trap or death of an isolated mock decoder row 14, and a decoder's reported allocation failure or hang row 14, whether it is isolated or in a thread.
- A-111 `recovery::watchdog`: with default and changed limits on a mock clock, a stage that reports work units times out when it blocks its thread or repeats a heartbeat without progress, and runs past `stage_deadline` while it progresses. One that reports none times out at its deadline, `brep_timeout` for an exact export. A rerun with a longer limit completes. Fault: the timer runs in the worker.
- A-112 `host::suspended_time`: freezing the application past a shortened limit counts as one `watchdog_tick`. On the iOS Simulator and Android Emulator, native and browser, the harness also opens another application, and counted time stops at the logged background notice. Desktop environments assert only the freeze, since Playwright [cannot hide a page](https://github.com/microsoft/playwright/issues/3570).
- A-113 `host::single_owner`: under Web Locks in browsers and file locks natively, a second instance opens a live job read-only and takes over only once the first is killed or its tab closed.
- A-131 `runtime::preallocated_writes`: the file's allocated size covers the payload before the first logged write, a full disk returns an error before that write rather than a signal, and an unsupported preallocation still reports capacity errors.
- A-132 `runtime::mapping_policy`: an owned, committed, private artefact is logged as mapped. One on removable, networked, or user-visible storage (injected where a host lacks it), one whose job another instance owns, and an uncommitted file are read unmapped, and a writable mapping is refused.
- A-133 `runtime::helper_process`: on Linux, Windows, macOS, and Android each heavy stage has its own process ID, and the iOS test host reports the threaded fallback.

### T-005 Image ingestion, click-guided masking harness, and scale calibration
depends: T-001 T-004
implements: A-007 A-011 A-022 A-036 A-038 A-046 A-047 A-049 A-050 A-055 A-089 A-090 A-091 A-109 A-114 A-123 A-158
verify: `python3 scripts/verify_task.py T-005` exits 0

Implement ingestion and calibration in `crates/ingestion-calibration` and the scale-target detector in `crates/fiducial`.

- The required encodings are JPEG, PNG, and WebP, decoded by the same permissively licensed Rust decoders on every target. Any other encoding, including HEIC and AVIF, is `rejected` identically everywhere with a diagnostic that suggests converting the file. The pre-decode bounds are `image_bytes_max` and `image_pixels_max`, checked against the encoded size and the header's width times height.
- A host-neutral decoder-isolation trait has adapters built on the `T-004` worker and helper-process runtime. A host without isolation decodes in a thread, with rows 12 and 14 of the attempt-outcome table covering a fault. Each decode is one work unit.
- The metadata schema names lens and scale fields. Uncalibrated depth tags and pixel-only marker detections are never calibration signals.
- Scale solvers cover user measurements (endpoints on a posed view, or a reconstructed major axis), printed targets, and depth priors with a sensor error bound looked up by capture range in `configs/support_matrix.json`, which this task creates with no qualified sensor and `T-010` extends. A range outside the qualified ones has no bound. Camera-pose priors supply pose only.
- The masking harness runs any segmenter behind its contract, with and without click prompts, and hands foreground and background clicks to it in image coordinates.
- `tests/fixtures/calibration/manifest.json` states each fixture's object size, capture conditions, sample count, and origin (rendered or openly licensed photograph). The corners that OpenCV and the AprilTag C library, both installed as test tools only, find in its target images are stored beside it.

| Suite | Command | Environments |
| --- | --- | --- |
| `ingest` | `cargo test -p ingestion-calibration` | `linux-ci`, `windows-ci`, `macos-ci` |
| `fiducial` | `cargo test -p fiducial` | `linux-ci` |
| `web` | `npx playwright test tests/browser/ingestion.spec.ts` | Chromium, Firefox, and WebKit on `linux-ci` |
| `webmobile` | `npx wdio tests/browser/ingestion.mobile.conf.ts` | Mobile Safari on `macos-ci`, Chrome on the Android Emulator |
| `mobile` | `scripts/native_ingestion.sh` in the `T-004` test-host applications | iOS Simulator, Android Emulator |
| `purity` | `scripts/check_purity.sh --self-test ingestion-calibration fiducial` | `linux-ci` |
| `targets` | `scripts/check_targets.sh ingestion-calibration fiducial` | `linux-ci`, `windows-ci`, `macos-ci` |

Claim tests:

- A-007 `ingest::swap_components`: a segmenter and a calibration solver in separate crates replace the defaults with no sibling edits, and another major version is rejected.
- A-011 `ingest::scale_sources`: monocular depth, pose priors alone, metric tags, and pixel-only markers never set scale, while each listed signal does.
- A-022 `ingest::pre_decode_rejection`, `web::pre_decode_rejection`, `mobile::pre_decode_rejection`: unreadable, unsupported, over-byte, and over-pixel images are `rejected` with no pixel allocation recorded, the diagnostic for HEIC and AVIF suggests converting the file, and an image that proves corrupt during decoding is `rejected` with its buffer released. `ingest::required_encodings`, `web::required_encodings`, `mobile::required_encodings`: one valid file per required encoding decodes to the stored size and pixel digest, the same on every host. Fault: a platform decoder is used.
- A-036 `ingest::conflicting_signals`: same-type and cross-type pairs on both sides of `scale_conflict_max` and of a changed tolerance block or allow export, before and after reconstruction, until resolved.
- A-038 `mobile::sensor_priors`: with a mock sensor bridge, valid depth and pose priors are ingested, and absent, failed, or invalid ones fall back to user calibration and image poses.
- A-046 `ingest::missing_metadata`: images lacking lens metadata, scale metadata, or both are marked `uncalibrated`, and one with both is not.
- A-047 `ingest::empty_batch`: the failure names every submitted input with its own reason.
- A-049 `ingest::job_calibration_status`, A-050 `ingest::uncalibrated_blocks_export`: images without metadata but with an accepted signal can export, and images with full metadata but no signal are blocked from every printable and exact export request.
- A-055 `targets::ingestion_crates`, A-123 `purity::ingestion_crates`: both crates compile for every target and pass every purity rule.
- A-089 `ingest::signal_accuracy`: each signal type keeps error below `scale_error_max` on every fixture, judged on a dimension other than the reference. The depth case uses rendered depth with a known error, since no sensor is qualified.
- A-090 `ingest::depth_qualification`: with a synthetic qualifying record, a prior is accepted at a qualified range where its bound is below the limit for the object's size. It is refused when its sensor has no record, at a range the record does not cover, at a qualified range whose bound reaches the limit, and when metadata is valid but accuracy is not.
- A-091 `ingest::invalid_signals`: non-finite, zero, and negative values, degenerate endpoints and corners, a measurement shorter than `measurement_span_min`, a missing marker size, and missing depth metadata are each refused with their own diagnostic.
- A-109 `mobile::decoder_death`: on the threaded iOS test host, an image that kills the process is retried alone and `rejected` after a second death, while one unrelated death rejects nothing.
- A-114 `ingest::mixed_batch`, `web::mixed_batch`, `mobile::mixed_batch`: corrupt, unreadable, unsupported, trapping, hanging, memory-exhausting, and metadata-poor images in one batch leave every valid image accepted at an unchanged tier. On the iOS host the trapping image is left to `mobile::decoder_death`.
- A-158 `fiducial::detects_both_families`: in rendered and photographed oblique views of `DICT_6X6_250` and `tag36h11` targets, every target is found with its identifier and its corners within `corner_error_max`, and cluttered negative images give no detection. `fiducial::focal_length`: one oblique view of each family without metadata gives the known focal length within `focal_error_max`, and a frontal view is reported. Fault: a default focal length is returned. `fiducial::clean_room_record`: the crate's clean-room record passes. `fiducial::reference_corners`: pinned builds of OpenCV and the AprilTag C library, run again on the stored target images, find the stored corners within `corner_error_max`.

A further test, `ingest::masking_harness`: a mock segmenter receives every foreground and background click at its image position after the image has been scaled, a run without clicks reaches it with none, and changing a click changes the returned mask.

### T-006 Solid geometry engine, topological gate, printability, and printable export
depends: T-001 T-002 T-004
implements: A-007 A-009 A-012 A-013 A-028 A-040 A-042 A-043 A-055 A-061 A-062 A-082 A-092 A-123 A-135 A-137 A-138 A-139 A-140 A-141 A-142
verify: `python3 scripts/verify_task.py T-006` exits 0

Implement field extraction, repair, the topological gate, the printability analyser, normal integration, and the 3MF and STL writers in `crates/solid-engine`. Bind the kernels in the adapter crates `crates/manifold-adapter` and `crates/clipper-adapter`.

- Pad fields on the outside so that extraction always closes, and convert every generated mesh or triangle soup through the canonical field. Radiance and splat clouds are refused as input.
- Stage 4 runs in the `T-004` stage runtime: it repairs, rounds to the coordinates of the target format, gates, and analyses, and commits the rounded solid with its verdict and report. Facet pairs and wall samples are its work units. `crates/orchestrator` hands an exporter nothing but that artefact.
- The printability analyser implements the definitions in `A-013`. All four printer thresholds and the build volume are user settings.
- Clean-room records in `crates/solid-engine/PROVENANCE.md` cover the writers, repair, ray casting, self-intersection test, and normal integration.
- `configs/kernel_adapters.json` lists, for each adapter crate, the native geometry library that it may bind and the browser module that it may load. `scripts/check_geometry_boundary.py` rejects any other geometry, repair, or serialisation dependency or module outside the Rust workspace, and any use of a listed one outside its crate; the `A-025` exception is listed the same way. Bindings of other libraries, such as compute runtimes, are outside its scope and are kept out of the core by `scripts/check_purity.sh`. This task lists its two adapter crates, and a later task that binds a geometry library adds its own.

| Suite | Command | Environments |
| --- | --- | --- |
| `solid` | `cargo test -p solid-engine` | `linux-ci`, `windows-ci`, `macos-ci` |
| `gate` | `cargo test -p orchestrator --test export_gate` | `linux-ci` |
| `kernels` | `scripts/native_kernels.sh` (Boolean, offset, and serialiser fixtures, on mobile in the `T-004` test-host applications) | All hosts |
| `wasm` | `node --test tests/solid-wasm.test.mjs` | `linux-ci` |
| `boundary` | `python3 scripts/check_geometry_boundary.py --self-test`, then the same script on the workspace and `dist/pwa/` | `linux-ci` |
| `licence` | `python3 -m unittest -v tests.licence.test_t006` on every target's bundle | `linux-ci` |
| `purity` | `scripts/check_purity.sh --self-test solid-engine orchestrator` | `linux-ci` |
| `targets` | `scripts/check_targets.sh solid-engine orchestrator` | `linux-ci`, `windows-ci`, `macos-ci` |

Claim tests:

- A-007 `solid::swap_components`: a solid kernel, printability analyser, and exporter in separate crates replace the defaults, and another major version is rejected.
- A-009 `solid::field_extraction`: signed-distance and occupancy fields, including boundary-touching and ambiguous-saddle cases, extract to gate-passing meshes, a directly generated closed mesh and a triangle soup are converted through the field, and a splat cloud is refused.
- A-012 `solid::gate_predicates`, `wasm::gate_predicates`: for each of open, non-manifold, misoriented, self-intersecting, degenerate (short edge, small face, duplicate vertices, folded faces), and non-positive-volume input, an unrepairable fixture is detected and blocked with the same verdict on both builds. A coincident zero-clearance contact fails. `solid::exact_predicates`, `wasm::exact_predicates`: on nearly degenerate facets for which `f64` evaluation is shown to give the wrong sign, every predicate matches the answer from rational arithmetic. Fault: predicates use `f64` with a tolerance. `gate::stored_coordinates`: through the orchestrator, for 3MF and STL, the coordinates re-read from the exported file equal those in the gated artefact bit for bit, and a solid that is valid in working precision but folds or crosses once rounded is repaired or blocked, never exported in that state. Fault: the verdict is computed before rounding. `gate::check_dies_or_hangs`: a kill and a hang during rounding, the gate, and the analysis follow rows 10 and 4 of the attempt-outcome table, and nothing is exported. Fault: the check runs in the orchestrator. `gate::exporter_cannot_bypass`: the orchestrator never hands a failing solid to a permissive mock exporter, which does receive a passing one. Fault: the exporter is called before the gate.
- A-013 `solid::known_answers`: analytic solids with known wall thickness, overhang area, body count, and toppling angle match within tolerance, including a flat base, an enclosed void, a point contact, an already unstable solid, and two bodies. Each verdict flips when its threshold changes. `gate::report_required`: 3MF and STL export each fail when the report cannot be produced.
- A-028 `kernels::booleans`: union, difference, and intersection fixtures pass on every host, native builds link the upstream `manifold` library through its adapter crate, and any substituted kernel passes the same fixtures. `wasm::booleans`: results agree with native within tolerance with equal topology. `wasm::kernel_payload`: locked versions and file sizes match, within `kernel_payload_max`. `boundary::kernel_isolation`: each kernel is bound only in its listed crate.
- A-040 `solid::provenance_survives`: a mixed fixture keeps its tags through repair, re-voxelisation, thickened rebuild, Booleans, and export, and every new face is `inferred`.
- A-042 `solid::automatic_repair`: repairable input for each gate predicate is repaired identically on repeat runs and passes the gate. Unorientable input uses flood fill. A thin fin that moves beyond `repair_deviation_max` blocks export with a defect report. `solid::thickened_rebuild`: the offer carries the warning of `A-042`, declining emits nothing, confirming exports only if the rebuilt solid passes, and a rebuild that still fails emits nothing.
- A-043 `solid::uncalibrated_report`: the wall-thickness and build-volume verdicts are both `blocked (uncalibrated)`, and everything else equals the calibrated report.
- A-055 `targets::solid_engine`, A-123 `purity::solid_engine`: the crate and the orchestrator compile for every target and pass every purity rule.
- A-061 `solid::export_round_trip`: 3MF and STL files re-read by an independent test parser to the same facets, dimensions, and volume. `solid::writer_versions`: the lockfile resolves `zip` to 9.10.1 and `quick-xml` to 0.43.0, and `crates/solid-engine` uses both. `solid::clean_room_records`: each listed record passes.
- A-062 `licence::real_bundle`: every target's bundle holds both kernels and contains no excluded tool. `boundary::excluded_packages`: the real workspace and bundle hold none of the excluded JavaScript packages.
- A-082 `solid::export_buffer`: peak buffer stays within `export_buffer_max` for meshes whose files are smaller than, near, and several times that bound, for seekable and non-seekable sinks.
- A-092 `solid::report_repeatable`: repeat runs give exactly equal reports.
- A-135 `kernels::offsets`, `wasm::offsets`: offset and polygon Boolean fixtures pass on every host and in WebAssembly, and native builds link the vendored `Clipper2_2.0.1`. The suite also runs the fixtures on `clipper2-rust` as a test-only dependency and reports whether it passes, which decides the `A-135` trigger and never fails the task.
- A-137 `solid::self_intersection_exhaustive`, `wasm::self_intersection_exhaustive`: a single tiny crossing in a dense mesh is found with a constrained budget, a check stopped early blocks export, and the pair count is recorded for the densest fixture. Fault: pairs are sampled.
- A-138 `solid::wall_sampling`, `wasm::wall_sampling`: a thin fin narrower than the default grid is found, spacing and error stay within `wall_spacing_max` and `wall_error_max` under a constrained budget, and an unfinished run reports `incomplete`.
- A-139 `solid::repair_methods`, `wasm::repair_methods`: winding-number and flood-fill repair pass on both builds within tolerance of each other's native result.
- A-140 `solid::relief_from_normals`: a normal map with depth discontinuities becomes a slab that passes the gate, matches a known height field, is tagged as `A-140` states, and carries the notice of what was not recovered.
- A-141 `solid::provenance_sidecar`: every facet's tag is recovered from the sidecar of a 3MF and an STL file, and a sidecar whose file digest differs is rejected. Fault: tags are written in input order.
- A-142 `kernels::serialise_identical`, `wasm::serialise_identical`: the same mesh gives, on repeat runs, files whose digests equal the ones stored in `tests/fixtures/solid/serialised.json` on every host and in WebAssembly. Fault: the archive carries the current time; numbers use the host's locale.

### T-007 Parametric representation, compiler, and exact CAD worker
depends: T-001 T-002 T-004 T-006
implements: A-007 A-010 A-012 A-013 A-016 A-021 A-023 A-029 A-040 A-044 A-048 A-055 A-060 A-062 A-063 A-064 A-083 A-086 A-087 A-088 A-097 A-109 A-111 A-115 A-116 A-117 A-123 A-135 A-136 A-141 A-143 A-144 A-146 A-147 A-148
verify: `python3 scripts/verify_task.py T-007` exits 0

Implement the parametric representation, its canonical serialisation, the contour tracer with its provenance record, the default `manifold-3d` compiler, and the shared boundary-representation trait in `crates/cad-ir`. Build the browser worker in `packages/brep-worker` and the native adapter in `crates/occt-adapter`, and add that crate to `configs/kernel_adapters.json`.

- The compiler records each step in the attempt marker, checks every declared feature for a geometric effect, reads the user's build volume, and makes at most `repair_retries_max` repair retries, listed in the compile report artefact. Each compiled feature is one work unit.
- The versioned bridge contract between Rust and the browser worker is part of the trait.
- Exact solids are checked and measured as `A-012` and `A-013` define, with tessellation parameters pinned to `tess_chord_max` and `tess_angle_max`. After writing a STEP file each adapter reads it back, matches its faces to the tagged ones, and writes the `A-141` sidecar.
- A user setting disables the exact worker.
- The relink kits for iOS and Android contain the OCCT source, patches, build scripts, and a script that rebuilds, relinks, and re-signs with an identity passed as an argument.
- For the `A-016` fallback, any crate that implements the trait fills the exact-kernel slot by a build setting that leaves OCCT out. `scripts/try_exact_kernels.sh` runs each permissively licensed candidate that the architecture names through the conformance fixture and writes `reports/exact_kernel_candidates.json` with the result of every case. A candidate that passes them all becomes the store-signed kernel; if none does, the report says that a commercial licence is needed.
- `configs/brep_measurements.json` records payload, peak memory, and cold start of both kernels in every environment that runs them. `brep_timeout` stays at its default until a device record supplies a better value.
- The conformance fixture `tests/fixtures/brep/conformance.json` covers sketches, extrusions, Booleans, fillets, and chamfers with expected geometry and analytic surface types.
- A mock dispatcher with a mock organic route records every call and mesh it produces, because the real ones arrive in `T-008`. A mock proposer supplies repaired representations for retries.

| Suite | Command | Environments |
| --- | --- | --- |
| `cad` | `cargo test -p cad-ir` | `linux-ci`, `windows-ci`, `macos-ci` |
| `occt` | `scripts/native_occt.sh` (builds OCCT, then runs the fixtures, on mobile in the `T-004` test-host applications) | All hosts |
| `wasm` | `node --test tests/cad-wasm.test.mjs` | `linux-ci` |
| `web` | `npx playwright test tests/browser/brep-worker.spec.ts` | Chromium, Firefox, and WebKit on `linux-ci` |
| `webmobile` | `npx wdio tests/browser/brep-worker.mobile.conf.ts` | Mobile Safari on `macos-ci`, Chrome on the Android Emulator |
| `kernelslot` | `scripts/try_exact_kernels.sh`, then `cargo test -p cad-ir --test kernel_slot` | `linux-ci` |
| `sinks` | `python3 scripts/check_brep_sources.py --self-test`, then the same script on the workspace | `linux-ci` |
| `licence` | `python3 -m unittest -v tests.licence.test_t007` on every target's bundle | `linux-ci` |
| `purity` | `scripts/check_purity.sh --self-test cad-ir` | `linux-ci` |
| `targets` | `scripts/check_targets.sh cad-ir` | `linux-ci`, `windows-ci`, `macos-ci` |

Claim tests:

- A-007 `cad::swap_compiler`: a parametric compiler and a boundary-representation kernel in separate crates replace the defaults, and another major version of either contract is rejected. Fault: the major version is ignored.
- A-010 `cad::schema_and_fuzz`: valid fixtures compile to expected geometry, and a fuzz corpus is rejected without execution, panic, or hang. Fault: an unknown operation is skipped; nesting depth is unbounded. `sinks::no_dynamic_execution`: the compiler and the worker contain no `eval`, `Function`, string timer, unpinned dynamic import, process spawning, or untrusted library loading. Fault: each sink, in turn.
- A-012 `web::exact_gate`, `occt::exact_gate`: a failing exact solid for each gate predicate blocks STEP on both kernels, whether the exact solid or only its tessellation fails. Fault: only the kernel's own check runs; only the tessellation is checked.
- A-013 `web::exact_report`, `occt::exact_report`: every STEP file carries a report, identical on repeat runs. Fault: the report is skipped for STEP. `cad::fallback_report`: so does every faceted fallback. Fault: the report is skipped for the fallback.
- A-016 `web::swap_kernel_module`, `occt::swap_library`: replacing only the kernel module in the browser, and only the library on desktop hosts, with one that carries a marker string makes the next STEP export report that marker, without rebuilding the core and with local re-signing on macOS. Fault: the original is loaded from a second copy. `occt::relink_kit`: on the iOS Simulator and Android Emulator the kit rebuilds a marked library, relinks, and re-signs it with a throwaway identity and no core source, and STEP export then reports the marker. Fault: the kit packages the original library. `kernelslot::replacement_kernel`: with OCCT left out of the build, a mock kernel in the slot exports through the shared trait. Fault: exact export names OCCT directly. `kernelslot::permissive_candidates`: the candidate report holds a fresh result for every conformance case of each named candidate. Fault: a failed case is omitted.
- A-021 `web::export_timeout`, `occt::export_timeout`, A-111 `web::export_rerun`, `occt::export_rerun`: a hung export ends at a shortened `brep_timeout`, stage and job await the user's choice instead of becoming `timed-out`, and a slow export that hit the limit completes when the user reruns it with a longer one. Fault, in turn: the job is marked `timed-out`; the rerun keeps the old limit.
- A-023 `cad::failure_diagnostics`: error, timeout, crash, empty, below-`volume_min`, non-finite, over-`build_volume`, open, and non-manifold results, and partial solids whose feature failed, is missing, or has no effect, each give a reason. Attributable cases name the feature and operation, and the others name the last attempted step. Fault: the effect check is skipped; the feature name is dropped.
- A-029 `web::lazy_worker`: STEP export runs `replicad` 1.2.2 with `replicad-opencascadejs` 1.2.1 in a worker, the byte sizes match, no `replicad_multi` file ships, and a mismatched bridge version is rejected before execution. Fault: another version; the bridge version is not compared. `sinks::worker_glue_only`: the worker contains only `replicad`, the loader, and the bridge glue. Fault: a geometry function in the glue.
- A-040 `web::step_provenance`, `occt::step_provenance`, A-141 `web::step_sidecar`, `occt::step_sidecar`: a STEP file exported by each kernel from a fixture with both tags is read back, every face finds its tag in the sidecar, extruded side and rear faces are `inferred`, and a sidecar whose file digest differs is rejected. Fault, in turn: a fillet's new face is tagged `measured`; faces are keyed in the kernel's internal order.
- A-044 `licence::exact_kernels`: each bundle that ships an exact kernel holds its complete compliance bundle. Fault: each part is removed, in turn, for each kernel.
- A-048 `cad::handoff`: accepting the offer calls the mock organic route once with the same views, masks, poses, signals, and calibration status. Fault: the calibration status is reset.
- A-055 `targets::cad_ir`, A-123 `purity::cad_ir`: the crate compiles for every target and passes every purity rule. Fault, in turn: a Unix-only import; a `cfg` gate.
- A-060 `cad::contour_fixture`: a concave, holed, and curved raster traces to the expected contours and area, and the provenance record is complete. Fault: holes are dropped; a record field is empty. `sinks::tracer_is_rust`: contour tracing exists only in `crates/cad-ir`. Fault: a JavaScript tracer.
- A-062 `licence::excluded_tools`: the bundles with an exact kernel contain no excluded tool. Fault: an excluded library is added.
- A-063 `occt::step_conformance`: every host exports STEP with analytic surfaces from a dynamically linked OCCT that is not loaded at start-up. Fault: OCCT is linked at start-up; faces are exported as facets.
- A-064 `web::runtime_failure_prompt`, `occt::runtime_failure_prompt`: an injected crash, timeout, failed fillet, failed chamfer, failed Boolean, and gate failure each name the feature and the losses and wait for confirmation. Declining exports nothing. Confirming exports a gated mesh with no STEP, and a failing mesh compile gives the `A-023` diagnostic. Fault: the mesh is exported without confirmation; the losses are not named.
- A-083 `occt::isolated_worker`, `web::isolated_worker`: a kernel crash leaves the orchestrator running wherever isolation exists. Fault: the kernel runs in the orchestrator.
- A-086 `cad::canonical_form`, `wasm::canonical_form`: equal values built with different field order, signed zeros, and omitted defaults serialise to identical bytes on both builds. Fault: signed zero is kept; defaults are omitted.
- A-087 `cad::repeat_compile`, `web::repeat_compile`, `occt::repeat_compile`: every fixture compiles to identical geometry and topology on repeat runs of each kernel. Fault: features are applied in hash order.
- A-088 `wasm::cross_target_compile`: every fixture matches native within tolerance with equal topology. Fault: one build uses a coarser tessellation.
- A-097 `web::organic_job_loads_no_kernel`: a mock organic job that runs to a 3MF export fetches no byte of the exact kernel, and a STEP export in the same session does. Fault: the module is preloaded.
- A-109 `cad::compile_death`: a compile that kills an unisolated host process yields the `A-023` diagnostic with the last attempted step, and retries only after confirmation. Fault: it is retried automatically one tier lower.
- A-115 `cad::retry_limit`: a repairable fixture succeeds within the limit, an unrepairable one stops exactly at it, and the compile report artefact lists each retry with its error and result. Fault: one retry too many; the last retry is not recorded.
- A-116 `cad::no_repair_no_export`: each failing result writes no file and never calls solidifying repair, which a control case does call. Fault: an open result is repaired.
- A-117 `cad::no_silent_substitution`: declining or ignoring the handoff calls no organic route, while accepting it does. Fault: the route starts on failure.
- A-135 `cad::contour_offset`, `wasm::contour_offset`: the traced contours are offset by `Clipper2` to the expected area. Fault: the offset is skipped.
- A-136 `cad::contour_bytes`, `wasm::contour_bytes`: contour output equals the stored digest on repeat runs and on every build. Fault: interpolation uses floating point.
- A-143 `web::no_shared_memory`: STEP export works on a server that sends no COOP or COEP header, and no `SharedArrayBuffer` is created. Fault: the worker creates shared memory when it can.
- A-144 `occt::isolation_mode`: desktop hosts and Android run OCCT in a helper process, and iOS reports the threaded framework. Fault: outside iOS, OCCT runs in a thread.
- A-146 `web::conformance`, `occt::conformance`: both kernels pass the one conformance fixture through the shared trait. Fault: one kernel skips chamfers.
- A-147 `web::worker_unavailable`, `occt::worker_unavailable`: an exact worker that is offline and uncached (in browsers) or disabled by the user is reported as omitting STEP, and 3MF or STL is exported with no prompt. Fault: a prompt appears; the omission is not reported.
- A-148 `cad::faceted_fillets`: fillets and chamfers stay within the tessellation tolerances and the report names the lost analytic surfaces. Fault: the angular tolerance is ignored; the loss is not reported.

Two further tests, `web::measurements_recorded` and `occt::measurements_recorded`, fail when an environment's payload, peak memory, or cold-start record is missing from `configs/brep_measurements.json`. Fault: one record is deleted.

### T-011 Measured reconstruction in Rust and weight-free routes
depends: T-001 T-002 T-003 T-004
implements: A-007 A-025 A-038 A-040 A-055 A-066 A-122 A-123 A-150
verify: `python3 scripts/verify_task.py T-011` exits 0

Port the measured route of `WebSfM` `v1.2.0` (MIT) into the core crate `crates/measured-recon`, and build the weight-free components of the Phase 1 component table beside it.

- Port track building, depth-map filtering and fusion, and export from upstream JavaScript to Rust, keeping upstream notices. Run feature matching and depth estimation on the `T-003` backends.
- Expose registration on its own, returning poses and per-view reprojection errors, so that small sets can use it without dense reconstruction.
- Implement silhouette carving, clean-room graph-cut segmentation with and without click seeds, silhouette inflation, and Lambertian photometric stereo, each behind its `T-001` contract and each deterministic. `crates/measured-recon/PROVENANCE.md` names the sources consulted for the graph cut with their licences and the files it covers.
- Use pose and depth priors as `A-038` defines: poses that agree with matched features replace registration for a small set, and depth bounds the measured route's search and carves what silhouettes cannot show.
- Compute the `A-040` support test from the views that triangulate each region and from an accepted calibrated depth prior where one exists.
- Reference outputs under `tests/fixtures/measured/` come from upstream `WebSfM` runs on the fixture photo sets. `scripts/measured_references.sh` fetches the upstream source by pinned digest, runs it in Chromium, and records with each output that digest and those of its input photos.
- The small scene is a photo set that fits the memory of every host. The rendered fixtures (masks, normals, silhouettes, and a bowl whose cavity no silhouette shows) come with known answers.

| Suite | Command | Environments |
| --- | --- | --- |
| `recon` | `cargo test -p measured-recon` | `linux-ci`, `windows-ci`, `macos-ci`, `mac-local`, `arm-gpu` |
| `web` | `npx playwright test tests/browser/measured-recon.spec.ts` | Chromium, Firefox, and WebKit on `linux-ci` and `mac-local` |
| `webmobile` | `npx wdio tests/browser/measured-recon.mobile.conf.ts` | Mobile Safari on `macos-ci`, Chrome on the Android Emulator |
| `mobile` | `scripts/native_measured_recon.sh` in the `T-004` test-host applications | iOS Simulator, Android Emulator |
| `reference` | `scripts/measured_references.sh --check` | `linux-ci` |
| `boundary` | `python3 scripts/check_recon_boundary.py --self-test`, then the same script on the workspace | `linux-ci` |
| `licence` | `python3 -m unittest -v tests.licence.test_t011` on every target's bundle | `linux-ci` |
| `purity` | `scripts/check_purity.sh --self-test measured-recon` | `linux-ci` |
| `targets` | `scripts/check_targets.sh measured-recon` | `linux-ci`, `windows-ci`, `macos-ci` |

Claim tests:

- A-007 `recon::swap_reconstruction_model`: a reconstruction model in a separate crate replaces the measured route, and another major version is rejected. Fault: the major version is ignored.
- A-025 `boundary::no_script_geometry`: no upstream JavaScript stage is present in the workspace. Fault: each ported stage's upstream file, in turn.
- A-038 `recon::priors_used`: with rendered pose and depth priors, a small set is carved without registration running and the bowl's cavity is opened, with a depth prior of unknown scale as well. Without the depth prior the cavity stays filled, a pose prior that disagrees with the matched features is discarded and registration runs, and in the measured route the depth prior narrows the logged depth search. Fault: the pose prior is ignored; a wrong pose prior is trusted; the depth prior is ignored; its unfitted scale is used.
- A-040 `recon::support_test`: regions on both sides of `support_views_min`, `support_reprojection_max`, and `support_depth_max` are tagged accordingly, and an interpolated region without support, and one seen only by an unqualified depth prior, are `inferred`. Fault: two views suffice; an unqualified prior counts as support.
- A-055 `targets::measured_recon`, A-123 `purity::measured_recon`: the crate compiles for every target and passes every purity rule. Fault, in turn: a Unix-only import; a `cfg` gate.
- A-066 `recon::registration_only`: a small set of raw photographs without pose priors yields poses and reprojection errors and reaches carving, with no dense stage run. Fault: dense matching runs. `recon::carving`: the carved hull matches its reference and is identical on repeat runs. Fault: one view is skipped.
- A-122 `recon::weight_free_components`: with no network and no weights, on rendered fixtures with known answers, the segmenter reaches `mask_iou_min` with and without clicks and a click selects the object it falls on; inflation gives a closed field whose silhouette matches the mask within tolerance and which is thickest inside it; and photometric stereo on a stack of `relief_images_min` lightings stays within `normal_error_max`. Fault: the mask is inverted; clicks are ignored; inflation returns a slab; the light direction is fixed. `recon::weight_free_repeatable`: every component gives identical bytes on repeat runs, also with other worker counts. Fault: the graph cut is seeded from the clock.
- A-150 `recon::matches_upstream`: the Rust route reproduces the reference poses and, compared in both directions so that missing surface counts, the reference surfaces, within tolerance. Fault: track building drops one view; fusion skips its filter. `recon::small_scene`, `web::small_scene`, `mobile::small_scene`: the small scene is reconstructed within tolerance of its reference on every host and browser, and the run reports the `T-003` backend that executed matching and depth estimation, which is WebGPU wherever the conventions require an adapter. Fault: matching runs outside the `ComputeBackend` contract; one stage is a stub. `reference::from_upstream`: a fresh upstream run agrees with every stored output within tolerance, and its recorded digests match. Fault: a stored output came from the port; one input photo differs.

Two further tests, `licence::ported_code` and `licence::segmenter_record`: every bundle with the port carries the upstream MIT notice and passes the checker, and the graph cut's provenance record has every field and names files that exist. Fault, in turn: the notice is removed; a field is empty.

### T-008 Dispatcher, weight delivery, and Phase 1 pipeline
depends: T-001 T-002 T-003 T-004 T-005 T-006 T-007 T-011
implements: A-003 A-007 A-008 A-009 A-010 A-011 A-012 A-013 A-014 A-017 A-018 A-023 A-024 A-025 A-030 A-033 A-034 A-036 A-040 A-041 A-045 A-048 A-049 A-050 A-051 A-053 A-054 A-055 A-065 A-066 A-067 A-079 A-081 A-084 A-093 A-094 A-095 A-096 A-102 A-103 A-117 A-118 A-119 A-121 A-122 A-123 A-149 A-151 A-152 A-153
verify: `python3 scripts/verify_task.py T-008` exits 0

Build the dispatcher and the inference runtime in `crates/orchestrator`, the registry trait with its browser adapter `crates/fetch-web` and native adapter `crates/fetch-native`, and the adapters for the weights in the Phase 1 component table.

- Dispatch by mode, then by relief selection, then by photo count and registered coverage as `A-008` defines. Accept the user's marked parametric regions, view axes, extrusion depth, and route override.
- Fill each slot from the entries of `manifests/deps.json` that `T-002` has cleared, and from the `T-011` components for every slot without one. Record each weight's version, precision, size, digest, ancestry, and terms. `scripts/build_dist.sh` builds from the manifest it is given, so a test can build from an edited copy.
- Ship the trust anchor with the application, holding one digest per `store_chunk_max` chunk of each weight. The accepted media types are `application/octet-stream` and `application/wasm`, with parameters ignored and a missing header refused.
- `tests/fixtures/weights/signatures/` records the operators, inputs, and outputs of every weight in the table, read from its published model files. From each, `scripts/make_synthetic_weight.py` makes a small network with narrow layers and fixed random values, so every adapter can run whatever has been cleared.
- `tests/fixtures/phase1/benchmark.json` lists rendered fixtures and openly licensed photographs with known masks, normals, poses, or reference scans for every slot. They include click prompts, lighting stacks, and dense photo sets of small tabletop objects.
- `scripts/phase1_baseline.py` runs each slot's weight-free component and every cleared weight over that list and writes the committed report `reports/phase1_baseline.json` with a quality metric (mask overlap, surface distance, normal angular error, or pose error), download size, and peak memory for each. A cleared weight that does not beat the slot's weight-free component on that metric is taken out of the slot.

| Suite | Command | Environments |
| --- | --- | --- |
| `e2e` | `cargo test -p orchestrator --test phase1_e2e` with networking disabled | `linux-ci`, `mac-local` |
| `weights` | `cargo test -p orchestrator --test phase1_weights`, with cleared weights provisioned by digest | `mac-local`, `arm-gpu` |
| `baseline` | `python3 scripts/phase1_baseline.py --check`, which reruns every component and compares the committed report | `mac-local` |
| `fetch` | `scripts/native_fetch.sh` against a local mock HTTPS registry | All hosts |
| `web` | `npx playwright test tests/browser/registry-fetch.spec.ts` against the same registry | Chromium, Firefox, and WebKit on `linux-ci` |
| `webmobile` | `npx wdio tests/browser/registry-fetch.mobile.conf.ts` against the same registry | Mobile Safari on `macos-ci`, Chrome on the Android Emulator |
| `boundary` | `python3 scripts/check_geometry_boundary.py --self-test`, then the same script on the workspace and `dist/pwa/` | `linux-ci` |
| `licence` | `python3 -m unittest -v tests.licence.test_t008` on every target's bundle | `linux-ci` |
| `purity` | `scripts/check_purity.sh --self-test orchestrator` | `linux-ci` |
| `targets` | `scripts/check_targets.sh orchestrator` | `linux-ci`, `windows-ci`, `macos-ci` |

The `e2e` suite uses small deterministic mock models where a neural output is needed. The `weights` suite uses no mock. An assertion there about a named weight applies once `T-002` has cleared that weight and the baseline report keeps it in its slot. Otherwise the same test asserts that the weight is absent from the build and that its slot runs another kept weight or the weight-free component, and its only fault is a build that ships the weight, so the suite neither skips nor depends on a clearance it cannot obtain; `e2e::adapter_graphs` proves the weight's adapter either way.

Claim tests:

- A-003 `weights::budgets_drive_stages`: at several budgets on one host, executed stages use the governor's five parameters and its chosen weight. Fault: a stage uses a fixed grid resolution.
- A-007 `e2e::swap_components`: a segmenter, reconstruction model, and inference runtime in separate crates replace the defaults, and another major version is rejected. Fault: the major version is ignored.
- A-008 `e2e::route_selection`: fixtures on both sides of `dense_views_min`, `dense_spread_min`, and `dense_overlap_min`, including many photos without overlap, select the defined route, sets without registered coverage never reach the measured route, and a mock sparse-view model is chosen when present. Fault: one threshold is ignored, in turn. `e2e::registration_failure`: a dense set that fails registration, and one with insufficient coverage, each give a diagnosis and an offer that starts the sparse-view route only when accepted. Fault: the route starts without the offer.
- A-009 `e2e::field_lineage`: every organic route, including relief and the organic part of a hybrid job, exports a mesh whose digest lineage leads to its persisted field. Fault: a generated mesh is exported directly.
- A-010 `e2e::parametric_lineage`: single-view, multi-view, and hybrid parametric outputs each compile from a persisted representation. Fault: the multi-view route builds its solid directly.
- A-011 `e2e::scale_from_signal`: a model that emits a conflicting scale never changes the exported dimensions. Fault: the model's scale is applied.
- A-012 `e2e::gate_every_route`, A-013 `e2e::report_every_route`: every route's export passes the gate with a report, and an unrepairable result exports nothing. Fault, in turn: the hybrid route skips the gate; the relief route omits the report.
- A-014 `licence::phase1_lineage`: every shipped weight has a complete, cleared ancestry. In a copy of the manifest with one synthetic weight cleared, the rebuilt bundle ships that weight, and removing the clearance of it or of any ancestor removes it. Fault: the build ignores an ancestor's status.
- A-017 `e2e::quota_while_caching`: a rejected weight write and a rejected artefact write each enter `storage-exhausted` naming the item and resume at the same tier. Fault: the weight is not named.
- A-018 `e2e::kill_while_caching`, A-103 `e2e::corrupt_cached_weight`: an interrupted weight write leaves nothing visible, and a flipped bit in a cached weight returns no byte of its chunk. Fault, in turn: chunks are published as they arrive; cached weights are read unchecked.
- A-023 `e2e::composition_failures`, A-048 `e2e::handoff`: a hybrid composition that fails, and a multi-view job whose intersection fails and whose primary-view extrusion then fails as well, each block export with a diagnostic and offer the handoff, which preserves the listed state. Fault, in turn: the partial solid is exported; the masks are dropped.
- A-024 `fetch::rejected_downloads`, `web::rejected_downloads`: HTTP 4xx and 5xx, stall, timeout, refused connection, transport-security error, captive-portal page, wrong or missing media type, truncation, a wrong digest in the first and last chunk, a wrong payload with a matching served digest, a response without cross-origin permission (in browsers), and a weight absent from the trust anchor each leave no entry in the artefact store or HTTP cache, the latter shown by the next request reaching the registry in full. `T-010` checks the service-worker cache of the application itself. Fault: verified chunks are kept after a failure; the request allows HTTP caching; the served digest is trusted. `fetch::slow_link`, `web::slow_link`: with a shortened `download_timeout`, a steady response that takes several times that limit in total but stays within it for each chunk is stored. Fault: the limit covers the whole weight.
- A-025 `boundary::no_script_geometry`: the workspace and the built bundle contain no geometry or export logic outside the Rust modules and the `A-025` exception. Fault: a JavaScript mesh writer.
- A-030 `e2e::role_selection`, `weights::component_roles`: default settings use `ormbg`, `BiRefNet_lite` loads only when selected, `TripoSR` replaces `TRELLIS v1` where the memory budget cannot hold it, and `MDT-dist` never loads unless selected; the first test uses synthetic weights for all of them. Fault: ample memory selects `MDT-dist`; the budget is ignored. `e2e::adapter_graphs`: a synthetic weight for every table entry, including all three `SAM 2.1 tiny` precisions with clicks, runs through its adapter to an output of the slot's schema that changes with the input. Fault: one adapter returns a constant; one is missing. `weights::real_inference`: every weight kept in a slot runs on two different inputs of that slot (photographs, or lighting stacks for relief) with different outputs, and beats the slot's weight-free component on the benchmark metric; a cleared weight that does not beat it is absent from the build. Fault: the output of the first input is reused; the weight is replaced by random values; a losing weight is shipped. `baseline::report_current`: the committed report covers every slot and every cleared weight, and rerunning gives the same metrics within tolerance, the same sizes, and peak memory within the estimate. Fault: a slot is missing; one metric is edited by hand.
- A-033 `e2e::mode_routing`: each mode runs its own route, changing a hybrid job's marked regions changes what the parametric sub-route builds, and a hybrid job with none is diagnosed. Fault: the marking is ignored.
- A-034 `licence::phase1_commercial`: every table entry, including optional ones, has a commercially usable licence. Fault: one optional entry is non-commercial.
- A-036 `e2e::conflict_blocks_export`, A-049 `e2e::calibration_status`, A-050 `e2e::uncalibrated_blocks_export`: invalid and conflicting signals, including a conflict found after reconstruction, block export until resolved, a job is `uncalibrated` exactly when it has no accepted signal, and such a job exports nothing printable. Fault, in turn: the later conflict is ignored; metadata sets the status; 3MF export skips the check.
- A-040 `e2e::tags_per_route`: every route's tags match expectation, with generated geometry `inferred` even where a photo shows it. Fault: the single-image route tags the visible side `measured`.
- A-041 `e2e::manual_override`: on a job of each type, the selected route runs instead of the automatic one, with tags, gate, and report applied, and one whose minimum inputs are missing is refused. Fault: the override is ignored for dense sets.
- A-045 `e2e::evicted_weight`, A-102 `e2e::resume_after_eviction`: evicting weights, inputs, and artefacts during a real pipeline names them and resumes from the earliest affected stage. Fault, in turn: the weight is not named; the job restarts from its inputs.
- A-051 `e2e::all_views_forwarded`, A-094 `e2e::view_usage`: at the minimum tier every accepted digest reaches the route, each view is reported once with the right status, and perturbing a view changes the output or raises a mismatch. Fault, in turn: one view is pruned; a checked view is reported `conditioned`.
- A-053 `e2e::offline_routes`, A-119 `e2e::missing_weights`: with a full, partial, and empty weight store, every route whose own weights are present completes offline, and the others end in the resumable state. Fault, in turn: a stage opens a connection; the job fails instead.
- A-054 `e2e::weight_identifiers`: missing and rejected weights are both shown by exact identifier. Fault: only the slot is named.
- A-055 `targets::orchestrator`, A-123 `purity::orchestrator`: the crate compiles for every target and passes every purity rule. Fault, in turn: a Unix-only import; a `cfg` gate.
- A-065 `e2e::single_view_parametric`, A-095 `e2e::extrusion_depth`: a job without a depth asks for it and exports nothing, and with one it produces the expected solid with side and rear faces `inferred`. Fault, in turn: the contour's holes are lost; a default depth is used.
- A-066 `e2e::small_set_rules`: each eligibility threshold and the secondary-view tolerance flips the outcome at its default and at a changed value, carving warns about filled concavities, mismatches and unregistrable views are reported, and branch choice repeats. Fault: one threshold is ignored, in turn; a mismatch is not reported. `weights::pinned_seed`: repeat and cross-backend runs agree within tolerance or rerun on the CPU. Fault: the seed is random.
- A-067 `licence::no_restricted_checkpoint`, A-153 `licence::no_research_checkpoint`: the shipped manifest contains none in any position. Fault, in turn: a territory-restricted and a non-commercial checkpoint as an on-demand entry.
- A-079 `weights::measured_peak`, A-121 `weights::inflight_cap`: measured peaks stay within estimates and, on the mobile profile without telemetry, within `inflight_cap`. Fault, in turn: activations are left out of the estimate; a weight is loaded whole.
- A-081 `weights::release_between_models`: `TRELLIS v1`'s encoder, flow, and decoder models are each released before the next loads. `e2e::release_between_models` shows the same with their synthetic versions. Fault: the encoder stays loaded.
- A-084 `e2e::relief_selection`: a selected lighting stack always reaches the relief component, one below `relief_images_min` is refused, and neither reaches the other routes. Fault: a large stack goes to the dense route.
- A-093 `e2e::hybrid_one_solid`, A-152 `e2e::hybrid_composition`: both sub-routes' features appear in one gated solid in one frame with each region's tags kept. Fault, in turn: the organic part keeps its own scale; tags are reset after the Boolean.
- A-096 `licence::phase1_provenance`: every upstream dataset of every table entry, shipped or not, is listed with its terms. Fault: one dataset is removed.
- A-117 `e2e::no_silent_organic`: a failed parametric job yields no organic mesh unless the user chooses it. Fault: the organic route starts on failure.
- A-118 `fetch::manual_retry_only`, `web::manual_retry_only`: the queue survives relaunch, sends no request before the user acts, and succeeds when the registry recovers. Fault: a request is sent on relaunch; the queue is held in memory.
- A-122 `e2e::uncleared_slot`: with every weight's clearance removed, each capability still completes through the weight-free components. Fault: one slot is left empty.
- A-149 `licence::pinned_components`: every component, all three `SAM 2.1 tiny` variants, and the `WebSfM` `v1.2.0` source are pinned by version, precision, and digest, and every file that the build ships or the port was made from matches. Fault: one digest differs; one precision is missing.
- A-151 `e2e::multi_view_parametric`: posed views and user-assigned axes give the intersected solid. Neither poses nor axes, an empty intersection, and a failed one each give the primary-view extrusion with secondary views checked and unverified surfaces `inferred`. Fault: axes are ignored; an empty intersection ends the job.

### T-009 Custom compact sparse-view and parametric models
depends: T-001 T-002 T-003 T-004 T-007 T-008
implements: A-007 A-008 A-010 A-014 A-031 A-033 A-034 A-040 A-068 A-069 A-070 A-085 A-096 A-154 A-155 A-156 A-157
verify: `python3 scripts/verify_task.py T-009` exits 0; a candidate that misses a promotion gate does not fail the task, provided that the training-effect tests pass for every phase whose inputs were cleared and the Phase 1 route is shown to stay active

Build the reproducible training, distillation, reinforcement-learning, and quantisation pipeline in `training/`, and the evaluation in `scripts/eval_custom_models.py`.

- Phase 2 trains the sparse-view field generator. This task selects its base checkpoint, teacher, and datasets and clears each through `T-002`.
- Phase 3 trains the parametric decoder. It benchmarks a vision-language candidate and a wireframe-transformer candidate on the same held-out manifest and records the choice. `T-007` compile results on its default `manifold-3d` path supply the reward.
- `configs/candidates.json`, committed before any clearance is sought, names at least two candidates for every role that a phase needs (base, teacher, and dataset), and includes every one that the architecture names. Each gets a `T-002` record with pinned terms and a verdict, whether cleared or rejected.
- `configs/eval.json` fixes the teachers, comparison metrics, seeds, and splits and names the keys of `configs/limits.json` that serve as gate thresholds, without restating a value. It is committed before training starts.
- Data preparation converts CadQuery programs, for example from `ADSKAILab/Zero-To-CAD`, into the `A-010` representation and reports the share dropped for unsupported operations against `op_drop_max`.
- Real-photo splits come from published datasets cleared by `T-002`. OpenRealCAD is the first candidate; its held-out objects fill both splits, with one of their four photos in the single-view split and all four in the multi-view split, provided that at least `split_objects_min` objects are clear of training. If no cleared dataset fills a split, the affected model is not promoted.
- If `T-002` clears no candidate for a role that a phase needs, that phase trains nothing. Its `eval` tests then pass only if the report names each rejected candidate and its failing term as `T-002` recorded them, no checkpoint for that phase exists in the build, and its Phase 1 route is active, and their only fault is a rejection left out of the report. The `evaltest` and `runtime` tests still run in full with synthetic and mock candidates.
- Each phase produces a block-wise INT4 mobile checkpoint and a larger desktop and native checkpoint. A larger cleared tier may teach the mobile one.
- Each checkpoint carries a lineage manifest with its base, teacher identifiers and digests, every synthetic and real dataset, its distillation run, its reinforcement-learning run (Phase 3 only), and the digests of `configs/eval.json` and `configs/limits.json` at the start of training.
- `reports/custom_models.json` is the committed evaluation report, which `scripts/eval_custom_models.py --assemble` joins from the `eval` results and the peaks that the `runtime` suite measured. It marks each checkpoint digest `promoted` or `not promoted` with the gate it missed, and `scripts/build_dist.sh` ships only the promoted ones.

| Suite | Command | Environments |
| --- | --- | --- |
| `eval` | `python3 scripts/eval_custom_models.py --config configs/eval.json --out reports/` | `slurm-gpu` |
| `evaltest` | `python3 -m unittest -v tests.test_eval_custom_models`, with synthetic passing and failing candidates | `linux-ci` |
| `runtime` | `scripts/run_custom_checkpoints.sh`, which uses the `T-004` test-host applications on mobile hosts and Playwright or WebdriverIO in browsers | All hosts, all browsers, `mac-local`, `arm-gpu` |
| `licence` | `python3 -m unittest -v tests.licence.test_t009` on every target's bundle and on `training/` with its Python lockfile | `linux-ci` |

The `eval` report gives exact-kernel validity, analytic fillet and chamfer validity, and validity after repair retries separately from the gate metric. In the `runtime` suite a mock checkpoint of each kind, in the `A-057` format, stands in wherever none is promoted.

Claim tests:

- A-007 `runtime::slot_swap`: each promoted checkpoint, and a mock one in each slot, replaces the Phase 1 component with no edit to neighbouring crates. Fault: the dispatcher names the Phase 1 component.
- A-008 `runtime::sparse_dispatch`, A-033 `runtime::parametric_dispatch`: a promoted or mock generator is reached through sparse-view dispatch, and a decoder through single-view, multi-view, and hybrid jobs, with the artefact lineage naming it as the producer. Fault, in turn: small sets still go to carving; hybrid jobs still trace contours.
- A-010 `eval::decoder_emits_representation`: every completed output parses as the representation, and the dropped-program share is reported and compared with `op_drop_max`. Fault: one output holds an operation outside the schema; the share is missing.
- A-014 `licence::custom_lineage`: every base, teacher, and dataset of each promoted checkpoint is cleared. Fault: an excluded grandparent. `evaltest::candidates_submitted`: `configs/candidates.json` has the required number of candidates for every role and every one named in the architecture, each has a complete `T-002` record, and a rejection in the report equals that record. Fault: one role has a single candidate; one record is missing; one failing term is invented.
- A-031 `eval::phase2_gate`: the report gives surface error, closed two-manifold rate, and the comparison with `A-066` on the held-out sparse-view split, plus an ablation showing that extra views lower error in regions hidden from the primary view. Fault: only the primary view is used; one metric is missing. `evaltest::phase2_gate_logic`: a candidate that misses any one threshold, loses to `A-066`, or shares an object with training is not promoted, and on every run an injected failing candidate leaves the Phase 1 route active. Fault: each condition is dropped, in turn. `eval::phase2_training_effect`: distillation changes the weights and lowers held-out loss by `train_gain_min`; otherwise the task fails. Fault: the trained checkpoint is replaced by its base.
- A-034 `licence::custom_commercial`: the base, teacher, and output weights, the source under `training/`, and every package in its lockfile are commercially usable. Fault: a non-commercial teacher; a non-commercial training package.
- A-040 `runtime::generated_is_inferred`: outputs of both models carry `inferred` tags. Fault: the generator tags regions seen in a photo `measured`.
- A-068 `eval::phase3_gate`: single-view and multi-view results are reported separately on first decodes with no repair retries, against the Phase 1 route and the checkpoint before reinforcement learning. Fault: the splits are pooled; repaired decodes are counted. `evaltest::phase3_gate_logic`: missing a threshold on either split, beating only one baseline, a rendered or synthetic entry in a real-photo split, or an object that either split shares with training prevents promotion, and an injected failing candidate leaves the Phase 1 routes active. Fault: each condition is dropped, in turn. `eval::training_effect`: distillation changes the weights and lowers held-out loss by `train_gain_min`, reinforcement learning changes them and raises held-out compile reward by `reward_gain_min`, and the reward separates known-valid from known-invalid programs; otherwise the task fails. Fault: each stage's output is replaced by its input, in turn; the reward is constant. `eval::candidate_comparison`: the report holds results of both kinds of Phase 3 candidate on the same held-out manifest digest and names the chosen one, which has the better gate metrics, or the rejection record of a kind that could not be cleared. Fault: one candidate is missing; the manifests differ.
- A-069 `evaltest::size_gate`, A-154 `evaltest::format_gate`, A-155 `evaltest::peak_gate`, A-156 `evaltest::loss_gate`: candidates on both sides of `mobile_weight_max`, in another format, on both sides of `inflight_cap`, and on both sides of `mobile_loss_max` are accepted or rejected accordingly. Fault: each gate always accepts, in turn. `eval::mobile_candidates`: the report gives each candidate's size, format, and loss as recomputed from the checkpoint file. Fault: the size is copied from the configuration.
- A-070 `eval::desktop_beats_mobile`: the larger tier is compared with the mobile tier on each fixed metric and split without pooling. Fault: one split is missing. `evaltest::mixed_result_fails`: losing one metric prevents promotion. Fault: metrics are averaged.
- A-085 `runtime::grammar_masking`: a promoted or mock decoder whose highest-scoring tokens are invalid emits only valid ones through the deployed `InferenceRuntime`, on every backend that `T-003` ships for that host and that runs the decoder, including Windows ML and LiteRT on their CPU devices. Fault: the mask is applied after sampling; one backend samples without it.
- A-096 `evaltest::lineage_manifest`: a missing teacher, dataset, distillation run, or Phase 3 reinforcement-learning run fails, a Phase 2 manifest without one passes, and a configuration or limits digest that differs from the evaluated file fails. Fault: a missing dataset passes; the digests are not compared.
- A-155 `runtime::mobile_peak`: the allocator peak of each mobile candidate, or of a mock one just below `mobile_weight_max` when there is none, is measured in every browser and mobile test host. In the assembled report a trained candidate above `inflight_cap` is `not promoted`, which does not fail the task. Fault: the peak is taken from the estimate; a promoted candidate exceeds the cap.
- A-157 `evaltest::encoder_gate`: an encoder at or above `encoder_params_max` is rejected in every tier. Fault: only the mobile tier is checked.

Further tests, required in the same way:

- `licence::only_promoted_shipped`: every custom checkpoint in a shipped manifest or bundle is marked `promoted` in `reports/custom_models.json` under the same digest. Fault: an unpromoted checkpoint is added.
- `eval::repeatable`: two evaluation runs with the pinned seed and configuration agree within the parity tolerances. Fault: the seed is drawn from the clock.

### T-010 Host applications, parity suite, and support evidence
depends: T-002 T-003 T-004 T-005 T-007 T-008
implements: A-001 A-002 A-003 A-004 A-011 A-014 A-015 A-016 A-018 A-020 A-024 A-025 A-026 A-027 A-032 A-034 A-037 A-038 A-039 A-044 A-045 A-059 A-062 A-063 A-064 A-067 A-077 A-080 A-088 A-090 A-096 A-097 A-098 A-107 A-108 A-120 A-128 A-129 A-143 A-144 A-145 A-147 A-153 A-159
verify: `python3 scripts/verify_task.py T-010` exits 0

Build the Progressive Web App in `apps/pwa`, the Tauri v2 2.13.1 desktop shell in `apps/desktop`, the iOS shell on `swift-bridge` 0.1.59 in `apps/ios`, and the Android shell on `diplomat` 0.18.1, or thin JNI where `diplomat` cannot express a call, in `apps/android`. Every shell packages the exact CAD worker of `T-007`, except that a store-signed build without a clearance fills the slot as the `A-016` fallback states.

- Pin a patched `dirs-sys` that removes `option-ext` from the desktop graph, and replace any other `MPL-2.0` crate that reaches a shipped artefact.
- Bridge ARKit and ARCore depth and pose data into the `T-005` prior contract.
- `apps/android/jni.json` lists each hand-written JNI function with the reason `diplomat` cannot express it. `scripts/check_shells.py` allows no others, and only marshalling inside them.
- `scripts/parity.sh --target <target>` runs `tests/parity/matrix.json` on one target and writes a report. `scripts/parity.sh --aggregate` fails if any target, fixture, or trigger has no passing report for the same commit. The matrix names each target's minimum operating system, browser, and WebView version and its user-interface driver.
- The matrix fixtures cover every capability in `A-001`, every `A-008` route, multi-view parametric and hybrid jobs, every calibration signal type and a conflict, uncalibrated and corrupt input, custom printer thresholds, thickened rebuild, parametric failure and handoff, exact-export failure, failed export delivery, offline use, every job state, and every baseline job. Neural routes use the weights that the target selects from the cleared manifest, or the `A-122` component where a slot has none, never a stub.
- Test builds of every target let the harness inject failures through the wrapped backend of `T-003`, and set a memory limit beyond which the allocators, WebAssembly memory growth, GPU buffer creation, and exact kernel refuse to allocate, with a separate one for GPU buffers alone. The first stands for a host's memory wherever a test names one.
- `configs/support_matrix.json` is extended to list every target, accelerator path, sensor model, and store-signed distribution with its status and evidence record. `scripts/device_evidence.sh` runs the parity suite, memory-ceiling probe, accelerator identity check, sensor accuracy run, and mobile timing measurements on a connected device and writes that record, so that support can be claimed when a device becomes available. It marks a simulator or emulator as such.
- `scripts/benchmark_job.sh` writes the committed reports `reports/benchmark/<environment>.json`.
- `scripts/publish.sh <distribution>` refuses to publish without the records that `A-120` requires, and `--dry-run` reports its decision only.

| Suite | Command | Environments |
| --- | --- | --- |
| `parity` | `scripts/parity.sh --target <target>`, then `scripts/parity.sh --aggregate` | Chromium, Firefox, and WebKit on `linux-ci` and `mac-local`; Mobile Safari on `macos-ci`; Chrome on the Android Emulator; Tauri on `linux-ci`, `windows-ci`, `macos-ci`, and `mac-local`; iOS Simulator; Android Emulator |
| `shells` | `python3 scripts/check_shells.py --self-test`, then the same script on the workspace (dependency allowlist and source rules over TypeScript, Swift, Kotlin, and shell Rust) | `linux-ci` |
| `licence` | `python3 -m unittest -v tests.licence.test_t010` on every target's bundle, with that target's lockfiles and on-demand entries | `linux-ci` |
| `support` | `python3 -m unittest -v tests.test_support_matrix` | `linux-ci`, `macos-ci` |
| `bench` | `scripts/benchmark_job.sh configs/benchmark.json` | `mac-local`, iOS Simulator, Android Emulator |

Claim tests:

- A-001 `parity::capabilities`: every target offers and completes every listed capability through its user interface, including preview and file selection, on real route components. Fault: one capability is hidden on mobile. `support::matrix_complete`: `tests/parity/matrix.json` has a fixture for every capability, route, signal type, and job state that `core-contracts` enumerates and for every case listed above, on every target. Fault: one fixture is removed; one target omits it.
- A-002 `parity::cpu_only`: with the GPU disabled, every route completes on the CPU at the lowest tier with progress, on jobs no larger than its baseline job. Fault: one route requires a GPU. `parity::fallback_triggers`: initialisation failure, a missing operator, pipeline failure, a device validation error, and low limits, each injected during a full run, end in a completed job. Fault: one trigger ends the job, in turn. `parity::baseline_jobs`: every baseline job in `configs/benchmark.json` completes, with and without the GPU, under a memory limit equal to the target's named minimum. Fault: the lowest tier keeps the grid resolution of the tier above.
- A-003 `parity::low_budget`: low memory and compute budgets change quality parameters only, and each target reports either live probe values or the documented bound. Fault: a low budget disables hybrid jobs.
- A-004 `parity::contract_versions`: every target reports identical contract and schema versions. Fault: one shell is built from an older core.
- A-011 `parity::scale_sources`: the same signals set the same scale on every target, including both printed target families. Fault: one shell converts inches.
- A-014, A-015, A-034, A-062, A-067, A-096, and A-153 `licence::every_shipped_bundle`: every target has a bundle, and each bundle with its on-demand entries passes with zero territory exclusions, strong copyleft, non-commercial defaults, excluded tools, or restricted or research checkpoints, and with full dataset disclosure. Fault: one violation of each kind, in turn; one bundle is missing.
- A-016 `parity::kernel_replaceable`: after a kernel that carries a marker is swapped in, by replacing the module in the browser, by replacing and locally re-signing the library on a signed desktop build, and by rebuilding from the shipped kit on the simulator and emulator, STEP export works and reports the marker. Fault: the shell loads its own copy.
- A-018 `parity::export_delivery`: on every target a delivery that fails part-way is reported in the user interface and succeeds when repeated. Fault: the shell writes the file itself.
- A-020 `parity::context_loss`: loss injected mid-stage in every browser and native target, on its GPU backend where the environment exposes an adapter and on the wrapped CPU backend elsewhere, covers successful and failed re-acquisition and a second loss, with checkpoint resume, no commit from the lost submission, and CPU completion. Fault: the shell reloads the page or restarts the job.
- A-024 `parity::no_weight_in_worker_cache`: after a completed and a rejected weight download in the installed web application, its service-worker cache and HTTP cache hold no byte of either weight. Fault: the service worker caches every response.
- A-025 `shells::no_core_logic`: the real shells contain no core logic. Fault: one violation per category (geometry, calibration, printability, export, gating, orchestration, routing, governor, recovery, and manifest) in each shell language, in turn.
- A-026 `parity::gpu_routes`: in the served web application, wherever the conventions require an adapter, the dense route and every neural slot dispatch each compute kernel on WebGPU, as logged. A separate test build fills a slot without a kept weight with its synthetic weight from `T-008`. Fault: neural stages use the CPU backend unless the user asks for the GPU.
- A-027 and A-045 `parity::storage_notices`: in every browser, a forced `StorageManager.persist()` refusal shows its notice before the first job, and a cleared origin shows the bundle-import offer. Fault: the shell ignores either event.
- A-032 `shells::responsibilities`: shells contain only the allowed responsibilities, the iOS bindings are the output of `swift-bridge`, and the Android ones are the output of `diplomat` plus the functions listed in `apps/android/jni.json`. Fault: an edited generated file; an unlisted JNI function; a listed one that computes. `parity::binding_cancellation`: cancelling through each binding and Tauri's inter-process calls reaches `cancelled` with no later commit. Fault: the call is queued behind the running stage. `bench::binding_overhead`: copies stay within `binding_copy_max`. Transfer delay is recorded here and judged against `binding_delay_max` only in a device evidence record, since emulated timing is not representative. Fault: every mesh is copied twice.
- A-037 `parity::stage_artefacts`: on each native target, masks, poses, fields, and meshes with overrides enabled match the same host's portable and CPU runs within tolerance. Fault: one override's output is offset.
- A-038 `parity::sensor_bridge`: the Swift and Kotlin bridges deliver recorded ARKit and ARCore frames to the core, a small-set job that uses them reports no registration and opens the cavity that it leaves filled without them, and jobs complete when the sensor is absent. Fault: depth is dropped in the bridge; a missing sensor ends the job.
- A-039 `bench::serialisation_share`, A-059 `bench::digest_share`: the benchmark multi-view job on `mac-local` records both shares, computed from logged spans, in its committed report and judges them against `serialise_share_max` and `hash_share_max`; a breach is reported as a reopen trigger. Fault, in turn: storage time is left out; a share is missing from the report.
- A-044 `licence::kernel_compliance`: each bundle with an exact kernel holds its full compliance bundle, with packaged source on mobile. Fault: the mobile source is replaced by an offer.
- A-063 `parity::step_export`, A-088 `parity::parametric_geometry`: every target exports STEP, and equal representations match across targets within tolerance. Fault, in turn: one shell omits the kernel; one uses a coarser tessellation.
- A-064 `parity::exact_failure_prompt`, A-147 `parity::exact_unavailable`: a runtime failure prompts with the named losses, and an unavailable or disabled worker exports directly with the omission reported. Fault, in turn: the prompt omits the losses; a disabled worker prompts.
- A-077 `parity::matched_results`: with route, weight tier, precision, and seed forced equal, stage order, routes, verdicts, tags, diagnostics, handoff context, and job states match the CPU reference exactly, and numeric outputs match within tolerance. Configurations that the governor selects are checked separately for capability and validity only. Fault: one target runs another tier; one diagnostic is reworded in the shell.
- A-080 `bench::overrides_enabled`: the overrides enabled in the shipped macOS shell, including multi-core scheduling, are those that met their bars in the `T-003` and `T-004` reports for `mac-local`. Fault: every override is enabled.
- A-090 `parity::unqualified_sensor`: with no qualifying record, a recorded depth prior handed in through the prior contract never sets scale on any target, and the job stays `uncalibrated` until the user measures. Fault: one shell marks the prior as a scale signal.
- A-097 `parity::kernel_not_loaded`: no target loads or fetches the exact kernel for a job that does not use it, and each does for a STEP export. Fault: the shell preloads it.
- A-098 `licence::mpl_per_target`: each shipped graph contains no `MPL-2.0` crate, and build-only ones are disclosed. Fault: the unpatched `dirs-sys` is restored.
- A-107 `parity::cpu_retry`, A-108 `parity::clean_halt`: on every target, exhausting GPU memory at the minimum tier during a full run retries once on the CPU, and a job larger than its baseline that exhausts memory there as well halts cleanly. Fault, in turn: the retry is skipped; the shell restarts the job.
- A-120 `support::advertised_only_with_evidence`: the application and release notes list a class as supported only when an approved record exists, matches the build digest, and shows what `A-120` requires of that class: a full parity run for a deployment target, a run on the accelerator for an accelerator path, an accuracy run for a sensor model, and a licence clearance for a store-signed weak-copyleft distribution. A missing, stale, emulator-only, partial, or unapproved record leaves the class `unverified`. Fault: one requirement is dropped, in turn. `support::store_signed`: a dry run of publishing refuses a store-signed build that carries OCCT without a clearance, and accepts one whose slot holds a kernel that passes the conformance fixture and the licence gate. Fault: the clearance is not checked. `support::device_script`: `scripts/device_evidence.sh` runs on the Android Emulator (`linux-ci`) and the iOS Simulator (`macos-ci`), with recorded sensor frames, and writes a record with every section filled that is marked emulated and therefore not counted. Fault: one section is skipped; the mark is missing.
- A-128 `parity::gpu_backend_identity`, A-129 `parity::neural_path_present`: every native shell reports the backend it ran on, contains each backend listed for its platform, and reports the device used by its neural path. Fault, in turn: one GPU backend is left out of the build; the neural path is left out.
- A-143 `parity::step_without_isolation`: STEP export runs in the served web application with no COOP or COEP header and no `SharedArrayBuffer`. Fault: the server must send COOP and COEP.
- A-144 `parity::isolation_mode`: each native target reports its isolation mode, which is threads only where helper processes are forbidden. Fault: the desktop shell uses threads.
- A-145 `parity::ios_kernel_crash`: a host-ending crash injected during STEP export on the simulator leads on relaunch to the diagnostic and the user's choice, with no export before it. Fault: relaunch exports the mesh at once.
- A-159 `parity::offline_start`: the installed web application starts offline in every browser, including after its idle service worker is stopped. After the harness unregisters the worker and clears its caches, the next online visit explains the loss and restores offline start. Fault: one start-up file is not cached; the loss is not explained.
