#!/usr/bin/env python3
"""The parity suite of `T-010`.

`parity.py --target TARGET@ENVIRONMENT` runs every fixture of `tests/parity/matrix.json` that the target has through that target's driver and writes `reports/parity/TARGET@ENVIRONMENT.json`. A driver is the command that the matrix names for the target. It is given the fixtures' identifiers and prints one JSON object with `versions`, `values`, and `results`, which holds for each identifier whether it `passed` and, if not, why. A fixture without a result has failed, so a target without a driver fails every one.

`parity.py --aggregate` reads the reports of all targets and checks them against each other and the matrix.

Both print one line for each test in the form that `scripts/verify_task.py` reads.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

from build_digest import digest as build_digest

ROOT = Path(__file__).resolve().parent.parent
MATRIX = "tests/parity/matrix.json"
REPORTS = "reports/parity"
# The target whose CPU run the others are compared with.
REFERENCE = "tauri@linux-ci"


def matrix(root: Path) -> dict[str, object]:
    return json.loads((root / MATRIX).read_text(encoding="utf-8"))


def fixtures_of(listed: dict[str, object], target: str) -> list[dict[str, object]]:
    return [fixture for fixture in listed["fixtures"] if fixture["targets"] == "all" or target in fixture["targets"]]


def driven(command: list[str] | None, identifiers: list[str], root: Path) -> dict[str, object]:
    """What the driver reports, with every fixture failed where there is none or it breaks."""
    if command is None:
        return {"versions": {}, "values": {}, "results": {name: {"passed": False, "why": "the target has no driver"} for name in identifiers}}
    # What it says of its builds and errors goes straight to the log.
    result = subprocess.run([*command, *identifiers], cwd=root, stdout=subprocess.PIPE, text=True, encoding="utf-8")
    try:
        told = json.loads(result.stdout)
    except json.JSONDecodeError:
        told = {"versions": {}, "values": {}, "results": {}}
    why = f"the driver gave no result and exited {result.returncode}"
    told["results"] = {name: told["results"].get(name, {"passed": False, "why": why}) for name in identifiers}
    return told


def verdicts(failures: dict[str, list[str]]) -> int:
    """Prints a line for each test with what failed it, and gives the exit status."""
    for test, lines in failures.items():
        for line in lines:
            print(f"  {test}: {line}")
        print(f"test {test} ... {'FAILED' if lines else 'ok'}")
    return 1 if any(failures.values()) else 0


def run(target: str, root: Path = ROOT) -> int:
    listed = matrix(root)
    if target not in listed["targets"]:
        raise SystemExit(f"{target} is no target of {MATRIX}")
    chosen = fixtures_of(listed, target)
    told = driven(listed["targets"][target]["driver"], [fixture["id"] for fixture in chosen], root)
    report = {"target": target, "digest": build_digest(root), **told}
    path = root / REPORTS / f"{target}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8", newline="\n")
    failures: dict[str, list[str]] = {}
    for fixture in chosen:
        result = told["results"][fixture["id"]]
        for test in fixture["tests"]:
            lines = failures.setdefault(test, [])
            if result.get("passed") is not True:
                # A state of a job has its reason on a line of its own.
                why = " ".join(str(result.get("why", "failed")).split())
                lines.append(f"{fixture['id']}: {why}")
    return verdicts(failures)


def lacked(folder: Path, root: Path = ROOT) -> list[str]:
    """The entries that a bundle lists as absent and that nothing in it shows to be part of what ships.

    A build lists every entry without a folder of its own, a registry package among them. Such a package is part of the bundle only if its dependency graph names it or the bundle holds the texts of what a linker took from it.
    """
    absent = json.loads((folder / "bundle.json").read_text(encoding="utf-8"))["absent"]
    packages = {entry["name"]: entry.get("packages", []) for entry in json.loads((root / "manifests/deps.json").read_text(encoding="utf-8"))["entries"]}
    graph = folder / "evidence/cargo-metadata.json"
    listed = json.loads(graph.read_text(encoding="utf-8"))["packages"] if graph.is_file() else []
    built = {f"pkg:cargo/{package['name']}@{package['version']}" for package in listed}
    # Texts that `manifests/licences/` holds are copied whether or not anything is built, so only a crate's texts, which a linker's map calls for, show it.
    linked = {name for name in absent if (folder / "licences" / name).is_dir() and any(package.startswith("pkg:cargo/") for package in packages.get(name, []))}
    return [name for name in absent if not built & set(packages.get(name, [])) and name not in linked]


def version_key(version: str) -> list[int]:
    return [int(part) for part in version.split(".")]


def aggregate(root: Path = ROOT, bundles: Path | None = None) -> int:
    listed = matrix(root)
    build = build_digest(root)
    reports = {}
    for target in listed["targets"]:
        path = root / REPORTS / f"{target}.json"
        if path.is_file():
            reports[target] = json.loads(path.read_text(encoding="utf-8"))
    every: list[str] = []
    versions: list[str] = []
    for target, stated in listed["targets"].items():
        report = reports.get(target)
        if report is None or report["digest"] != build:
            every.append(f"{target}: no report for this build")
            continue
        every += [f"{target}: {fixture['id']} did not pass" for fixture in fixtures_of(listed, target) if report["results"].get(fixture["id"], {}).get("passed") is not True]
        for component, minimum in stated["minimum"].items():
            ran = report["versions"].get(component, [])
            if minimum is None or not ran or min(ran, key=version_key) != minimum:
                versions.append(f"{target}: ran {component} {ran}, and the matrix states {minimum} as the minimum")
    for listing in sorted((bundles or root / "dist").glob("*/bundle.json")):
        every += [f"the {listing.parent.name} bundle lacks {name}" for name in lacked(listing.parent, root)]
    contracts: list[str] = []
    reference = reports.get(REFERENCE, {}).get("values", {}).get("contract_versions")
    for target in listed["targets"]:
        own = reports.get(target, {}).get("values", {}).get("contract_versions")
        if reference is None or own != reference:
            contracts.append(f"{target}: contract versions {own} where the reference has {reference}")
    return verdicts({"aggregate::every_report": every + versions, "aggregate::contract_versions": contracts})


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--target")
    group.add_argument("--aggregate", action="store_true")
    chosen = parser.parse_args(arguments)
    return aggregate() if chosen.aggregate else run(chosen.target)


if __name__ == "__main__":
    sys.exit(main())
