"""Join what is known of a custom checkpoint into the result that `scripts/eval_custom_models.py` reads.

The scored objects are the lines of `evaluate.py`: `MODEL.SPLIT.jsonl` for each checkpoint and for `phase1`, and `MODEL.one-view.SPLIT.jsonl` for a generator that saw the primary view alone. Everything a result states of a file is read from that file, and everything it states of a run from the run's own log.
"""

from __future__ import annotations

import collections
import dataclasses
import fnmatch
import hashlib
import json
import struct
from pathlib import Path
from typing import Any

import packs

Json = dict[str, Any]
EVAL = Path(__file__).resolve().parent.parent / "configs/eval.json"


@dataclasses.dataclass(frozen=True)
class Checkpoint:
    phase: str
    # `field`, or the kind of a Phase 3 candidate, or `baseline` for one as it was before reinforcement learning.
    kind: str
    tier: str
    precision: str
    # The run that taught it, the run that rewarded it, and the FP16 checkpoint that it was quantised from.
    taught: str
    rewarded: str | None = None
    parent: str | None = None
    # The same network before reinforcement learning, at the same precision.
    before: str | None = None


def table() -> dict[str, Checkpoint]:
    """Every checkpoint that is stored, by its name."""
    found = {
        "field-mobile-int4": Checkpoint("2", "field", "mobile", "int4", "field-mobile", parent="field-mobile-fp16"),
        "field-mobile-fp16": Checkpoint("2", "field", "parent", "fp16", "field-mobile"),
        "field-desktop-fp16": Checkpoint("2", "field", "desktop", "fp16", "field-desktop"),
    }
    for kind in ("dino", "wireframe"):
        run = f"{kind}-mobile"
        for precision in ("fp16", "int4"):
            found[f"{run}-{precision}"] = Checkpoint("3", "baseline", "mobile" if precision == "int4" else "parent", precision, run, parent=f"{run}-fp16" if precision == "int4" else None)
            found[f"{run}-rl-{precision}"] = Checkpoint("3", kind, "mobile" if precision == "int4" else "parent", precision, run, f"{run}-rl", f"{run}-rl-fp16" if precision == "int4" else None, f"{run}-{precision}")
    found["dino-desktop-fp16"] = Checkpoint("3", "baseline", "desktop", "fp16", "dino-desktop")
    found["dino-desktop-rl-fp16"] = Checkpoint("3", "dino", "desktop", "fp16", "dino-desktop", "dino-desktop-rl", before="dino-desktop-fp16")
    return found


CHECKPOINTS = table()
# The folder of the packs of each phase.
PACKED = {"2": "fields", "3": "renders"}
# The files of a checkpoint in the order in which its component loads them.
PARTS = {"2": ("eye", "painter", "field"), "3": ("eye", "step")}
# The packs of each data set, by the start of their names.
PACKS = {"gso-*": "google-scanned-objects", "deepcad-*": "deepcad", "photographs.*": "openrealcad", "train-*": "zero-to-cad-100k", "test-*": "zero-to-cad-100k", "val-*": "zero-to-cad-100k"}


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def files(name: str, folder: Path) -> list[Path]:
    own = CHECKPOINTS[name]
    stem = name.removesuffix(f"-{own.precision}")
    return [folder / f"{stem}-{part}-{own.precision}.p2sw" for part in PARTS[own.phase]]


def identity(paths: list[Path]) -> str:
    """The digest of a checkpoint of several files: that of their names and digests."""
    return identity_of([(path.name, digest(path)) for path in paths])


def identity_of(named: list[tuple[str, str]]) -> str:
    """The digest of a checkpoint by the names and digests of its files, in the order in which they are loaded."""
    return hashlib.sha256("".join(f"{name} {own}\n" for name, own in named).encode()).hexdigest()


def opened(path: Path) -> tuple[str, list[Json], int]:
    """The format of a converted file, its tensors with whether a product or convolution reads each, and how many numbers it holds."""
    content = path.read_bytes()
    listed: list[Json] = json.loads(content[12 : 12 + struct.unpack("<I", content[8:12])[0]])
    multiplied: set[str] = set()
    tensors = []
    for own in listed:
        if own["name"] == "graph" or own["name"].startswith("graph-"):
            steps = json.loads(content[own["offset"] : own["offset"] + 4 * own["columns"]])["steps"]
            multiplied |= {step["tensor"] for step in steps if step["op"] in ("matmul", "convolution")}
        else:
            tensors.append(own)
    told = [{"name": f"{path.stem}/{own['name']}", "precision": own["precision"], "multiplied": own["name"] in multiplied} for own in tensors]
    return content[:4].decode("ascii"), told, sum(own["rows"] * own["columns"] for own in tensors)


def lines(path: Path) -> list[Json]:
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]


def tally(reports: list[Path]) -> Json:
    """The counts of the reports of `check_programs.py` over all programs, and those of the operations for which programs were dropped."""
    counts: collections.Counter[str] = collections.Counter()
    operations: collections.Counter[str] = collections.Counter()
    for path in reports:
        told = json.loads(path.read_text(encoding="utf-8"))
        for reason, count in told.pop("reasons").items():
            kind, _, operation = reason.partition(": ")
            if kind == "unsupported":
                operations[operation] += count
        counts.update(told)
    return {**counts, "operations": dict(operations.most_common())}


def seen(run: str, folder: Path, data: Path, phase: str) -> Json:
    """The names and shapes of the objects that a run took from the packs that it opened, how many were photographed, and what the conversion of programs kept. It is read once from the packs and kept beside the log, since it is published with that one and the packs are not. A pack that has changed since the run says nothing about it."""
    kept, log = folder / f"{run}.data.json", folder / f"{run}.log.json"
    if kept.exists():
        held: Json = json.loads(kept.read_text(encoding="utf-8"))
        if held["log"] != digest(log):
            raise SystemExit(f"{kept.name} belongs to another run")
        return held
    names: set[str] = set()
    photographed = 0
    run_log = json.loads(log.read_text(encoding="utf-8"))
    barred = set(run_log["config"]["held_out"])
    for name, told in run_log["opened"].items():
        if not name.endswith(".json"):
            continue
        content = (data / PACKED[phase] / name).read_bytes()
        if hashlib.sha256(content).hexdigest() != told:
            raise SystemExit(f"{name} is not the pack that the run opened")
        rows = packs.allowed(json.loads(content), barred)
        names |= {name for row in rows for name in packs.names(row)}
        photographed += len(rows) if name.startswith("photographs") else 0
    held = {"log": digest(log), "objects": sorted(names), "photographs": photographed}
    if phase == "3":
        held["conversion"] = tally([path for path in sorted((data / "parts").glob("*.report")) if not path.name.startswith("deepcad-")])
    kept.write_text(json.dumps(held) + "\n", encoding="utf-8")
    return held


def logs_of(name: str, folder: Path) -> dict[str, Json]:
    """The logs of the runs behind a checkpoint, by their names."""
    own = CHECKPOINTS[name]
    return {run: json.loads((folder / f"{run}.log.json").read_text(encoding="utf-8")) for run in (own.taught, own.rewarded) if run}


def lineage(name: str, logs: dict[str, Json], folder: Path) -> tuple[Json, Json]:
    """The lineage manifest of a checkpoint, and what the logs of its runs say of the same."""
    own = CHECKPOINTS[name]
    taught, rewarded = logs[own.taught], logs[own.rewarded] if own.rewarded else None
    config = taught["config"]
    weights = {Path(path).name: source for _, source, path in weights_of(own, config)}
    held: dict[str, list[str]] = {}
    for log in (taught, rewarded):
        for file in (log or {"opened": {}})["opened"]:
            # The network that a run rewards is the result of the run before it, as their weights show.
            if log is rewarded and file == "final.pt":
                continue
            source = weights.get(file) or next((source for pattern, source in PACKS.items() if fnmatch.fnmatch(file, pattern)), None)
            if source is not None:
                held.setdefault(source, []).append(file)
    told_sets = sorted({source for source in held if source in PACKS.values()})
    teachers = sorted(source for source in held if source in {source for key, source, _ in weights_of(own, config) if key == "teacher"})
    bases: Json | list[str] = [source for key, source, _ in weights_of(own, config) if key == "base"] or {"none": "It starts from random numbers."}
    if rewarded and rewarded["judged_by"] != taught["judged_by"]:
        raise SystemExit(f"the runs of {name} started with different files")
    if rewarded and rewarded["weights_before"] != taught["weights_after"]:
        raise SystemExit(f"{own.rewarded} did not start from {own.taught}")
    manifest = {
        "base": bases, "teachers": teachers, "datasets": told_sets, "parent": identity(files(own.parent, folder)) if own.parent else "none",
        "distillation": f"{own.taught}@{digest(folder / f'{own.taught}.log.json')}", "reinforcement": f"{own.rewarded}@{digest(folder / f'{own.rewarded}.log.json')}" if own.rewarded else "none",
        **taught["judged_by"], "files": {source: sorted(set(names)) for source, names in sorted(held.items())},
    }
    names = sorted({file for log in (taught, rewarded) if log for file in log["opened"] if not (log is rewarded and file == "final.pt")})
    return manifest, {"base": bases, "teachers": teachers, "datasets": told_sets, "opened": names}


def weights_of(own: Checkpoint, config: Json) -> list[tuple[str, str, str]]:
    """The published weights that a supervised run loads: their part in it, their name in the manifest, and their file."""
    found = []
    if config.get("base"):
        found.append(("base", Path(config["base"]).parent.name, config["base"]))
    teacher = config.get("teacher")
    if teacher:
        found.append(("teacher", "triposr-upstream", teacher) if own.phase == "2" else ("teacher", "photo-to-solid-cad-teacher", teacher["checkpoint"]))
    return found


def total(value: Any) -> float:
    """The held-out loss or reward of a run, which is the first where it tells two numbers."""
    return float(value[0] if isinstance(value, list) else value)


def training(name: str, logs: dict[str, Json], folder: Path, data: Path, log: Json) -> Json:
    own = CHECKPOINTS[name]
    taught, read = logs[own.taught], [seen(run, folder, data, own.phase) for run in logs]
    found: Json = {
        "objects": sorted({one for part in read for one in part["objects"]}), "photographs": max(part["photographs"] for part in read), "log": log,
        "distillation": {**{key: taught[key] for key in ("weights_before", "weights_after")}, "loss_before": total(taught["before"]), "loss_after": total(taught["after"])},
        **({"conversion": read[0]["conversion"]} if own.phase == "3" else {}),
    }
    if own.rewarded:
        run = logs[own.rewarded]
        found["reinforcement"] = {**{key: run[key] for key in ("weights_before", "weights_after")}, "reward_before": total(run["before"]), "reward_after": total(run["after"]), "reward_of_valid": run["separation"]["valid"], "reward_of_invalid": run["separation"]["invalid"]}
    return found


def share(parts: list[bool]) -> float | None:
    """The share of successes, or nothing of an empty list."""
    return sum(parts) / len(parts) if parts else None


def further(own: Checkpoint, name: str, split: str, evals: Path, objects: list[Json]) -> Json:
    """What the report tells of a split besides the gates."""
    if own.phase == "3":
        blended = [one for one in objects if one.get("blended")]
        return {
            # A decode that needed no mask is the one that the network gives without the grammar, and any other tells no valid part there.
            "without_grammar": share([bool(one.get("unmasked") and one["compiled_first"]) for one in objects]), "after_retries": share([bool(one["output"] and one["compiled_retried"]) for one in objects]),
            "exact_kernel": share([bool(one.get("exact")) for one in objects]), "analytic_blends": share([bool(one["exact"]) for one in blended]), "blended": len(blended), "parsed": share([one["parsed"] for one in objects if "parsed" in one]),
        }
    path = evals / f"{name}.one-view.{split}.jsonl"

    def hidden(listed: list[Json]) -> float | None:
        return sum(one["hidden_error"] if one["output"] else 1.0 for one in listed) / len(listed)

    return {"hidden_error": hidden(objects), **({"hidden_error_of_one_view": hidden(lines(path))} if path.exists() else {})}


def result(name: str, folder: Path, evals: Path, data: Path, peak: int | None, run: str) -> Json:
    """What is known of a checkpoint: `folder` holds its files and the logs of its runs, `evals` the scored objects, and `data` the folder of the data sets. `run` names the evaluation, which is the same for every checkpoint of one."""
    own = CHECKPOINTS[name]
    config: Json = json.loads(EVAL.read_text(encoding="utf-8"))
    logs = logs_of(name, folder)
    paths = files(name, folder)
    read = [opened(path) for path in paths]
    splits: Json = {}
    for split in config["phases"][own.phase]["splits"]:
        objects = lines(evals / f"{name}.{split}.jsonl")
        splits[split] = {"objects": objects, "phase1": lines(evals / f"phase1.{split}.jsonl"), "further": further(own, name, split, evals, objects)}
        if own.before:
            splits[split]["before_reinforcement"] = lines(evals / f"{own.before}.{split}.jsonl")
    manifest, log = lineage(name, logs, folder)
    formats = {form for form, _, _ in read}
    return {
        "digest": identity(paths), "name": name, "phase": own.phase, "kind": own.kind, "tier": own.tier, "format": "/".join(sorted(formats)), "bytes": sum(path.stat().st_size for path in paths), "peak": peak,
        "files": {path.name: digest(path) for path in paths}, "tensors": [tensor for _, tensors, _ in read for tensor in tensors],
        # The eye is the first file and holds the whole encoder.
        "encoder": {"declared": json.loads((folder / f"{name}.lineage.json").read_text(encoding="utf-8"))["encoder"], "counted": read[0][2]},
        "configuration": config["configuration"], "splits": splits, "held_out_digest": hashlib.sha256(json.dumps(config["phases"][own.phase]["splits"], sort_keys=True).encode()).hexdigest(),
        "measured": {"run": run, "bytes": sum(path.stat().st_size for path in paths), "format": "/".join(sorted(formats)), "encoder": read[0][2]},
        "lineage": manifest, "training": training(name, logs, folder, data, log),
    }
