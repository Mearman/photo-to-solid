#!/usr/bin/env python3
"""Fetch the custom checkpoints with their stored results and logs: `fetch_checkpoints.py [FOLDER]`, by default into `target/checkpoints`.

`configs/checkpoints.json` names the release of this repository that holds them and the digest of every file. A file that is there with its digest is not fetched again, and one with another digest is refused.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import sys
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
LISTED, FOLDER = ROOT / "configs/checkpoints.json", ROOT / "target/checkpoints"
AT_ONCE = 4


class Refused(Exception):
    """Why a file is not the listed one."""


def listed(path: Path = LISTED) -> dict[str, tuple[str, str]]:
    """The address and the digest of every file of the listed checkpoints, by its name."""
    entries: list[dict[str, Any]] = json.loads(path.read_text(encoding="utf-8"))["entries"]
    found: dict[str, tuple[str, str]] = {}
    for entry in entries:
        for file in entry["files"]:
            own = (f"{entry['source'].rstrip('/')}/{urllib.parse.quote(file['path'])}", file["sha256"])
            if found.setdefault(file["path"], own) != own:
                raise Refused(f"{file['path']} is listed with two digests or places")
    return found


def fetched(address: str, digest: str, target: Path) -> None:
    """Puts one file in its place, once its bytes have the digest."""
    if target.exists() and hashlib.sha256(target.read_bytes()).hexdigest() == digest:
        return
    with urllib.request.urlopen(address, timeout=120) as source:
        content = source.read()
    if hashlib.sha256(content).hexdigest() != digest:
        raise Refused(f"{address} has another digest than configs/checkpoints.json gives")
    part = target.with_name(f".{target.name}")
    part.write_bytes(content)
    part.rename(target)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, nargs="?", default=FOLDER, help="where the files are kept (default: target/checkpoints)")
    given = parser.parse_args()
    given.folder.mkdir(parents=True, exist_ok=True)
    try:
        files = listed()
        with concurrent.futures.ThreadPoolExecutor(AT_ONCE) as pool:
            list(pool.map(lambda own: fetched(own[1][0], own[1][1], given.folder / own[0]), files.items()))
    except (OSError, Refused) as error:
        print(f"fetch_checkpoints.py: {error}", file=sys.stderr)
        return 1
    print(f"{len(files)} files in {given.folder}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
