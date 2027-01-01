#!/usr/bin/env python3
"""Builds a target in a copy that holds only what the build digest covers, the support matrix, and the release notes, with a package cache of its own and no network (`A-120`).

`offline_build.py TARGET FOLDER [--leave-out PATH]` makes the copy in FOLDER, puts the pinned crates beside it from this machine, which the lockfile pins by digest, and builds there. The registry's index and archives are copied whole, so the cache is not empty, though the lockfile still pins every crate that the build takes from it. A pinned source archive is read from this machine's cache too, under its digest. `--leave-out` omits a covered file, and the build then has to fail.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

from build_digest import covered, digest

ROOT = Path(__file__).resolve().parent.parent
BESIDE = ("configs/support_matrix.json", "RELEASE_NOTES.md")


def copy(folder: Path, leave_out: str | None) -> None:
    for name in [path for path, _ in covered(ROOT)] + list(BESIDE):
        if name != leave_out:
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, folder / name)


def build(target: str, folder: Path, leave_out: str | None = None) -> subprocess.CompletedProcess[str]:
    copy(folder, leave_out)
    if leave_out is None and digest(folder) != digest(ROOT):
        raise SystemExit("the copy has another digest than the repository")
    # The crates lie where Cargo keeps those of a registry, so that a build of the copy names them as an ordinary one does.
    subprocess.run(["cargo", "fetch", "--locked"], cwd=ROOT, check=True)
    machine = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo") / "registry"
    home = folder / ".cargo-home"
    for part in ("index", "cache"):
        shutil.copytree(machine / part, home / "registry" / part)
    environment = {**os.environ, "CARGO_HOME": str(home), "CARGO_NET_OFFLINE": "true", "npm_config_offline": "true", "http_proxy": "http://127.0.0.1:9", "https_proxy": "http://127.0.0.1:9"}
    return subprocess.run([sys.executable, "scripts/build_dist.py", target], cwd=folder, env=environment, capture_output=True, text=True, encoding="utf-8")


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("target")
    parser.add_argument("folder", type=Path)
    parser.add_argument("--leave-out")
    chosen = parser.parse_args(arguments)
    result = build(chosen.target, chosen.folder.resolve(), chosen.leave_out)
    sys.stdout.write(result.stdout)
    sys.stderr.write(result.stderr)
    return result.returncode


if __name__ == "__main__":
    sys.exit(main())
