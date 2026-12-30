"""Prepare the pre-release that holds the custom checkpoints: `publish.py CHECKPOINTS TAG`.

CHECKPOINTS holds what `collect.py` and `measure.py` gave: the converted files, the logs of the runs, and a result `NAME.json` for each checkpoint. `configs/checkpoints.json` gets an entry for each, with the digest of every file that the pre-release TAG holds, and `manifests/deps.json` gets the same checkpoint as recorded. The licence gate then judges the checkpoints as shipped. Nothing is uploaded: the command that does so is printed once the gate passes.
"""

from __future__ import annotations

import argparse
import copy
import json
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

import results

Json = dict[str, Any]
ROOT = Path(__file__).resolve().parent.parent
MANIFEST, STORED = ROOT / "manifests/deps.json", ROOT / "configs/checkpoints.json"
REPOSITORY = "Mearman/photo-to-solid"
# The record whose terms are those of every model that this repository trains.
OWN_TERMS = "photo-to-solid-cad-teacher"
# The one of the two licences of the project under which it distributes a model.
ELECTED = "MIT"
NOTES = {"2": "Generator of fields from sparse views", "3": "Parametric decoder"}


def described(name: str, folder: Path, tag: str, terms: Json) -> Json:
    """The entry of a checkpoint in `configs/checkpoints.json`."""
    own = results.CHECKPOINTS[name]
    result: Json = json.loads((folder / f"{name}.json").read_text(encoding="utf-8"))
    weights = results.files(name, folder)
    if results.identity(weights) != result["digest"]:
        raise SystemExit(f"{name}.json tells of other files")
    runs = [run for run in (own.taught, own.rewarded) if run]
    beside = [folder / f"{name}.json", *(folder / f"{run}.{what}.json" for run in runs for what in ("log", "data"))]
    held = [{"path": path.name, "sha256": results.digest(path), "bytes": path.stat().st_size, **({"precision": own.precision} if path in weights else {})} for path in (*weights, *beside)]
    lineage = result["lineage"]
    return {
        "name": name, "kind": "weight", "source": f"https://github.com/{REPOSITORY}/releases/download/{tag}", "targets": [], "status": "shipped", "delivery": "on-demand",
        "note": f"{NOTES[own.phase]}, {own.kind}, {own.tier} (T-009).", "licence": terms["licence"], "elected": [ELECTED], "clearance": copy.deepcopy(terms["clearance"]),
        "lineage": {"bases": lineage["base"], "teachers": lineage["teachers"], "datasets": lineage["datasets"]}, "files": held,
    }


def recorded(entry: Json) -> Json:
    """The same checkpoint for `manifests/deps.json`, which ships only what a gate promoted."""
    kept = {key: value for key, value in entry.items() if key not in ("status", "delivery")}
    return {**{key: kept.pop(key) for key in ("name", "kind", "source", "targets")}, "status": "recorded", "reason": "not-chosen", **kept}


def merged(manifest: Json, stored: Json) -> Json:
    """The manifest in which every stored checkpoint is shipped, since publishing one is distribution."""
    names = {entry["name"] for entry in stored["entries"]}
    return {**manifest, "entries": [*(entry for entry in manifest["entries"] if entry["name"] not in names), *stored["entries"]]}


def refused(manifest: Json) -> list[str]:
    """What the licence gate has against a manifest."""
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder, "manifest.json")
        path.write_text(json.dumps(manifest), encoding="utf-8")
        found = subprocess.run([sys.executable, str(ROOT / "scripts/check_licences.py"), "--manifest", str(path), "--manifest-only"], cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=False)
    return [] if found.returncode == 0 else (found.stdout + found.stderr).splitlines()


def checkpoint_digest(entry: Json) -> str:
    """The digest under which the report knows the checkpoint of an entry."""
    return results.identity_of([(file["path"], file["sha256"]) for file in entry["files"] if file["path"].endswith(".p2sw")])


def unpromoted(manifest: Json, stored: Json, report: Json, held: set[str]) -> list[str]:
    """The stored checkpoints that ship without a promotion: as an entry of the manifest, or by the name or the digest of a file that a bundle holds."""
    shipped = {entry["name"]: entry for entry in manifest["entries"] if entry["status"] == "shipped"}
    found = []
    for entry in stored["entries"]:
        name, digests = entry["name"], {file["sha256"] for file in entry["files"] if file["path"].endswith(".p2sw")}
        promoted = report["checkpoints"].get(checkpoint_digest(entry), {}).get("status") == "promoted"
        same = name not in shipped or checkpoint_digest(shipped[name]) == checkpoint_digest(entry)
        if (name in shipped or held & {name, *digests}) and not (promoted and same):
            found.append(name)
    return found


def written(path: Path, content: Json) -> None:
    path.write_text(json.dumps(content, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoints", type=Path, help="the folder of the checkpoints, their results, and the logs")
    parser.add_argument("tag", help="the tag of the pre-release")
    given = parser.parse_args()
    manifest: Json = json.loads(MANIFEST.read_text(encoding="utf-8"))
    entries = {entry["name"]: entry for entry in manifest["entries"]}
    stored: Json = {"schema": manifest["schema"], "entries": [described(name, given.checkpoints, given.tag, entries[OWN_TERMS]) for name in results.CHECKPOINTS]}
    for entry in stored["entries"]:
        entries[entry["name"]] = recorded(entry)
    manifest["entries"] = list(entries.values())
    if faults := refused(merged(manifest, stored)):
        print("\n".join(faults), file=sys.stderr)
        return 1
    written(STORED, stored)
    written(MANIFEST, manifest)
    files = sorted({file["path"] for entry in stored["entries"] for file in entry["files"]})
    print(shlex.join(["gh", "release", "create", given.tag, "--repo", REPOSITORY, "--prerelease", "--title", "Custom checkpoints", "--notes", "The checkpoints of configs/checkpoints.json with their results and logs.", *(str(given.checkpoints / name) for name in files)]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
