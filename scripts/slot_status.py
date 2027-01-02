#!/usr/bin/env python3
"""Decide which weights of the Phase 1 component table a build ships (`A-030`, `A-122`).

A weight ships only where it and every ancestor of it are cleared in the manifest and the baseline report keeps it, which it does only where the weight beats its slot's weight-free component. Without a report nothing is kept. `--check` fails if the manifest gives another status, and `--write` corrects it. `scripts/build_dist.py` refuses a manifest that fails the check.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "manifests/deps.json"
REPORT = ROOT / "reports/phase1_baseline.json"
TARGETS = ["pwa", "linux", "windows", "macos", "ios", "android"]

# The slots of the table that a weight can fill, each with the component that needs none, and the weights with their roles. The three forms of one component share its place.
SLOTS: dict[str, tuple[str, dict[str, str]]] = {
    "automatic-masking": ("graph-cut-segmenter", {"ormbg": "default", "birefnet-lite": "alternative"}),
    "click-guided-masking": ("graph-cut-segmenter", {"sam2.1-tiny-int8": "default", "sam2.1-tiny-fp16": "default", "sam2.1-tiny-q4f16": "default"}),
    "single-image": ("silhouette-inflation", {"trellis-v1": "default", "triposr": "alternative", "mdt-dist": "selected"}),
}

Entry = dict[str, object]
Report = dict[str, object]


def entries(manifest: Path) -> list[Entry]:
    """The entries of a manifest."""
    content = json.loads(manifest.read_text(encoding="utf-8"))
    return content["entries"] if isinstance(content, dict) else content


def verdict(entry: Entry, of: str) -> str:
    """What the entry's clearance says of its territory or commercial terms, `missing` where it says nothing."""
    clearance = entry.get("clearance")
    part = clearance.get(of) if isinstance(clearance, dict) else None
    return str(part.get("verdict", "missing")) if isinstance(part, dict) else "missing"


def uncleared(name: str, by_name: dict[str, Entry], above: tuple[str, ...] = ()) -> list[str]:
    """Why a weight may not be distributed: each item of its ancestry that lacks a clearance (`A-014`, `A-034`, `A-096`)."""
    if name in above:
        return [f"{name} is its own ancestor"]
    entry = by_name.get(name)
    if entry is None:
        return [f"{name} has no entry"]
    faults = []
    if verdict(entry, "territory") != "cleared":
        faults.append(f"the territory terms of {name} are not cleared")
    if entry.get("kind") == "dataset":
        return faults
    if verdict(entry, "commercial") != "cleared":
        faults.append(f"the commercial terms of {name} are not cleared")
    lineage = entry.get("lineage")
    lineage = lineage if isinstance(lineage, dict) else {}
    for role in ("bases", "teachers", "datasets"):
        listed = lineage.get(role)
        if isinstance(listed, list):
            for ancestor in listed:
                faults += uncleared(str(ancestor), by_name, (*above, name))
        elif not (role != "datasets" and isinstance(listed, dict) and str(listed.get("none", "")).strip()):
            faults.append(f"the {role} of {name} are not stated")
    if "incomplete" in lineage:
        faults.append(f"the ancestry of {name} is incomplete")
    return faults


def score(report: Report, slot: str, component: str) -> float | None:
    """The score of a component in a slot, where more is better, or `None` where the report has none."""
    slots = report.get("slots")
    own = slots.get(slot) if isinstance(slots, dict) else None
    components = own.get("components") if isinstance(own, dict) else None
    found = components.get(component) if isinstance(components, dict) else None
    value = found.get("score") if isinstance(found, dict) else None
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else None


def losing(report: Report, slot: str, component: str) -> str | None:
    """Why the baseline report does not keep a weight, or `None` where it does."""
    weight_free = SLOTS[slot][0]
    own, other = score(report, slot, component), score(report, slot, weight_free)
    if own is None:
        return f"the baseline report has no score for {component}"
    if other is None:
        return f"the baseline report has no score for {weight_free}, which {component} has to beat"
    if own <= other:
        return f"{component} does not beat {weight_free} in the baseline report"
    return None


def wanted(listed: list[Entry], report: Report) -> dict[str, tuple[str, list[str]]]:
    """The status of every weight of the table that has an entry, `shipped`, `uncleared`, or `not-chosen`, with the reasons against it."""
    by_name = {str(entry["name"]): entry for entry in listed}
    found: dict[str, tuple[str, list[str]]] = {}
    for slot, (_, weights) in SLOTS.items():
        for name in weights:
            if name not in by_name:
                continue
            faults = uncleared(name, by_name)
            lost = losing(report, slot, name)
            if faults:
                found[name] = ("uncleared", faults)
            elif lost is not None:
                found[name] = ("not-chosen", [lost])
            else:
                found[name] = ("shipped", [])
    return found


def stated(entry: Entry) -> str:
    """The status that an entry gives, by the names of `wanted`."""
    return "shipped" if entry.get("status") == "shipped" else str(entry.get("reason", "recorded"))


def faults(listed: list[Entry], report: Report) -> list[str]:
    """Every weight whose entry gives another status than its clearances and the report do."""
    by_name = {str(entry["name"]): entry for entry in listed}
    lines = []
    for name, (status, reasons) in wanted(listed, report).items():
        if stated(by_name[name]) != status:
            lines.append(f"{name} is {stated(by_name[name])} and should be {status}" + (f": {reasons[0]}" if reasons else ""))
    return lines


def read_report(path: Path) -> Report:
    """The baseline report, empty where there is none, so that nothing ships without one."""
    if not path.is_file():
        return {}
    content = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(content, dict):
        raise SystemExit(f"{path} is no report")
    return content


def table(listed: list[Entry], report: Report) -> dict[str, object]:
    """What `orchestrator::slots::SlotTable` reads: the components that ship, each with its score, its forms, and the backends that are barred from it on every target. A slot without one is filled by its weight-free component."""
    by_name = {str(entry["name"]): entry for entry in listed}
    status = wanted(listed, report)
    shipped = []
    for slot, (_, weights) in SLOTS.items():
        for name, role in weights.items():
            if status.get(name, ("", []))[0] != "shipped":
                continue
            forms = by_name[name].get("converted")
            if not isinstance(forms, list) or not forms:
                raise SystemExit(f"{name} ships, and its entry pins no converted file: run scripts/convert_weight.py")
            shipped.append({"id": name, "slot": slot, "role": role, "score": score(report, slot, name), "barred": by_name[name].get("barred", []), "forms": forms})
    return {"shipped": shipped}


def corrected(entry: Entry, status: str) -> Entry:
    """The entry with another status, in the order of the schema."""
    changed: Entry = {}
    for key, value in entry.items():
        if key in ("reason", "delivery"):
            continue
        if key == "targets":
            changed[key] = TARGETS if status == "shipped" else []
        elif key == "status":
            changed[key] = "shipped" if status == "shipped" else "recorded"
            changed["delivery" if status == "shipped" else "reason"] = "on-demand" if status == "shipped" else status
        else:
            changed[key] = value
    return changed


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=MANIFEST)
    parser.add_argument("--report", type=Path, default=REPORT)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--write", action="store_true")
    arguments = parser.parse_args()
    content = json.loads(arguments.manifest.read_text(encoding="utf-8"))
    listed = content["entries"] if isinstance(content, dict) else content
    report = read_report(arguments.report)
    lines = faults(listed, report)
    if arguments.check:
        print("\n".join(lines), end="\n" if lines else "")
        return 1 if lines else 0
    status = wanted(listed, report)
    listed[:] = [corrected(entry, status[str(entry["name"])][0]) if str(entry["name"]) in status and stated(entry) != status[str(entry["name"])][0] else entry for entry in listed]
    arguments.manifest.write_text(json.dumps(content, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
