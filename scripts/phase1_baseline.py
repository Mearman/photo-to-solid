#!/usr/bin/env python3
"""Score every component of the Phase 1 table on the fixtures of `tests/fixtures/phase1/benchmark.json` (`A-030`).

Each slot's weight-free component runs, and beside it every weight of the slot that is cleared with all its ancestors. A weight is fetched by the digest that the manifest pins and converted by `scripts/convert_weight.py`. `--write` writes `reports/phase1_baseline.json`, from which `scripts/slot_status.py` learns which weights a build ships, and pins their converted files in the manifest, and `--check` runs everything again and compares.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

import convert_weight
import slot_status
import weight_signatures

ROOT = Path(__file__).resolve().parent.parent
BENCHMARK = ROOT / "tests/fixtures/phase1/benchmark.json"
TOLERANCES = ROOT / "configs/parity_tolerances.json"
LIMITS = ROOT / "configs/limits.json"
SLOTS = ("automatic-masking", "click-guided-masking", "single-image", "relief", "dense")
# The kinds of fixture that every slot needs.
KINDS = ("rendered", "photographs")
Json = dict[str, Any]


def benchmark() -> Json:
    """The fixtures of every slot."""
    slots: Json = json.loads(BENCHMARK.read_text(encoding="utf-8"))["slots"]
    return slots


def cleared(slot: str, by_name: dict[str, slot_status.Entry]) -> list[str]:
    """The weights of a slot that may be distributed, whatever their score."""
    weights = slot_status.SLOTS[slot][1] if slot in slot_status.SLOTS else {}
    return [name for name in weights if not slot_status.uncleared(name, by_name)]


def program() -> Path:
    """Builds the program that scores one component on one fixture."""
    command = ["cargo", "build", "--release", "--locked", "--message-format", "json", "-p", "recon-testkit", "--example", "phase1_component"]
    built = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True).stdout
    made = [json.loads(line).get("executable") for line in built.splitlines() if '"executable":"' in line]
    return Path([path for path in made if path][-1])


def score(runner: Path, component: str, fixtures: list[Json], weights: dict[str, Path], at_once: int) -> Json:
    """The mean error of a component over its fixtures, negated so that more is better, with the largest peak and what the component states that it holds at most."""

    def one(fixture: Json) -> Json:
        given = [f"{name}={path}" for name, path in weights.items()]
        ended = subprocess.run([str(runner), component, json.dumps(fixture), *given], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        if ended.returncode:
            raise SystemExit(f"{component} on {json.dumps(fixture)}: {ended.stderr.strip()}")
        found: Json = json.loads(ended.stdout.splitlines()[-1])
        if found["peak"] > found["estimate"]:
            raise SystemExit(f"{component} on {json.dumps(fixture)} held {found['peak']} bytes, more than its estimate of {found['estimate']}")
        return found

    with concurrent.futures.ThreadPoolExecutor(at_once) as pool:
        results = list(pool.map(one, fixtures))
    errors = [float(result["error"]) for result in results]
    return {
        "score": round(-sum(errors) / len(errors), 6),
        "errors": [round(error, 6) for error in errors],
        "peak": max(int(result["peak"]) for result in results),
        "estimate": max(int(result["estimate"]) for result in results),
    }


def pinned(name: str, cache: Path) -> list[Json]:
    """The converted forms of a weight as the manifest pins them."""
    by_name = {str(entry["name"]): entry for entry in slot_status.entries(slot_status.MANIFEST)}
    files = weight_signatures.published(by_name[name], cache)
    return weight_signatures.pinned(convert_weight.forms(name, files, convert_weight.SIZES))


def pin(cache: Path) -> None:
    """Writes the digests of the converted files of every cleared weight into the manifest, and the status that the report gives each."""
    content = json.loads(slot_status.MANIFEST.read_text(encoding="utf-8"))
    by_name = {str(entry["name"]): entry for entry in content["entries"]}
    for slot in slot_status.SLOTS:
        for name in cleared(slot, by_name):
            by_name[name]["converted"] = pinned(name, cache)
    slot_status.MANIFEST.write_text(json.dumps(content, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    subprocess.run([sys.executable, str(ROOT / "scripts/slot_status.py"), "--write"], check=True)


def measured(cache: Path, only: str | None = None) -> Json:
    """The whole report."""
    by_name = {str(entry["name"]): entry for entry in slot_status.entries(slot_status.MANIFEST)}
    runner = program()
    report: Json = {}
    for slot, given in benchmark().items():
        if only not in (None, slot):
            continue
        fixtures = [fixture for kind in KINDS for fixture in given[kind]]
        components: Json = {given["weight_free"]: {**score(runner, given["weight_free"], fixtures, {}, 4), "download": 0}}
        for name in cleared(slot, by_name):
            files = weight_signatures.published(by_name[name], cache)
            # The form in which the weight was published is the smallest one that keeps its numbers.
            own = convert_weight.forms(name, files, convert_weight.SIZES)[0]
            with tempfile.TemporaryDirectory() as folder:
                weights = {file["identifier"]: Path(folder) / file["path"] for file in own["files"]}
                for file in own["files"]:
                    weights[file["identifier"]].write_bytes(file["content"])
                size = sum(path.stat().st_size for path in weights.values())
                components[name] = {**score(runner, name, fixtures, weights, 1), "download": size}
        report[slot] = {"metric": given["metric"], "unit": given["unit"], "components": components}
    return {"slots": report}


def incomplete() -> list[str]:
    """What the list of fixtures lacks."""
    wrong = []
    slots = benchmark()
    for slot in SLOTS:
        given = slots.get(slot, {})
        for kind in KINDS:
            if not given.get(kind):
                wrong.append(f"{slot} has no {kind}" + (": it needs openly licensed ones with known masks, normals, poses, or scans, and none is recorded" if kind == "photographs" else ""))
    limits = json.loads(LIMITS.read_text(encoding="utf-8"))
    for kind in KINDS:
        own = {slot: slots.get(slot, {}).get(kind, []) for slot in SLOTS}
        clicks = [fixture.get("clicks", []) for fixture in own["click-guided-masking"]]
        if not any(min(places, default=0) < 0 < max(places, default=0) for places in clicks):
            wrong.append(f"no fixture of the {kind} has clicks on both sides of an object's edge")
        if not any(fixture.get("size", 0) > 0 for fixture in own["dense"]):
            wrong.append(f"no dense set of the {kind} shows an object of known size")
        if any(fixture.get("views", 0) < limits["dense_views_min"]["value"] for fixture in own["dense"]):
            wrong.append(f"a dense set of the {kind} has fewer than dense_views_min photos")
        if any(fixture.get("lights", 0) < limits["relief_images_min"]["value"] for fixture in own["relief"]):
            wrong.append(f"a lighting stack of the {kind} has fewer than relief_images_min images")
    return wrong


def outdated(cache: Path) -> list[str]:
    """Every difference between the committed report and what the components do now."""
    if not slot_status.REPORT.is_file():
        return ["there is no committed report"]
    stored = json.loads(slot_status.REPORT.read_text(encoding="utf-8"))["slots"]
    tolerance = json.loads(TOLERANCES.read_text(encoding="utf-8"))["evaluation_metrics"]["values"]["relative_error_max"]["value"]
    now = measured(cache)["slots"]
    wrong = [f"{slot} is not in the report" for slot in SLOTS if slot not in stored]
    by_name = {str(entry["name"]): entry for entry in slot_status.entries(slot_status.MANIFEST)}
    for slot in slot_status.SLOTS:
        wrong += [f"the manifest pins other converted files of {name} than the conversion gives" for name in cleared(slot, by_name) if by_name[name].get("converted") != pinned(name, cache)]
    for slot in {*stored, *now}:
        then, own = (report.get(slot, {}).get("components", {}) for report in (stored, now))
        wrong += [f"the report has no score of {name} in {slot}" for name in sorted({*own} - {*then})]
        wrong += [f"the report scores {name} in {slot}, which is no longer measured" for name in sorted({*then} - {*own})]
        for name in sorted({*own} & {*then}):
            if own[name]["download"] != then[name]["download"]:
                wrong.append(f"{name} in {slot} takes {own[name]['download']} bytes, and {then[name]['download']} in the report")
            for new, old in zip([own[name]["score"], *own[name]["errors"]], [then[name]["score"], *then[name]["errors"]], strict=True):
                if abs(new - old) > tolerance * max(abs(new), abs(old)):
                    wrong.append(f"{name} in {slot} gives {new}, and {old} in the report")
            if own[name]["peak"] > then[name]["estimate"]:
                wrong.append(f"{name} in {slot} held {own[name]['peak']} bytes, more than the estimate of {then[name]['estimate']} in the report")
    return wrong


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    default = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "photo-to-solid/published"
    parser.add_argument("--cache", type=Path, default=default, help="where published files are kept between runs")
    parser.add_argument("--slot", choices=SLOTS, help="with --write, measure this slot alone and keep the rest of the report")
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--write", action="store_true")
    action.add_argument("--provision", type=Path, metavar="FOLDER", help="write the converted files of every weight that ships, for the suite `weights`, which finds them by PHOTO_TO_SOLID_WEIGHTS")
    arguments = parser.parse_args()
    if arguments.provision:
        arguments.provision.mkdir(parents=True, exist_ok=True)
        for entry in slot_status.entries(slot_status.MANIFEST):
            if entry.get("status") == "shipped" and entry.get("converted"):
                files = weight_signatures.published(entry, arguments.cache)
                for form in convert_weight.forms(str(entry["name"]), files, convert_weight.SIZES):
                    for file in form["files"]:
                        (arguments.provision / file["path"]).write_bytes(file["content"])
        return 0
    if arguments.write:
        report = measured(arguments.cache, arguments.slot)["slots"]
        if arguments.slot and slot_status.REPORT.is_file():
            report = {**json.loads(slot_status.REPORT.read_text(encoding="utf-8"))["slots"], **report}
        slot_status.REPORT.parent.mkdir(exist_ok=True)
        ordered = {slot: report[slot] for slot in SLOTS if slot in report}
        slot_status.REPORT.write_text(json.dumps({"slots": ordered}, indent=1) + "\n", encoding="utf-8")
        pin(arguments.cache)
        return 0
    chosen = os.environ.get("PHOTO_TO_SOLID_ONLY")
    failed = False
    for test, run in (("list_complete", incomplete), ("report_current", lambda: outdated(arguments.cache))):
        if chosen not in (None, f"baseline::{test}"):
            continue
        wrong = run()
        print("\n".join(wrong), file=sys.stderr)
        print(f"test baseline::{test} ... {'FAILED' if wrong else 'ok'}", flush=True)
        failed |= bool(wrong)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
