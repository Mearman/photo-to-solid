#!/usr/bin/env python3
"""Build and check the bundles of one environment: `check_dist.py ENVIRONMENT --manifest FILE`.

It leaves a stale file in each `dist/<target>/`, runs `scripts/build_dist.sh`, and compares the bundle with the manifest and with its own listing.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS = {"linux-ci": ("pwa", "linux", "android"), "windows-ci": ("windows",), "macos-ci": ("macos", "ios")}
LISTING = "bundle.json"
EVIDENCE = "evidence/"


def problems(target: str, manifest: Path) -> list[str]:
    """What is wrong with the bundle that a build after a stale one gives."""
    output = ROOT / "dist" / target
    output.mkdir(parents=True, exist_ok=True)
    (output / "stale.txt").write_text("from an earlier build\n", encoding="utf-8")
    result = subprocess.run([shutil.which("bash") or "bash", "scripts/build_dist.sh", target, "--manifest", manifest.as_posix()], cwd=ROOT)
    if result.returncode:
        return [f"{target}: the build failed"]
    listing = json.loads((output / LISTING).read_text(encoding="utf-8"))
    found = {path.relative_to(output).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest() for path in output.rglob("*") if path.is_file()}
    found.pop(LISTING)
    evidence = {name.removeprefix(EVIDENCE): found.pop(name) for name in list(found) if name.startswith(EVIDENCE)}
    wrong = []
    if "stale.txt" in found:
        wrong.append(f"{target}: a file of an earlier build is still there")
    if found != {file["path"]: file["sha256"] for file in listing["files"]} or any(file["entry"] != file["path"].split("/")[0] for file in listing["files"]):
        wrong.append(f"{target}: the listing does not match the files")
    if evidence != listing["evidence"]:
        wrong.append(f"{target}: the listing does not match the evidence")
    entries = json.loads(manifest.read_text(encoding="utf-8"))["entries"]
    due = [entry for entry in entries if entry["status"] == "shipped" and target in entry["targets"]]
    present = {entry["name"] for entry in due if (ROOT / entry["source"]).exists()}
    if {name.split("/")[0] for name in found} - {"stale.txt"} != present:
        wrong.append(f"{target}: holds {sorted(found)} where files of {sorted(present)} belong")
    if set(listing["absent"]) != {entry["name"] for entry in due} - present:
        wrong.append(f"{target}: lists {listing['absent']} as absent")
    # The fixture must exercise each rule, or a build that ignores one would pass.
    if len(due) == len(entries) or len(due) == len(present):
        wrong.append(f"{target}: the manifest has no entry to leave out, or none without a source")
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    if listing["commit"] != commit:
        wrong.append(f"{target}: the listing names another commit")
    return wrong


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("environment", choices=TARGETS)
    parser.add_argument("--manifest", type=Path, required=True)
    arguments = parser.parse_args()
    wrong = [problem for target in TARGETS[arguments.environment] for problem in problems(target, arguments.manifest.resolve())]
    for problem in wrong:
        print(f"  bundles: {problem}")
    print(f"test targets::bundles ... {'FAILED' if wrong else 'ok'}")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
