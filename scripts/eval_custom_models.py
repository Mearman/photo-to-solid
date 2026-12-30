#!/usr/bin/env python3
"""Judge the custom models of Phases 2 and 3 (`A-031`, `A-068`, `A-069`, `A-070`, `A-154` to `A-157`).

`--assemble RESULTS` joins the stored results of the suite `eval` into `reports/custom_models.json`: for each checkpoint it applies the gates and gives a status, which is `promoted`, `not promoted` with every gate that it missed, or `baseline`. `--check` fails where the committed report differs from what the stored results give.

A result is one JSON file for each checkpoint, which `training/evaluate.py` writes on the cluster. Everything here is arithmetic on such files, so that it runs without a model.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import sys
from pathlib import Path
from typing import Any, Callable

ROOT = Path(__file__).resolve().parent.parent
EVAL, LIMITS = ROOT / "configs/eval.json", ROOT / "configs/limits.json"
MANIFEST, CANDIDATES, REPORT = ROOT / "manifests/deps.json", ROOT / "configs/candidates.json", ROOT / "reports/custom_models.json"
Json = dict[str, Any]

# What each metric is called, and whether more of it is better.
METRICS: dict[str, bool] = {"surface_error": False, "closed": True, "overlap": True, "compilation": True}
ROLES = ("base", "teacher", "dataset")
# A tensor that a product or convolution reads has to be in blocks of 4 bits in a mobile checkpoint. The others may have these precisions.
FOUR_BITS, OTHERS = {"int4", "int4-32"}, {"int8", "int8-32", "fp16", "fp32"}


class Rejected(Exception):
    """Why a result or a manifest cannot be judged at all."""


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def limit(limits: Json, name: str) -> float:
    return float(limits[name]["value"])


# --- what the objects of a split score ----------------------------------------------------


def mean(values: list[float]) -> float:
    return math.fsum(values) / len(values)


def scored(objects: list[Json]) -> dict[str, float]:
    """The metrics of a split. An object without an output has an error of `D`, and counts as not closed, as not compiled, and as sharing nothing, whatever partial solid a failed compilation left."""
    if not objects:
        raise Rejected("a split holds no object")
    found: dict[str, float] = {}
    if "surface_error" in objects[0] or "closed" in objects[0]:
        found["surface_error"] = mean([float(own["surface_error"]) if own.get("output") else 1.0 for own in objects])
        found["closed"] = mean([float(bool(own.get("output") and own["closed_before_repair"])) for own in objects])
    else:
        # Only the first decode counts, and none that a retry repaired.
        compiled = [bool(own.get("output") and own["compiled_first"]) for own in objects]
        found["compilation"] = mean([float(one) for one in compiled])
        found["overlap"] = mean([float(own["overlap"]) if one else 0.0 for own, one in zip(objects, compiled)])
    return found


def better(metric: str, one: float, two: float) -> bool:
    return one > two if METRICS[metric] else one < two


def loss(metric: str, own: float, parent: float) -> float:
    """How much worse a value is than its parent's, as a share of that one (`A-156`)."""
    worse = parent - own if METRICS[metric] else own - parent
    if worse <= 0:
        return 0.0
    return worse / parent if parent else math.inf


# --- the gates ------------------------------------------------------------------------------


def split_names(phase: str, config: Json) -> list[str]:
    return list(config["phases"][phase]["splits"])


def gate_quality(result: Json, config: Json, limits: Json) -> list[str]:
    """The gates of a phase on its held-out splits."""
    phase, missed = result["phase"], []
    known = {key for key in result["training"]["objects"]}
    for name in split_names(phase, config):
        split = result["splits"][name]
        objects = split["objects"]
        own = scored(objects)
        if len(objects) < limit(limits, "split_objects_min"):
            missed.append(f"{name}: split_objects_min")
        if known & {own_object["object"] for own_object in objects} or known & {own_object.get("shape", "") for own_object in objects} - {""}:
            missed.append(f"{name}: an object is shared with training")
        phase1 = scored(split["phase1"])
        if phase == "2":
            if own["surface_error"] > limit(limits, "field_error_max"):
                missed.append(f"{name}: field_error_max")
            if own["closed"] < limit(limits, "field_closed_min"):
                missed.append(f"{name}: field_closed_min")
            if not better("surface_error", own["surface_error"], phase1["surface_error"]):
                missed.append(f"{name}: surface error against the Phase 1 route")
            continue
        if any(one.get("kind") != "photograph" for one in objects):
            missed.append(f"{name}: an entry is no photograph")
        before = scored(split["before_reinforcement"])
        if 1 - own["compilation"] > limit(limits, "cad_invalid_max"):
            missed.append(f"{name}: cad_invalid_max")
        if own["compilation"] < before["compilation"]:
            missed.append(f"{name}: compilation against the checkpoint before reinforcement learning")
        if own["overlap"] < limit(limits, "cad_iou_min"):
            missed.append(f"{name}: cad_iou_min")
        if own["overlap"] <= phase1["overlap"]:
            missed.append(f"{name}: overlap against the Phase 1 route")
        if own["overlap"] <= before["overlap"]:
            missed.append(f"{name}: overlap against the checkpoint before reinforcement learning")
    if phase == "3" and not result["training"]["photographs"]:
        missed.append("training: no real photograph")
    return missed


def gate_encoder(result: Json, limits: Json) -> list[str]:
    encoder = result["encoder"]
    if encoder["declared"] != encoder["counted"]:
        return ["the declared parameters of the encoder are not those of its tensors"]
    return [] if encoder["counted"] < limit(limits, "encoder_params_max") else ["encoder_params_max"]


def gate_mobile(result: Json, parent: Json | None, config: Json, limits: Json) -> list[str]:
    """The size, format, peak, and loss of a mobile checkpoint."""
    missed = []
    if result["bytes"] >= limit(limits, "mobile_weight_max"):
        missed.append("mobile_weight_max")
    for tensor in result["tensors"]:
        allowed = FOUR_BITS if tensor["multiplied"] else FOUR_BITS | OTHERS
        if tensor["precision"] not in allowed:
            missed.append(f"format: {tensor['name']} is {tensor['precision']}")
    if result["format"] != "P2SW":
        missed.append(f"format: {result['format']}")
    if result["peak"] is None:
        missed.append("inflight_cap: the peak was not measured")
    elif result["peak"] > limit(limits, "inflight_cap"):
        missed.append("inflight_cap")
    if parent is None:
        return [*missed, "mobile_loss_max: there is no FP16 parent"]
    if parent["configuration"] != result["configuration"] or result["configuration"] != config["configuration"]:
        missed.append("mobile_loss_max: the parent ran in another configuration")
    for name in split_names(result["phase"], config):
        own, other = (scored(one["splits"][name]["objects"]) for one in (result, parent))
        missed += [f"{name}: mobile_loss_max of {metric}" for metric in own if loss(metric, own[metric], other[metric]) > limit(limits, "mobile_loss_max")]
    return missed


def gate_desktop(result: Json, mobile: Json | None, config: Json) -> list[str]:
    """A larger tier beats the mobile one on every fixed metric and split, never pooled (`A-070`)."""
    if mobile is None:
        return ["there is no mobile tier to beat"]
    missed = []
    for metric, name in config["phases"][result["phase"]]["comparisons"]:
        own, other = (scored(one["splits"][name]["objects"])[metric] for one in (result, mobile))
        # Where no decode of the mobile tier fails, none can be beaten, and having none too is enough.
        tied = metric == "compilation" and other == 1.0 and own == 1.0
        if not tied and not better(metric, own, other):
            missed.append(f"{name}: {metric} against the mobile tier")
    return missed


def gate_training(result: Json, limits: Json) -> list[str]:
    """What training has to have changed. A miss fails the task and not only the promotion."""
    training, missed = result["training"], []
    distilled = training["distillation"]
    if distilled["weights_before"] == distilled["weights_after"]:
        missed.append("distillation changed no weight")
    if not distilled["loss_after"] <= distilled["loss_before"] * (1 - limit(limits, "train_gain_min")):
        missed.append("train_gain_min")
    if result["phase"] == "3" and result["kind"] != "baseline":
        learnt = training["reinforcement"]
        if learnt["weights_before"] == learnt["weights_after"]:
            missed.append("reinforcement learning changed no weight")
        if not learnt["reward_after"] - learnt["reward_before"] >= limit(limits, "reward_gain_min"):
            missed.append("reward_gain_min")
        if not learnt["reward_of_valid"] > learnt["reward_of_invalid"]:
            missed.append("the reward does not separate valid from invalid programs")
    return missed


# --- lineage and states -----------------------------------------------------------------------


def lineage_faults(result: Json, entry: Json | None, config_digest: str, limits_digest: str) -> list[str]:
    """What is wrong with the lineage manifest of a checkpoint (`A-096`)."""
    lineage, faults = result["lineage"], []
    if not lineage.get("base"):
        faults.append("no base")
    if not lineage.get("teachers"):
        faults.append("no teacher")
    if not lineage.get("datasets"):
        faults.append("no dataset")
    if result["tier"] == "mobile" and not lineage.get("parent"):
        faults.append("no FP16 parent")
    if not lineage.get("distillation"):
        faults.append("no distillation run")
    if result["phase"] == "3" and result["kind"] != "baseline" and lineage.get("reinforcement") in (None, "", "none"):
        faults.append("no reinforcement-learning run")
    if lineage.get("eval") != config_digest:
        faults.append("another configs/eval.json")
    if lineage.get("limits") != limits_digest:
        faults.append("another configs/limits.json")
    log = result["training"]["log"]
    for key in ("base", "teachers", "datasets"):
        if lineage.get(key) != log[key]:
            faults.append(f"the {key} differ from those of the training run")
        if entry is not None and lineage.get(key) != entry[key]:
            faults.append(f"the {key} differ from those of the manifest entry")
    held = {name for files in lineage.get("files", {}).values() for name in files}
    faults += [f"no listed item holds {name}, which the run opened" for name in log["opened"] if name not in held]
    return faults


def cleared(entry: Json | None, role: str) -> str | None:
    """The term that bars a candidate from a role, or None."""
    if entry is None:
        return "it has no record"
    clearance = entry.get("clearance", {})
    for part in ("territory",) if role == "dataset" else ("territory", "commercial"):
        verdict = clearance.get(part, {"verdict": "unknown"})
        if verdict["verdict"] != "cleared":
            return str(verdict.get("term", verdict["verdict"]))
    return None


def phase_state(phase: str, candidates: Json, entries: dict[str, Json], published: dict[str, int], limits: Json) -> tuple[str, dict[str, dict[str, str]]]:
    """The state of a phase that follows from the clearance records and from how many suitable objects the cleared sets publish for each split, with each rejected candidate and the term that bars it."""
    rejected: dict[str, dict[str, str]] = {}
    empty = False
    for role in ROLES:
        reasons = {one["name"]: cleared(entries.get(one["name"]), role) for one in candidates["phases"][phase][role]}
        rejected[role] = {name: reason for name, reason in reasons.items() if reason is not None}
        empty |= len(rejected[role]) == len(reasons)
    if empty:
        return "role-uncleared", rejected
    filled = all(count >= limit(limits, "split_objects_min") for count in published.values())
    return ("trained" if filled else "split-unfilled"), rejected


def candidate_faults(candidates: Json, entries: dict[str, Json], named: list[str]) -> list[str]:
    """What `configs/candidates.json` lacks: two candidates for each role, every one that the architecture names, and a complete record of each."""
    faults, listed = [], []
    for phase, roles in candidates["phases"].items():
        for role in ROLES:
            if len(roles[role]) < 2:
                faults.append(f"phase {phase} has fewer than two candidates for its {role}")
            for one in roles[role]:
                listed.append(str(one.get("named", "")))
                entry = entries.get(one["name"])
                if entry is None:
                    faults.append(f"{one['name']} has no record")
                    continue
                clearance = entry.get("clearance", {})
                for part in ("territory",) if entry["kind"] == "dataset" else ("territory", "commercial"):
                    verdict = clearance.get(part, {})
                    if "verdict" not in verdict or (verdict["verdict"] != "cleared" and not verdict.get("term")):
                        faults.append(f"the record of {one['name']} is not complete")
    return faults + [f"{name} is no candidate" for name in named if name not in listed]


# --- the report ---------------------------------------------------------------------------------


def judged(results: list[Json], config: Json, limits: Json, states: dict[str, str]) -> dict[str, tuple[str, list[str]]]:
    """The status of each checkpoint by its digest, with every gate that it missed."""
    by_digest = {own["digest"]: own for own in results}
    found: dict[str, tuple[str, list[str]]] = {}
    order: Callable[[Json], int] = lambda own: {"parent": 0, "mobile": 1, "desktop": 2}[own["tier"]]
    for own in sorted(results, key=order):
        if own["kind"] == "baseline":
            found[own["digest"]] = ("baseline", [])
            continue
        missed = gate_quality(own, config, limits) + gate_encoder(own, limits)
        if states[own["phase"]] != "trained":
            missed.append(f"the state of the phase is {states[own['phase']]}")
        if own["tier"] == "mobile":
            missed += gate_mobile(own, by_digest.get(own["lineage"].get("parent", "")), config, limits)
        elif own["tier"] == "desktop":
            mobiles = [one for one in results if one["tier"] == "mobile" and one["phase"] == own["phase"] and one["kind"] == own["kind"]]
            missed += gate_desktop(own, mobiles[0] if mobiles else None, config)
        else:
            missed.append("a parent is stored for comparison alone")
        found[own["digest"]] = ("not promoted" if missed else "promoted", missed)
    return found


def active(phase: str, results: list[Json], statuses: dict[str, tuple[str, list[str]]], tier: str) -> str:
    """What serves the slot of a phase on a host of a tier: the larger promoted checkpoint where the host may run it, then the mobile one, then the Phase 1 route."""
    for wanted in ("desktop", "mobile") if tier == "desktop" else ("mobile",):
        for own in results:
            if own["phase"] == phase and own["tier"] == wanted and statuses[own["digest"]][0] == "promoted":
                return str(own["digest"])
    return "phase1"


def chosen_kind(results: dict[str, Json], config: Json, tolerance: dict[str, float]) -> str:
    """The better kind of Phase 3 candidate: the one that wins the first pair, in the order of `configs/eval.json`, on which they differ beyond tolerance."""
    kinds = sorted(results)
    if len({results[kind]["held_out_digest"] for kind in kinds}) != 1:
        raise Rejected("the kinds were evaluated on different held-out manifests")
    for metric, name in config["phases"]["3"]["comparisons"]:
        values = {kind: scored(results[kind]["splits"][name]["objects"])[metric] for kind in kinds}
        best = max(kinds, key=lambda kind: values[kind] if METRICS[metric] else -values[kind])
        if all(kind == best or abs(values[kind] - values[best]) > tolerance[metric] for kind in kinds):
            return best
    return kinds[0]


def assembled(results: list[Json], config: Json, limits: Json, states: dict[str, Json], digests: Json) -> Json:
    """The committed report."""
    statuses = judged(results, config, limits, {phase: state["state"] for phase, state in states.items()})
    checkpoints = {}
    for own in sorted(results, key=lambda own: str(own["digest"])):
        status, missed = statuses[own["digest"]]
        splits = {
            name: {
                "metrics": rounded(scored(split["objects"])), "phase1": rounded(scored(split["phase1"])),
                **({"before_reinforcement": rounded(scored(split["before_reinforcement"]))} if "before_reinforcement" in split else {}), **split.get("further", {}),
            }
            for name, split in own["splits"].items()
        }
        checkpoints[own["digest"]] = {
            "name": own["name"], "phase": own["phase"], "kind": own["kind"], "tier": own["tier"], "status": status, "missed": missed, "bytes": own["bytes"], "peak": own["peak"], "encoder": own["encoder"]["counted"],
            "splits": splits, "training": gate_training(own, limits), "lineage": own["lineage"],
        }
    serves = {phase: {tier: active(phase, results, statuses, tier) for tier in ("desktop", "mobile")} for phase in config["phases"]}
    return {"schema": 1, "inputs": digests, "phases": states, "active": serves, "checkpoints": checkpoints}


def rounded(metrics: dict[str, float]) -> dict[str, float]:
    return {name: round(value, 6) for name, value in metrics.items()}


def report_faults(report: Json, candidates: Json, entries: dict[str, Json], published: dict[str, dict[str, int]], limits: Json) -> list[str]:
    """Where a report declares another state or rejection than its inputs give."""
    faults = []
    for phase, told in report["phases"].items():
        state, rejected = phase_state(phase, candidates, entries, published[phase], limits)
        if told["state"] != state:
            faults.append(f"phase {phase} is {state}, and the report says {told['state']}")
        if told["rejected"] != rejected:
            faults.append(f"the rejections of phase {phase} differ from the records")
        if state == "role-uncleared" and any(own["phase"] == phase for own in report["checkpoints"].values()):
            faults.append(f"phase {phase} has a checkpoint although a role is not cleared")
        if state != "trained" and any(serving != "phase1" for serving in report["active"][phase].values()):
            faults.append(f"phase {phase} is {state} and does not leave its Phase 1 route active")
    return faults


def read(path: Path) -> Json:
    found: Json = json.loads(path.read_text(encoding="utf-8"))
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=EVAL, help="the splits, metrics, and seeds (default: configs/eval.json)")
    parser.add_argument("--assemble", type=Path, metavar="RESULTS", required=True, help="the folder of the stored results")
    parser.add_argument("--check", action="store_true", help="compare with the committed report instead of writing it")
    given = parser.parse_args()
    config, limits, candidates = read(given.config), read(LIMITS), read(CANDIDATES)
    entries = {str(entry["name"]): entry for entry in read(MANIFEST)["entries"]}
    files = sorted(given.assemble.glob("*.json"))
    results = [read(path) for path in files]
    states: dict[str, Json] = {}
    for phase, told in config["phases"].items():
        published = {name: len(split["objects"]) for name, split in told["splits"].items()}
        state, rejected = phase_state(phase, candidates, entries, published, limits)
        states[phase] = {"state": state, "rejected": rejected}
    digests = {"eval": digest(given.config), "limits": digest(LIMITS), "results": {path.name: digest(path) for path in files}}
    text = json.dumps(assembled(results, config, limits, states, digests), indent=2, ensure_ascii=False) + "\n"
    if given.check:
        same = REPORT.is_file() and REPORT.read_text(encoding="utf-8") == text
        if not same:
            print(f"{REPORT.relative_to(ROOT)} differs from what the stored results give", file=sys.stderr)
        return 0 if same else 1
    REPORT.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
