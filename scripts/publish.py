#!/usr/bin/env python3
"""Publishes a built bundle to a distribution, or refuses to (`A-016`, `A-120`, `A-153`).

`publish.py DISTRIBUTION [--dry-run] [--dist FOLDER] [--manifest FILE]` refuses a research build, a bundle of another build than this one, a bundle that the licence gate refuses, and a store-signed distribution that carries a weak-copyleft module without an approved legal-review record for this build. `--dry-run` only reports. A real run hands the folder to the program that `PHOTO_TO_SOLID_STORE` names, which stands for the store.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

import support
from build_digest import digest as build_digest

ROOT = Path(__file__).resolve().parent.parent
# Which bundle each distribution ships.
BUNDLES = {"app-store-ios": "ios", "app-store-macos": "macos", "google-play": "android", "microsoft-store": "windows", "web": "pwa", "github-release": "linux"}
WEAK_COPYLEFT = ("LGPL", "MPL", "EPL", "CDDL")


def weak_copyleft(listing: dict[str, object], manifest: Path) -> list[str]:
    """The components of the bundle whose entry has a weak-copyleft licence."""
    entries = {entry["name"]: entry for entry in json.loads(manifest.read_text(encoding="utf-8"))["entries"]}
    held = {item["entry"] for item in listing["files"]}
    return sorted(name for name in held if str(entries.get(name, {}).get("licence", "")).startswith(WEAK_COPYLEFT))


def refusals(distribution: str, listing: dict[str, object], manifest: Path, build: str, approved: list[dict[str, object]], gate: list[str]) -> list[str]:
    """Why the bundle may not be published, empty where it may. `gate` holds what the licence gate found."""
    found = []
    if listing["profile"] != "shipped":
        found.append(f"the bundle is a {listing['profile']} build, which is never published (A-153)")
    if listing["target"] != BUNDLES[distribution]:
        found.append(f"the bundle is for {listing['target']}, and {distribution} ships {BUNDLES[distribution]}")
    if listing["digest"] != build:
        found.append("the bundle was built from other files than these")
    found += [f"the licence gate: {line}" for line in gate]
    if distribution in support.STORE_SIGNED and (carried := weak_copyleft(listing, manifest)):
        name = f"distribution {distribution}"
        reviewed = any(record.get("class") == name and support.shows(record, support.classes(ROOT)[name], build) for record in approved)
        if not reviewed:
            found.append(f"a store signs {distribution}, the bundle carries {', '.join(carried)}, and no approved legal-review record states for this build that the duties are met (A-016)")
    return found


def licence_gate(dist: Path, manifest: Path) -> list[str]:
    """What `check_licences.py` finds wrong with the bundle."""
    result = subprocess.run([sys.executable, str(ROOT / "scripts/check_licences.py"), "--manifest", str(manifest), "--bundle", str(dist)], capture_output=True, text=True, encoding="utf-8")
    if result.returncode == 0:
        return []
    return [line for line in (result.stdout + result.stderr).splitlines() if line.strip()] or [f"it exits {result.returncode}"]


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("distribution", choices=sorted(BUNDLES))
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--dist", type=Path, help="the bundle, by default the one of the distribution's target under dist/")
    parser.add_argument("--manifest", type=Path, default=ROOT / "manifests/deps.json")
    chosen = parser.parse_args(arguments)
    dist = chosen.dist or ROOT / "dist" / BUNDLES[chosen.distribution]
    listing = json.loads((dist / "bundle.json").read_text(encoding="utf-8"))
    found = refusals(chosen.distribution, listing, chosen.manifest, build_digest(), support.approved_records(ROOT), licence_gate(dist, chosen.manifest))
    for line in found:
        print(f"publish.py: refused: {line}")
    if found:
        return 1
    if chosen.dry_run:
        print(f"publish.py: {chosen.distribution} would be published")
        return 0
    store = os.environ.get("PHOTO_TO_SOLID_STORE")
    if not store:
        print("publish.py: PHOTO_TO_SOLID_STORE names no program that publishes")
        return 1
    return subprocess.run([store, chosen.distribution, str(dist)]).returncode


if __name__ == "__main__":
    sys.exit(main())
