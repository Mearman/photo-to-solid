#!/usr/bin/env python3
"""Judge the custom models of Phases 2 and 3 (`A-031`, `A-068`, `A-069`, `A-070`, `A-154` to `A-157`).

`--out FOLDER` is the suite `eval`: it fetches the stored checkpoints, evaluates every one again with `training/measure.py`, writes a result for each into `FOLDER/measured`, and prints whether each test of the suite passes. It needs a GPU and the data that `training/prepare.py` fills, in the folder that `PHOTO_TO_SOLID_TRAINING_DATA` names, and otherwise in `target/training-data`, where it prepares them itself.

`--assemble RESULTS` joins stored results into `reports/custom_models.json`: for each checkpoint it applies the gates and gives a status, which is `promoted`, `not promoted` with every gate that it missed, or `baseline`. `--check` fails where the committed report differs from what the stored results give. This is arithmetic on such files, so that it runs without a model.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import subprocess
import sys
import traceback
from pathlib import Path
from typing import Any, Callable, Mapping

ROOT = Path(__file__).resolve().parent.parent
EVAL, LIMITS = ROOT / "configs/eval.json", ROOT / "configs/limits.json"
MANIFEST, CANDIDATES, REPORT = ROOT / "manifests/deps.json", ROOT / "configs/candidates.json", ROOT / "reports/custom_models.json"
TOLERANCES, CHECKPOINTS, STORED = ROOT / "configs/parity_tolerances.json", ROOT / "target/checkpoints", ROOT / "configs/checkpoints.json"
Json = dict[str, Any]

# What each metric is called, and whether more of it is better.
METRICS: dict[str, bool] = {"surface_error": False, "closed": True, "overlap": True, "compilation": True}
ROLES = ("base", "teacher", "dataset")
# What the candidates of Phase 3 are, by the kind that a result names.
KINDS = {"dino": "DINO encoder with our token decoder", "wireframe": "Transformer over the lines of the photographs with the same token decoder"}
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
    # Only what a decoder made, or failed to make, tells of a first decode.
    if not any("compiled_first" in own for own in objects):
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


def tolerance() -> float:
    """The largest relative difference of two values of a metric that counts as none."""
    return float(read(TOLERANCES)["evaluation_metrics"]["values"]["relative_error_max"]["value"])


def differ(one: float, two: float, share: float) -> bool:
    return abs(one - two) > share * max(abs(one), abs(two))


def chosen_kind(results: dict[str, Json], config: Json, share: float) -> str:
    """The better kind of Phase 3 candidate: the one that wins the first pair, in the order of `configs/eval.json`, on which they differ beyond tolerance."""
    kinds = sorted(results)
    if len({results[kind]["held_out_digest"] for kind in kinds}) != 1:
        raise Rejected("the kinds were evaluated on different held-out manifests")
    for metric, name in config["phases"]["3"]["comparisons"]:
        values = {kind: scored(results[kind]["splits"][name]["objects"])[metric] for kind in kinds}
        best = max(kinds, key=lambda kind: values[kind] if METRICS[metric] else -values[kind])
        if all(kind == best or differ(values[kind], values[best], share) for kind in kinds):
            return best
    return kinds[0]


def compared(results: list[Json], config: Json) -> Json | None:
    """The candidates of Phase 3 side by side, by their mobile checkpoints, which every kind has."""
    kinds = {str(own["kind"]): own for own in results if own["phase"] == "3" and own["tier"] == "mobile" and own["kind"] != "baseline"}
    if not kinds:
        return None
    return {
        "held_out": next(iter(kinds.values()))["held_out_digest"], "chosen": chosen_kind(kinds, config, tolerance()),
        "kinds": {kind: {"what": KINDS.get(kind, kind), "checkpoint": own["digest"], "splits": {name: rounded(scored(split["objects"])) for name, split in own["splits"].items()}} for kind, own in sorted(kinds.items())},
    }


def dropped(results: list[Json], limits: Json) -> Json | None:
    """The share of the programs that the representation cannot hold for their operations, against `op_drop_max`, with the operations, and what else the preparation left out."""
    told = [own["training"]["conversion"] for own in results if "conversion" in own["training"]]
    if not told:
        return None
    if any(one != told[0] for one in told):
        raise Rejected("the checkpoints learnt from different conversions")
    counts = dict(told[0])
    operations, programs = counts.pop("operations"), counts["programs"]
    share, most = counts["unsupported"] / programs, limit(limits, "op_drop_max")
    return {"share": round(share, 6), "op_drop_max": most, "within": share <= most, "operations": {name: round(count / programs, 6) for name, count in operations.items()}, "counts": counts}


def losses(own: Json, parent: Json | None) -> Json | None:
    """What a mobile checkpoint loses on each metric and split against its FP16 parent (`A-156`)."""
    if parent is None:
        return None
    pairs = {name: (scored(split["objects"]), scored(parent["splits"][name]["objects"])) for name, split in own["splits"].items()}
    return {name: {metric: round(loss(metric, one[metric], two[metric]), 6) for metric in one} for name, (one, two) in pairs.items()}


def against_mobile(own: Json, results: list[Json], config: Json) -> list[Json]:
    """A larger tier beside the mobile one of its kind, on each fixed pair of metric and split."""
    mobiles = [one for one in results if one["tier"] == "mobile" and (one["phase"], one["kind"]) == (own["phase"], own["kind"])]
    found = []
    for metric, name in config["phases"][own["phase"]]["comparisons"] if mobiles else []:
        larger, smaller = (round(scored(one["splits"][name]["objects"])[metric], 6) for one in (own, mobiles[0]))
        found.append({"metric": metric, "split": name, "own": larger, "mobile": smaller})
    return found


def assembled(results: list[Json], config: Json, limits: Json, states: dict[str, Json], digests: Json) -> Json:
    """The committed report."""
    statuses = judged(results, config, limits, {phase: state["state"] for phase, state in states.items()})
    by_digest = {own["digest"]: own for own in results}
    checkpoints = {}
    for own in sorted(results, key=lambda own: str(own["digest"])):
        status, missed = statuses[own["digest"]]
        splits = {
            name: {
                "metrics": rounded(scored(split["objects"])), "phase1": rounded(scored(split["phase1"])),
                **({"before_reinforcement": rounded(scored(split["before_reinforcement"]))} if "before_reinforcement" in split else {}), **rounded(split.get("further", {})),
            }
            for name, split in own["splits"].items()
        }
        checkpoints[own["digest"]] = {
            "name": own["name"], "phase": own["phase"], "kind": own["kind"], "tier": own["tier"], "status": status, "missed": missed, "bytes": own["bytes"], "format": own["format"], "precisions": sorted({tensor["precision"] for tensor in own["tensors"] if tensor["multiplied"]}), "peak": own["peak"], "encoder": own["encoder"]["counted"],
            "configuration": own["configuration"], "splits": splits,
            **({"losses": losses(own, by_digest.get(own["lineage"]["parent"]))} if own["tier"] == "mobile" else {}), **({"against_mobile": against_mobile(own, results, config)} if own["tier"] == "desktop" else {}),
            "training": {**{run: numbers for run, numbers in own["training"].items() if run in ("distillation", "reinforcement")}, "photographs": own["training"]["photographs"], "missed": gate_training(own, limits)}, "lineage": own["lineage"],
        }
    candidates = compared(results, config)
    # Only the chosen kind of Phase 3 may serve its slot.
    serving = [own for own in results if own["phase"] != "3" or candidates is None or own["kind"] == candidates["chosen"]]
    serves = {phase: {tier: active(phase, serving, statuses, tier) for tier in ("desktop", "mobile")} for phase in config["phases"]}
    return {"schema": 1, "inputs": digests, "phases": states, "active": serves, "candidates": candidates, "conversion": dropped(results, limits), "checkpoints": checkpoints}


def rounded(metrics: Mapping[str, float | None]) -> dict[str, float | None]:
    """The numbers as the report gives them, which can then be compared with each other. One that was not found stays so."""
    return {name: None if value is None else round(value, 6) for name, value in metrics.items()}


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


def stored_results(folder: Path) -> dict[str, Json]:
    """The results among the files of a folder, by their names. A log has no digest of a checkpoint."""
    found = {path.name: read(path) for path in sorted(folder.glob("*.json"))}
    return {name: own for name, own in found.items() if "digest" in own}


def declared(entry: Json) -> Json:
    """The lineage of an entry of a manifest in the words of a result."""
    lineage = entry["lineage"]
    return {"base": lineage["bases"], "teachers": sorted(lineage["teachers"]), "datasets": sorted(lineage["datasets"])}


def joined(folder: Path, config_path: Path) -> tuple[Json, list[Json]]:
    """The report that the results in a folder give, and those results."""
    config, limits, candidates = read(config_path), read(LIMITS), read(CANDIDATES)
    entries = {str(entry["name"]): entry for entry in read(MANIFEST)["entries"]}
    found = stored_results(folder)
    if not found:
        raise Rejected(f"{folder} holds no result")
    results = list(found.values())
    states: dict[str, Json] = {}
    for phase, told in config["phases"].items():
        published = {name: len(split["objects"]) for name, split in told["splits"].items()}
        state, rejected = phase_state(phase, candidates, entries, published, limits)
        states[phase] = {"state": state, "rejected": rejected}
    digests: Json = {"eval": digest(config_path), "limits": digest(LIMITS), "results": {name: digest(folder / name) for name in found}}
    listed = [{str(entry["name"]): entry for entry in read(STORED)["entries"]}] if STORED.is_file() else []
    if listed and set(listed[0]) != {own["name"] for own in results}:
        raise Rejected(f"{folder} does not hold a result of every checkpoint in configs/checkpoints.json")
    for own in results:
        for entry in [table.get(own["name"]) for table in (*listed, entries)]:
            if faults := lineage_faults(own, declared(entry) if entry else None, digests["eval"], digests["limits"]):
                raise Rejected(f"{own['name']}: {'; '.join(faults)}")
    return assembled(results, config, limits, states, digests), results


# --- the suite eval -------------------------------------------------------------------------


class Suite:
    """The tests of the suite `eval` over the results of this run, the report that they give, and the stored results."""

    def __init__(self, report: Json, results: list[Json], stored: list[Json], config: Json, limits: Json) -> None:
        self.report, self.results, self.stored, self.config, self.limits = report, results, stored, config, limits

    def told(self, phase: str, tiers: tuple[str, ...] = ("mobile", "desktop")) -> list[tuple[Json, Json]]:
        """The candidates of a phase, each with what the report tells of it. A phase without one is a failure."""
        found = [(own, self.report["checkpoints"][own["digest"]]) for own in self.results if own["phase"] == phase and own["tier"] in tiers and own["kind"] != "baseline"]
        assert {own["tier"] for own, _ in found} == set(tiers), f"phase {phase} lacks a checkpoint"
        return found

    def decoder_emits_representation(self) -> None:
        for own in self.results:
            if own["phase"] == "3":
                for name, split in own["splits"].items():
                    first = [one for one in split["objects"] if "parsed" in one]
                    assert first and all(one["parsed"] for one in first), f"{own['name']}: an output for {name} is no representation"
                    assert all("parsed" in one for one in split["objects"] if one["output"]), f"{own['name']}: an output for {name} was not parsed"
        told = self.report["conversion"]
        assert sum(told["counts"][key] for key in ("compiled", "unsupported", "unread", "broken")) <= told["counts"]["programs"]
        assert differ(told["share"], told["counts"]["unsupported"] / told["counts"]["programs"], 1e-4) is False
        assert told["op_drop_max"] == limit(self.limits, "op_drop_max") and told["within"] == (told["share"] <= told["op_drop_max"])
        assert told["operations"], "the report names no operation"

    def phase2_gate(self) -> None:
        for own, told in self.told("2"):
            for name in split_names("2", self.config):
                split, objects = told["splits"][name], own["splits"][name]["objects"]
                for part, source in (("metrics", "objects"), ("phase1", "phase1")):
                    listed = own["splits"][name][source]
                    assert [one["object"] for one in listed] == self.config["phases"]["2"]["splits"][name]["objects"], f"{part} of {name} have other objects"
                    error = mean([one["surface_error"] if one["output"] else 1.0 for one in listed])
                    assert not differ(split[part]["surface_error"], error, 1e-4) and split[part]["closed"] == round(mean([float(one["output"] and one["closed_before_repair"]) for one in listed]), 6)
                assert split["hidden_error"] >= 0 and split["hidden_error_of_one_view"] >= 0 and len(objects) >= limit(self.limits, "split_objects_min")
                # A generator may close every object, so what an output that is missing or was closed by the repair counts is seen on altered ones.
                assert scored([one | {"output": False} for one in objects]) == {"surface_error": 1.0, "closed": 0.0}
                assert scored([one | {"closed_before_repair": False} for one in objects])["closed"] == 0.0
                # The ablation gates nothing.
                changed = json.loads(json.dumps(own))
                changed["splits"][name]["further"]["hidden_error_of_one_view"] = 0.0
                assert gate_quality(changed, self.config, self.limits) == gate_quality(own, self.config, self.limits)
                beaten = f"{name}: surface error against the Phase 1 route" not in told["missed"]
                assert beaten == (split["metrics"]["surface_error"] < split["phase1"]["surface_error"])

    def trained(self, phase: str) -> None:
        for own, told in self.told(phase):
            assert told["training"]["missed"] == [], f"{own['name']}: {told['training']['missed']}"
            numbers, least = told["training"]["distillation"], limit(self.limits, "train_gain_min")
            assert numbers["weights_before"] != numbers["weights_after"] and numbers["loss_after"] <= numbers["loss_before"] * (1 - least)
            # A run that taught nothing fails this suite.
            for change in ({"weights_after": numbers["weights_before"]}, {"loss_after": numbers["loss_before"]}):
                idle = json.loads(json.dumps(own))
                idle["training"]["distillation"] |= change
                assert gate_training(idle, self.limits), f"{list(change)[0]} makes no difference"

    def phase2_training_effect(self) -> None:
        self.trained("2")

    def phase3_gate(self) -> None:
        for own, told in self.told("3"):
            for name in split_names("3", self.config):
                split, source = told["splits"][name], own["splits"][name]
                for part, listed in (("metrics", source["objects"]), ("phase1", source["phase1"]), ("before_reinforcement", source["before_reinforcement"])):
                    assert [one["object"] for one in listed] == self.config["phases"]["3"]["splits"][name]["objects"], f"{part} of {name} have other objects"
                    first = [bool(one["output"] and one["compiled_first"]) for one in listed]
                    assert split[part]["compilation"] == round(mean([float(one) for one in first]), 6)
                    assert not differ(split[part]["overlap"], mean([one["overlap"] if good else 0.0 for one, good in zip(listed, first)]), 1e-4)
                assert split["without_grammar"] <= split["metrics"]["compilation"] <= split["after_retries"]
                assert split["exact_kernel"] is not None and split["parsed"] is not None
                assert split["blended"] == 0 or split["analytic_blends"] is not None

    def training_effect(self) -> None:
        self.trained("3")
        for own, told in self.told("3"):
            numbers = told["training"]["reinforcement"]
            assert numbers["weights_before"] != numbers["weights_after"] and numbers["reward_after"] - numbers["reward_before"] >= limit(self.limits, "reward_gain_min")
            assert numbers["reward_of_valid"] > numbers["reward_of_invalid"]
            for change in ({"weights_after": numbers["weights_before"]}, {"reward_after": numbers["reward_before"]}, {"reward_of_valid": numbers["reward_of_invalid"]}):
                idle = json.loads(json.dumps(own))
                idle["training"]["reinforcement"] |= change
                assert gate_training(idle, self.limits), f"{list(change)[0]} makes no difference"

    def candidate_comparison(self) -> None:
        told = self.report["candidates"]
        kinds = set(self.config["phases"]["3"]["candidates"].values())
        assert set(told["kinds"]) == kinds and all(told["kinds"][kind]["what"] == KINDS[kind] for kind in kinds)
        held = {own["held_out_digest"] for own, _ in self.told("3")}
        assert held == {told["held_out"]}, "the kinds were evaluated on different held-out manifests"
        share = tolerance()
        for metric, name in self.config["phases"]["3"]["comparisons"]:
            values = {kind: told["kinds"][kind]["splits"][name][metric] for kind in kinds}
            best = max(values, key=lambda kind: values[kind])
            if differ(max(values.values()), min(values.values()), share):
                assert told["chosen"] == best, f"{best} is better on {metric} of {name}"
                break
        for own, _ in self.told("3"):
            assert own["kind"] == told["chosen"] or own["digest"] not in self.report["active"]["3"].values()

    def mobile_candidates(self) -> None:
        for phase in self.config["phases"]:
            for own, told in self.told(phase, ("mobile",)):
                parent = next(one for one in self.results if one["digest"] == own["lineage"]["parent"])
                assert told["bytes"] == own["measured"]["bytes"] and told["format"] == own["measured"]["format"], f"{own['name']} is not the file that ran"
                assert own["configuration"] == parent["configuration"] == self.config["configuration"]
                assert {own["measured"]["run"], parent["measured"]["run"]} == {self.results[0]["measured"]["run"]}, "the parent was not evaluated in this run"
                for name in split_names(phase, self.config):
                    ours, theirs = (scored(one["splits"][name]["objects"]) for one in (own, parent))
                    assert told["losses"][name] == {metric: round(loss(metric, ours[metric], theirs[metric]), 6) for metric in ours}
                    for metric in ours:
                        # A loss above the bound keeps even a checkpoint without another fault from promotion.
                        far = json.loads(json.dumps(own))
                        for one in far["splits"][name]["objects"]:
                            one |= {"output": False}
                        assert f"{name}: mobile_loss_max of {metric}" in gate_mobile(far, parent, self.config, self.limits) or not theirs[metric]
                        above = told["losses"][name][metric] > limit(self.limits, "mobile_loss_max")
                        assert above == (f"{name}: mobile_loss_max of {metric}" in told["missed"]) and not (above and told["status"] == "promoted")

    def desktop_beats_mobile(self) -> None:
        for phase, config in self.config["phases"].items():
            for own, told in self.told(phase, ("desktop",)):
                assert [[one["metric"], one["split"]] for one in told["against_mobile"]] == config["comparisons"], "a metric or split is missing or pooled"
                mobile = next(one for one, _ in self.told(phase, ("mobile",)) if one["kind"] == own["kind"])
                for one in told["against_mobile"]:
                    ours, theirs = (scored(source["splits"][one["split"]]["objects"])[one["metric"]] for source in (own, mobile))
                    assert (one["own"], one["mobile"]) == (round(ours, 6), round(theirs, 6))
                    tied = one["metric"] == "compilation" and ours == theirs == 1.0
                    assert (tied or better(one["metric"], ours, theirs)) == (f"{one['split']}: {one['metric']} against the mobile tier" not in told["missed"])

    def encoder_count(self) -> None:
        for own in self.results:
            told = self.report["checkpoints"][own["digest"]]
            assert told["encoder"] == own["measured"]["encoder"] == own["encoder"]["declared"], f"{own['name']} holds another encoder than it declares"

    def repeatable(self) -> None:
        stored, share = {own["digest"]: own for own in self.stored}, tolerance()
        assert stored and set(stored) == {own["digest"] for own in self.results}, "there is no stored result of the same checkpoints"
        for own in self.results:
            before = stored[own["digest"]]
            assert all(own["lineage"][key] == before["lineage"][key] for key in ("eval", "limits")), f"{own['name']} was evaluated with other files"
            for name, split in own["splits"].items():
                for part in ("objects", "phase1", "before_reinforcement"):
                    if part in split:
                        now, then = scored(split[part]), scored(before["splits"][name][part])
                        assert now.keys() == then.keys() and not any(differ(now[metric], then[metric], share) for metric in now), f"{own['name']}: {part} of {name} give {now} and gave {then}"


TESTS = ("decoder_emits_representation", "phase2_gate", "phase2_training_effect", "phase3_gate", "training_effect", "candidate_comparison", "mobile_candidates", "desktop_beats_mobile", "encoder_count", "repeatable")


def measured(folder: Path, checkpoints: Path) -> None:
    """Evaluates every stored checkpoint into a folder."""
    def interpreter(name: str) -> str:
        return subprocess.run([sys.executable, str(ROOT / "training/environment.py"), name], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()

    data = Path(os.environ.get("PHOTO_TO_SOLID_TRAINING_DATA", ROOT / "target/training-data"))
    work, exact = ROOT / "target/eval", ROOT / "target/occt-evaluation"
    built = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release/examples"
    for package, example in (("recon-testkit", "make_solids"), ("cad-testkit", "compile_parts")):
        subprocess.run(["cargo", "build", "--locked", "--release", "-p", package, "--example", example], cwd=ROOT, check=True)
    if not (exact / "whole").exists():
        subprocess.run([str(ROOT / "scripts/native_occt.sh"), "--build", "host", str(exact)], cwd=ROOT, check=True)
        (exact / "whole").touch()
    if "PHOTO_TO_SOLID_TRAINING_DATA" not in os.environ:
        subprocess.run([interpreter("prepare"), str(ROOT / "training/prepare.py"), str(data), str(built / "compile_parts")], check=True)
    subprocess.run([interpreter("train"), str(ROOT / "training/measure.py"), str(checkpoints), str(data), str(work), str(folder), "--runner", str(built / "make_solids"), "--compiler", str(built / "compile_parts"), "--exact", str(exact)], check=True)


def suite(out: Path, config: Path, checkpoints: Path) -> int:
    if checkpoints == CHECKPOINTS:
        subprocess.run([sys.executable, str(ROOT / "scripts/fetch_checkpoints.py"), str(checkpoints)], check=True)
    folder = out / "measured"
    measured(folder, checkpoints)
    report, results = joined(folder, config)
    own = Suite(report, results, list(stored_results(checkpoints).values()), read(config), read(LIMITS))
    only, failed = os.environ.get("PHOTO_TO_SOLID_ONLY"), 0
    for name in TESTS:
        if only and only != f"eval::{name}":
            continue
        try:
            getattr(own, name)()
            print(f"test eval::{name} ... ok")
        except Exception:
            traceback.print_exc()
            print(f"test eval::{name} ... FAILED")
            failed += 1
    return 1 if failed else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=EVAL, help="the splits, metrics, and seeds (default: configs/eval.json)")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--out", type=Path, metavar="FOLDER", help="evaluate every stored checkpoint, and keep the results in FOLDER/measured")
    mode.add_argument("--assemble", type=Path, metavar="RESULTS", help="the folder of the stored results")
    parser.add_argument("--checkpoints", type=Path, default=CHECKPOINTS, help="a folder with the checkpoints, which are then not fetched")
    parser.add_argument("--check", action="store_true", help="compare with the committed report instead of writing it")
    given = parser.parse_args()
    if given.out:
        return suite(given.out, given.config, given.checkpoints)
    try:
        report, _ = joined(given.assemble, given.config)
    except Rejected as error:
        print(f"eval_custom_models.py: {error}", file=sys.stderr)
        return 1
    text = json.dumps(report, indent=2, ensure_ascii=False) + "\n"
    if given.check:
        same = REPORT.is_file() and REPORT.read_text(encoding="utf-8") == text
        if not same:
            print(f"{REPORT.relative_to(ROOT)} differs from what the stored results give", file=sys.stderr)
        return 0 if same else 1
    REPORT.parent.mkdir(exist_ok=True)
    REPORT.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
