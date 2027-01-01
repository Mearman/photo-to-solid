#!/usr/bin/env python3
"""Which classes the application and the release notes may call supported (`A-120`).

`configs/support_matrix.json` holds, for every class that `classes()` names, either its evidence records or its name under `unverified`. A record counts only when a maintainer approved the change that added it, it names the digest of this build, it was not made on an emulator or another processor architecture, and it shows what `A-120` requires of its class.

`support.py --check` fails unless the matrix lists exactly the classes. `support.py --release-notes` rewrites `RELEASE_NOTES.md`. `support.py --statuses` prints what the application is given: each class with `supported` or `unverified`, and the digests of the approved records (`A-090`).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from dataclasses import dataclass
from pathlib import Path

import verify_task
from build_digest import digest as build_digest

ROOT = Path(__file__).resolve().parent.parent
MATRIX = "configs/support_matrix.json"
NOTES = "RELEASE_NOTES.md"
# The processor architecture of each environment's host, and of the devices that a mobile target stands for (A-055).
ARCHITECTURES = {"linux-ci": "x86_64", "windows-ci": "x86_64", "macos-ci": "aarch64", "mac-local": "aarch64"}
MOBILE_TARGETS = ("android-chrome", "android-emulator", "mobile-safari", "ios-simulator")
# The backends of A-128 and the neural path of A-129 of each native platform family, with the architectures that A-055 names for it.
PATHS = {
    "ios": (("metal", "mps", "coreml"), ("aarch64",)),
    "macos": (("metal", "mps", "coreml"), ("aarch64",)),
    "linux": (("cuda", "vulkan", "openvino"), ("x86_64", "aarch64")),
    "windows": (("cuda", "vulkan", "windows-ml"), ("x86_64",)),
    "android": (("vulkan", "litert"), ("aarch64",)),
}
# The sensor interfaces that the bridges read. A model joins the matrix with its first record.
SENSOR_INTERFACES = ("arkit", "arcore")
# The distributions that scripts/publish.sh knows that a store signs.
STORE_SIGNED = ("app-store-ios", "app-store-macos", "google-play", "microsoft-store")
# Those that the maintainer signs, or nobody does.
DIRECT = ("web", "github-release")
# What a legal-review record states when the licence duties are met.
DUTIES_MET = "duties met"


@dataclass(frozen=True)
class Required:
    """What a record of one class has to show."""

    checks: frozenset[str]
    architecture: str | None


def classes(root: Path = ROOT) -> dict[str, Required]:
    """Every class that the matrix has to hold, each with what a record of it shows."""
    targets = json.loads((root / "tests/parity/notices.json").read_text(encoding="utf-8"))["targets"]
    found: dict[str, Required] = {}
    for name in targets:
        target, environment = name.split("@")
        architecture = "aarch64" if target in MOBILE_TARGETS else ARCHITECTURES[environment]
        found[f"target {name}"] = Required(frozenset({"parity"}), architecture)
    for platform, (paths, architectures) in PATHS.items():
        for path in paths:
            for architecture in architectures:
                found[f"accelerator {path} {platform} {architecture}"] = Required(frozenset({"accelerator-identity"}), architecture)
    for interface in SENSOR_INTERFACES:
        found[f"depth-sensor {interface}"] = Required(frozenset({"A-089"}), None)
    for distribution in STORE_SIGNED:
        found[f"distribution {distribution}"] = Required(frozenset({"legal-review"}), None)
    return found


def class_of(record: dict[str, object], known: dict[str, Required]) -> str | None:
    """The class of the matrix that a record belongs to. A record of a sensor model belongs to its interface."""
    named = str(record.get("class", ""))
    if named in known:
        return named
    interface = str(record.get("interface", ""))
    return f"depth-sensor {interface}" if named.startswith("depth-sensor ") and f"depth-sensor {interface}" in known else None


def canonical(record: dict[str, object]) -> bytes:
    """The bytes whose digest names a record among the approved ones, as `EvidenceRecord::canonical` of the core writes them."""
    stated = ("class", "build_digest", "host", "date", "passing_checks", "emulated")
    ordered: dict[str, object] = {name: record[name] for name in stated}
    ordered["sensor"] = record.get("sensor")
    ordered.update({name: ordered_value(record[name]) for name in sorted(record) if name not in (*stated, "sensor")})
    return json.dumps(ordered, separators=(",", ":"), ensure_ascii=False).encode()


def ordered_value(value: object) -> object:
    """A value with the keys of its maps sorted, as the core holds what it does not read."""
    if isinstance(value, dict):
        return {name: ordered_value(value[name]) for name in sorted(value)}
    return [ordered_value(item) for item in value] if isinstance(value, list) else value


def shows(record: dict[str, object], required: Required, build: str) -> bool:
    """Whether an approved record shows its class for this build."""
    checks = record.get("passing_checks")
    if record.get("build_digest") != build or record.get("emulated") is not False or not isinstance(checks, list):
        return False
    if not required.checks <= set(checks):
        return False
    if required.architecture is not None and record.get("arch") != required.architecture:
        return False
    if "legal-review" in required.checks:
        return all(record.get(field) for field in ("reviewer", "items")) and record.get("decision") == DUTIES_MET
    return "A-089" not in required.checks or bool(record.get("sensor"))


def adding_commit(root: Path, record: dict[str, object]) -> str | None:
    """The oldest commit whose matrix holds the record, which is the change that added it."""
    listed = verify_task.git(root, "log", "--reverse", "--format=%H", "HEAD", "--", MATRIX, check=False)
    for commit in listed.split():
        content = verify_task.git(root, "show", f"{commit}:{MATRIX}", check=False)
        if content and record in json.loads(content).get("records", []):
            return commit
    return None


def records(root: Path) -> list[dict[str, object]]:
    return json.loads((root / MATRIX).read_text(encoding="utf-8"))["records"]


def approved_records(root: Path) -> list[dict[str, object]]:
    """The records whose adding change a maintainer approved."""
    signers = verify_task.trusted_signers(root)
    return [record for record in records(root) if (commit := adding_commit(root, record)) and verify_task.approved(root, commit, signers)]


def supported(root: Path, approved: list[dict[str, object]], build: str) -> set[str]:
    """The classes that an approved record shows for this build."""
    known = classes(root)
    return {name for record in approved if (name := class_of(record, known)) and shows(record, known[name], build)}


def statuses(root: Path = ROOT) -> dict[str, object]:
    """What the release build gives the application."""
    approved = approved_records(root)
    shown = supported(root, approved, build_digest(root))
    return {
        "classes": {name: "supported" if name in shown else "unverified" for name in classes(root)},
        "approved": sorted(hashlib.sha256(canonical(record)).hexdigest() for record in approved),
    }


def release_notes(root: Path = ROOT) -> str:
    """The release notes, which call a class supported only where the application does."""
    listed = statuses(root)["classes"]
    assert isinstance(listed, dict)
    lines = ["# Release notes", "", "A class is supported only when an approved evidence record shows it for this build (`A-120`). Everything else is `unverified`: its capabilities are in the build, but no such record says that they work there.", "", "| Class | Status |", "| --- | --- |"]
    lines += [f"| {name} | {status} |" for name, status in listed.items()]
    return "\n".join(lines) + "\n"


def unlisted(root: Path = ROOT) -> list[str]:
    """Where the matrix does not hold exactly the classes, each with its records or under `unverified`."""
    matrix = json.loads((root / MATRIX).read_text(encoding="utf-8"))
    known = classes(root)
    named = matrix.get("unverified", [])
    recorded = {class_of(record, known) or f"an unknown class {record.get('class')}" for record in matrix["records"]}
    found = [f"{name}: neither a record nor `unverified`" for name in known if name not in recorded and name not in named]
    found += [f"{name}: both a record and `unverified`" for name in recorded & set(named)]
    found += [f"{name}: no class of the matrix" for name in [*named, *recorded] if name not in known]
    found += [f"{name}: listed twice" for name in {name for name in named if named.count(name) > 1}]
    return found


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--check", action="store_true")
    group.add_argument("--release-notes", action="store_true")
    group.add_argument("--statuses", action="store_true")
    chosen = parser.parse_args(arguments)
    if chosen.check:
        for line in (found := unlisted()):
            print(line)
        return 1 if found else 0
    if chosen.release_notes:
        (ROOT / NOTES).write_text(release_notes(), encoding="utf-8", newline="\n")
    else:
        print(json.dumps(statuses(), indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
