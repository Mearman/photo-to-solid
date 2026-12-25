# photo-to-solid

Turns one or more photographs of an object into a solid, 3D-printable model, in browsers and in installed applications. The application itself is not built yet: the repository holds its design, the core contracts, the artefact store, the stage runner, and the scripts that verify each task.

## Where to start

- [`ARCHITECTURE.md`](ARCHITECTURE.md) states what the system must do, as numbered claims (`A-NNN`).
- [`PLAN.md`](PLAN.md) divides the work into tasks (`T-NNN`) and names the tests that prove each claim. Its "Verification Conventions" bind every change.
- `crates/core-contracts` holds the stage, component, and artefact contracts, `crates/artefact-store` the content-addressed store, and `crates/orchestrator` the stage runner.

## Work on it

You need Python 3.9 or later, Bash, and Git. With [rustup](https://rustup.rs), Cargo installs the pinned toolchain by itself.

```sh
cargo test --workspace
python3 scripts/plan.py                    # the generated lists still say what PLAN.md says
python3 scripts/verify_task.py --self-test # the verifier still rejects what it must
```

After you change `PLAN.md`, run `python3 scripts/plan.py --write`.

To run a task as one of the plan's environments does, install that environment first. It goes into `~/.cache/photo-to-solid`, takes several gigabytes, and needs a commit that holds all your changes:

```sh
scripts/setup_env.sh mac-local
python3 scripts/verify_task.py T-001 --env mac-local
```

`python3 scripts/verify_task.py T-001` then says what is still missing before the task counts as verified. Editing or removing a file under `configs/`, `scripts/`, `tests/`, or `.github/workflows/`, or `PLAN.md` itself, needs a maintainer's signed approval, as the conventions describe.
