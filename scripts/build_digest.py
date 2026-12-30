#!/usr/bin/env python3
"""The build digest of `A-120`: what an item of support evidence names, so that it counts for one set of files only.

`build_digest.py [FOLDER]` prints the digest of the repository at FOLDER, by default this one. It covers the path, the executable bit, and the content of every file that Git tracks, apart from the support matrix, whose records name the digest, the release notes, and the reports of benchmarks and verification, which no build reads. The other reports, such as the baseline that decides which weights ship, are covered. So it covers more than a release build reads and never less: the sources, the configuration, the lockfiles, which pin every dependency by its digest, and the pinned toolchain.
"""

from __future__ import annotations

import hashlib
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# Files, and folders ending in a slash, that the digest leaves out.
LEFT_OUT = ("configs/support_matrix.json", "RELEASE_NOTES.md", "reports/benchmark/", "reports/verify/")


def covered(root: Path) -> list[tuple[str, str]]:
    """The path and Git's mode of each tracked file that the digest covers, sorted by path."""
    listed = subprocess.run(["git", "ls-files", "--stage", "-z"], cwd=root, check=True, capture_output=True, text=True, encoding="utf-8").stdout
    files = []
    for item in filter(None, listed.split("\0")):
        stated, path = item.split("\t", 1)
        if not any(path == left or (left.endswith("/") and path.startswith(left)) for left in LEFT_OUT):
            files.append((path, stated.split(" ", 1)[0]))
    return sorted(files)


def digest(root: Path = ROOT) -> str:
    """The digest of the covered files as they lie in the working tree, so that a change counts before it is committed."""
    whole = hashlib.sha256()
    for path, mode in covered(root):
        content = hashlib.sha256((root / path).read_bytes()).hexdigest()
        whole.update(f"{mode} {content} {path}\0".encode())
    return whole.hexdigest()


if __name__ == "__main__":
    print(digest(Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT))
