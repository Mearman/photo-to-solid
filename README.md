# Willeme

Named after [François Willème](https://en.wikipedia.org/wiki/Fran%C3%A7ois_Will%C3%A8me) ([archived](http://web.archive.org/web/20240219184316/https://en.wikipedia.org/wiki/Fran%C3%A7ois_Will%C3%A8me)), the French sculptor and photographer who in 1859 invented photosculpture: making a three-dimensional likeness from photographs taken by a ring of cameras.

Turns one or more photographs of an object into a solid, 3D-printable model, in browsers and in installed applications. The application itself is not built yet: the repository holds its design, the core contracts, the artefact store, the stage runner, image ingestion with scale calibration, measured reconstruction, the solid engine, the licence gate, and the scripts that verify each task.

## Where to start

- [`ARCHITECTURE.md`](ARCHITECTURE.md) states what the system must do, as numbered claims (`A-NNN`).
- [`PLAN.md`](PLAN.md) divides the work into tasks (`T-NNN`) and names the tests that prove each claim. Its "Verification Conventions" bind every change.
- `crates/core-contracts` holds the stage, component, and artefact contracts, `crates/artefact-store` the content-addressed store, and `crates/orchestrator` the stage runner, the choice of a route and of a component for each slot, and the queue of weight downloads. `cargo test -p orchestrator --test phase1_e2e` runs whole jobs on rendered photographs.
- `scripts/convert_weight.py` turns a published ONNX graph into the project's weight format, whose steps the runtime in `crates/orchestrator` computes. `scripts/weight_signatures.py` records which operators each published weight has, and keeps a small synthetic network with the same ones, which it makes with the module `scripts/make_synthetic_weight.py`. `scripts/phase1_baseline.py` scores every component on rendered fixtures and on openly licensed photographs with known answers, which `scripts/phase1_photographs.py` makes from their publishers' files with `numpy` and `opencv-python-headless`, and a weight ships only where it is cleared and wins its slot there. Its option `--provision` writes the converted files of those weights into a folder for the suite `weights`. They need the Python packages `onnx`, `onnxruntime`, and `numpy`. The CPU backend and every GPU backend compute all of these operators.
- `crates/fetch-web` downloads weights in a browser, and `crates/fetch-native` with the `libcurl` of Linux or macOS. On other systems it refuses every download. `scripts/native_fetch.sh` tests it against a mock registry, for which it needs Node.js and OpenSSL.
- `crates/ingestion-calibration` decodes and masks photographs and judges scale signals, and `crates/fiducial` finds printed scale targets. `cargo run -p calibration-testkit --bin generate` writes their rendered fixtures and the accepted capture conditions again.
- `crates/measured-recon` finds the cameras of a set of photographs and measures or carves the shape that they show, and holds the components that need no neural weights. [`PROVENANCE.md`](crates/measured-recon/PROVENANCE.md) beside it says which code is ported from WebSfM. `scripts/measured_references.sh` runs upstream again and compares its results with the stored references (`--check`), or replaces them (`--write`).
- `crates/cad-ir` traces outlines, builds parametric parts from them, and joins a part with an organic shape. [`PROVENANCE.md`](crates/cad-ir/PROVENANCE.md) records what was read for its tracer.
- `crates/solid-engine` turns fields and relief normals into printable solids. `crates/manifold-adapter` and `crates/clipper-adapter` bind the geometry kernels, whose C++ sources are in `vendor/`, and [`configs/kernel_adapters.json`](configs/kernel_adapters.json) says which crate may bind which.
- [`manifests/deps.json`](manifests/deps.json) records the licence and origin of every third-party component, and `scripts/check_licences.py` judges it and the bundles that `scripts/build_dist.sh` writes to `dist/`. `scripts/slot_status.py` works out from the manifest and the baseline report which weights ship; until a report keeps a weight, each slot runs its weight-free component.

## Work on it

You need Python 3.9.17 or later, Bash, Git, OpenSSH's `ssh-keygen`, [rustup](https://rustup.rs), and a C++17 compiler, which also links for Rust: `g++` or `clang++` on Linux, the Xcode Command Line Tools on macOS (`xcode-select --install`), or the Visual Studio C++ build tools on Windows. Cargo installs the pinned toolchain by itself the first time.

```sh
cargo test --workspace
python3 scripts/plan.py
python3 scripts/verify_task.py --self-test
```

- `cargo test` ends each group of tests with `test result: ok`.
- `plan.py` checks that the generated lists still say what `PLAN.md` says. It prints nothing when they do.
- The self-test proves that the verifier still rejects what it must. It prints one line for each case and ends with `cases as expected, 0 not`.

After you change `PLAN.md`, run `python3 scripts/plan.py --write`.

The licence gate and `scripts/build_dist.sh` need Python 3.11.4 or later. To judge the manifest, and to test the gate:

```sh
python3 scripts/check_licences.py --manifest manifests/deps.json --manifest-only
python3 -m unittest tests.test_check_licences
```

The first ends with a line that begins `check_licences.py: passed`, the second with `OK`.

## Run a task in one of the plan's environments

Each suite of a task names the environments that it must pass in:

| Environment | What it needs |
| --- | --- |
| `linux-ci` | A disposable x86-64 Ubuntu machine like the workflow's runner, with KVM. The setup uses `sudo` to install system packages |
| `linux-arm-ci` | An aarch64 Linux machine |
| `windows-ci` | A disposable x86-64 Windows machine with Visual Studio. The setup installs the Windows App Runtime |
| `macos-ci` | A Mac with Apple silicon, Xcode, and an iOS Simulator runtime |
| `mac-local` | A Mac with Apple silicon and Xcode, which `DEVELOPER_DIR` selects if it is not in `/Applications` |
| `slurm-gpu` | A SLURM job that holds one of the NVIDIA GPUs listed in `PLAN.md`, on an x86-64 cluster |

The setup installs the other tools into `~/.cache/photo-to-solid/<environment>`, or into the folder that `PHOTO_TO_SOLID_PREFIX` names, and can take several gigabytes. It does not install Bash, Git, Java, Xcode, Visual Studio, SLURM, or the NVIDIA driver, whose versions must match those in [`tools.json`](tests/fixtures/setup/tools.json). Commit your changes first, because a run tests the current commit. On a Mac, for example:

```sh
scripts/setup_env.sh mac-local
python3 scripts/verify_task.py T-001 --env mac-local
```

The second command ends with a line such as `T-001 in mac-local: 1 tests, 2 runs under a fault, 0 problems`.

This run is a check for you alone and does not count towards the task. A report counts only if it comes from a run of this repository's workflow on GitHub, or if a private host (`mac-local` or `slurm-gpu`) published it with `--publish`, signed by a key that [`configs/signers`](configs/signers) registers for that host. Each machine that reports for a host has a key of its own there. Only a maintainer can register a key.

## See whether a task is verified

```sh
python3 scripts/verify_task.py T-001
```

This reads the counted reports from GitHub. It needs the [GitHub CLI](https://cli.github.com) `gh`, logged in with `gh auth login` to an account that can read this repository, and a clone whose remote `origin` is the repository on GitHub.

It prints nothing and exits 0 when the task is verified. Otherwise it prints one line for each problem and exits 1, which is normal for a commit that has not been through every environment:

```text
linux-ci: no report on the suite <suite> from a run of .github/workflows/verify.yml in <owner>/photo-to-solid at <commit>
mac-local: no signed report for <commit> on verify-reports
```

An environment that no line names has every report that counts: one for each suite in a hosted environment, and one for the task on a private host.

## Change a check

Editing or removing a file under `configs/`, `scripts/`, `tests/`, or `.github/workflows/`, or `PLAN.md` itself, needs a maintainer's signed approval, as the conventions describe.

## Licence

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option. Files that come from others keep the licences stated beside them.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
