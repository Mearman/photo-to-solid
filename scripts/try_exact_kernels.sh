#!/usr/bin/env bash
# The first step of the suite `kernelslot` of T-007: runs each permissively licensed exact kernel that the architecture names, and OCCT as the control, on every case of the conformance fixture, and writes reports/exact_kernel_candidates.json. The files that the kernels write stay in target/exact-kernels/ for `cargo test -p cad-ir --test kernel_slot`, which judges the report.
#
# A candidate runs in a process of its own for each case, with SECONDS_MAX to finish. OCCT judges every STEP file.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ $# -gt 0 ]; then
  sed -n '2,/^set /{/^#/s/^# \{0,1\}//p;}' scripts/try_exact_kernels.sh >&2
  case $1 in -h | --help) exit 0 ;; *) exit 2 ;; esac
fi

folder=$PWD/target/exact-kernels
report=$PWD/reports/exact_kernel_candidates.json
# A report of an earlier run must not pass for one of this run.
rm -rf "$folder" "$report"
mkdir -p "$folder/parts" "$folder/files" "$(dirname "$report")"
scripts/native_occt.sh --build host "$folder/occt"
trials=$PWD/target/exact-kernel-trials
CARGO_TARGET_DIR=$trials cargo build --release --locked --manifest-path tests/exact-kernels/Cargo.toml
cargo build --locked -p occt-adapter --example judge
judge=$(cargo build --locked --message-format json-render-diagnostics -p occt-adapter --example judge | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1)

python3 - "$folder" "$report" "$trials/release/exact-kernel-trials" "$judge" <<'P'
import hashlib, json, re, secrets, subprocess, sys, tomllib
from pathlib import Path

SECONDS_MAX = 300
# Each candidate with the start of its crates' names and the crate that stands for its version.
CANDIDATES = {"truck": ("truck-", "truck-modeling"), "monstertruck": ("monstertruck", "monstertruck")}
CONTROL = "occt"
folder, report, trial, judge = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3], sys.argv[4]
fixture = Path("tests/fixtures/brep/conformance.json")
cases = json.loads(fixture.read_text(encoding="utf-8"))
sha256 = lambda path: hashlib.sha256(Path(path).read_bytes()).hexdigest()

kernels = {}
lock = Path("tests/exact-kernels/Cargo.lock")
locked = tomllib.loads(lock.read_text(encoding="utf-8"))["package"]
for kernel, (start, main) in CANDIDATES.items():
    packages = [{"name": item["name"], "version": item["version"], "sha256": item["checksum"]} for item in locked if item["name"].startswith(start)]
    version = next(item["version"] for item in packages if item["name"] == main)
    kernels[kernel] = {"version": version, "lockfile": lock.as_posix(), "packages": packages, "cases": {}}
    (folder / "files" / kernel).mkdir()
    for case in cases:
        name = case["name"]
        part, file = folder / "parts" / f"{name}.json", folder / "files" / kernel / f"{name}.step"
        part.write_text(json.dumps(case["part"]), encoding="utf-8")
        try:
            ended = subprocess.run([trial, kernel, part, file], capture_output=True, text=True, timeout=SECONDS_MAX)
        except subprocess.TimeoutExpired:
            file.unlink(missing_ok=True)
            result = {"unfinished": f"no result after {SECONDS_MAX} seconds"}
        else:
            if ended.returncode == 2:
                sys.exit(f"{kernel} on {name}: {ended.stderr}")
            lines = ended.stdout.strip().splitlines()
            # A candidate that ends its whole process, as by an overflowing stack, says nothing.
            result = json.loads(lines[-1]) if ended.returncode == 0 and lines else {"ended": f"status {ended.returncode}: {ended.stderr.strip()[-300:]}"}
        kernels[kernel]["cases"][name] = {"passed": False, **result}

pinned = Path("scripts/native_occt.sh").read_text(encoding="utf-8")
release, digest = (re.search(rf"^{name}=(\w+)$", pinned, re.M)[1] for name in ("release", "sha256"))
kernels[CONTROL] = {"version": release.replace("_", "."), "lockfile": "scripts/native_occt.sh", "packages": [{"name": "occt", "version": release.replace("_", "."), "sha256": digest}], "cases": {}}
judged = subprocess.run([judge, folder / "occt", fixture, folder / "files"], capture_output=True, text=True)
if judged.returncode:
    sys.exit(f"OCCT cannot judge the files: {judged.stderr}")
for line in judged.stdout.splitlines():
    verdict = json.loads(line)
    case = kernels[verdict["kernel"]]["cases"].setdefault(verdict["case"], {"written": True})
    case["passed"] = verdict["passed"]
    if verdict["reason"]:
        case["reason"] = verdict["reason"]
for kernel, result in kernels.items():
    for name, case in result["cases"].items():
        file = folder / "files" / kernel / f"{name}.step"
        if file.is_file():
            case["file"], case["sha256"] = file.relative_to(folder).as_posix(), sha256(file)
passed = [kernel for kernel in CANDIDATES if all(case["passed"] for case in kernels[kernel]["cases"].values())]
run = secrets.token_hex(16)
(folder / "run").write_text(run, encoding="utf-8")
content = {
    "run": run,
    "fixture": {"path": fixture.as_posix(), "sha256": sha256(fixture)},
    "control": CONTROL,
    "kernels": kernels,
    # The store-signed build takes the first candidate that passes every case, and otherwise waits for a kernel under a commercial licence (A-016).
    "store_signed": passed[0] if passed else None,
    "needs_commercial_licence": not passed,
}
report.write_text(json.dumps(content, indent=1) + "\n", encoding="utf-8")
for kernel, result in kernels.items():
    good = sum(case["passed"] for case in result["cases"].values())
    print(f"measured {kernel} {result['version']} passes {good} of {len(cases)} cases")
P
