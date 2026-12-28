"""The bundles that the licence suites judge, as the conventions of PLAN.md provide them."""

from __future__ import annotations

import functools
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "manifests/deps.json"
# The targets that the system which runs the suite builds. The suite runs on each of these systems, so that together they judge every target.
TARGETS = {"linux": ("pwa", "linux", "android"), "win32": ("windows",), "darwin": ("macos", "ios")}[sys.platform]
# The bundler writes the chunk manifest for an application. Until a task builds one, the gate rightly refuses a bundle with scripts for that alone.
NO_APPLICATION = "evidence: chunks.json: is missing, so what the application loads at the start is unknown"
# The line in which the gate counts what it found.
SUMMARY = re.compile(r"check_licences\.py: (passed|\d+ violations) \(")


@functools.cache
def bundle(target: str) -> Path:
    """The folder of a target's bundle, built anew at the current commit. A build that fails raises an error with what it printed."""
    built = subprocess.run([sys.executable, "scripts/build_dist.py", target], cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
    if built.returncode != 0:
        raise RuntimeError(f"the {target} bundle does not build:\n{built.stdout}{built.stderr}")
    return ROOT / "dist" / target


def files(folder: Path) -> dict[str, str]:
    """The entry of each file that a bundle lists."""
    return {file["path"]: file["entry"] for file in json.loads((folder / "bundle.json").read_text(encoding="utf-8"))["files"]}


def judge(folder: Path, manifest: Path = MANIFEST) -> tuple[int, list[str]]:
    """The licence gate's exit status and its lines for a bundle."""
    command = [sys.executable, "scripts/check_licences.py", "--manifest", str(manifest), "--bundle", str(folder)]
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
    return result.returncode, (result.stdout + result.stderr).splitlines()


def refusals(lines: list[str]) -> list[str]:
    """What the gate has against a bundle, without its summary and without the application that is not there yet."""
    return [line for line in lines if line != NO_APPLICATION and not SUMMARY.match(line)]
