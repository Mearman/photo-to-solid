"""Evaluate custom checkpoints: `measure.py CHECKPOINTS DATA WORK OUT --runner MAKE_SOLIDS --compiler COMPILE_PARTS [--exact LIBRARIES] [--only NAME...]`.

CHECKPOINTS holds the converted files and `RUN.log.json` for every run, DATA what `prepare.py` filled, and WORK the held-out sets and the scored objects, so that an evaluation that was stopped goes on where it was. A checkpoint is evaluated again when its files, the runner, or `configs/eval.json` have changed. OUT gets a result for each checkpoint, in the form that `scripts/eval_custom_models.py` reads.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import subprocess
import sys
from pathlib import Path
from typing import Any

import results

Json = dict[str, Any]
HERE = Path(__file__).resolve().parent
EVAL = HERE.parent / "configs/eval.json"
MIB = 1024 * 1024
# What the runner calls each model, by its phase and its tier.
MODELS = {("2", "desktop"): "generator-desktop", ("2", "mobile"): "generator-mobile", ("3", "desktop"): "decoder-desktop", ("3", "mobile"): "decoder-mobile"}


def run(script: str, *arguments: str | Path) -> None:
    subprocess.run([sys.executable, str(HERE / script), *map(str, arguments)], check=True)


def whole(peak: int) -> int:
    """A measured peak in bytes rounded up to whole MiB, since the locks and lists of the systems that the suite runs on differ by some bytes and the stored peak bounds that of each."""
    return math.ceil(peak / MIB) * MIB


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoints", type=Path, help="the folder of the converted checkpoints and the logs")
    parser.add_argument("data", type=Path, help="the folder of the data sets")
    parser.add_argument("work", type=Path, help="the folder of what is evaluated so far")
    parser.add_argument("out", type=Path, help="the folder of the results")
    parser.add_argument("--runner", required=True, help="the built example make_solids")
    parser.add_argument("--compiler", required=True, help="the built example compile_parts")
    parser.add_argument("--exact", help="the folder with the libraries of the exact kernel")
    parser.add_argument("--threads", type=int, default=4, help="how many objects are made at once (default: %(default)s)")
    parser.add_argument("--only", nargs="+", choices=sorted(results.CHECKPOINTS), default=list(results.CHECKPOINTS), help="the checkpoints, which are all unless some are named")
    parser.add_argument("--peaks", type=Path, default=None, help="a JSON object with the largest allocator peak of each mobile checkpoint, as the suite runtime measured it, which is stored rounded up to whole MiB")
    given = parser.parse_args()
    config: Json = json.loads(EVAL.read_text(encoding="utf-8"))
    base = hashlib.sha256(Path(given.runner).read_bytes() + EVAL.read_bytes()).hexdigest()
    phases = {results.CHECKPOINTS[name].phase for name in given.only}
    sets = {phase: given.work / f"held-out-{phase}" for phase in sorted(phases)}
    for phase, folder in sets.items():
        if not (folder / "objects.json").exists():
            run("held_out.py", phase, given.data, folder, *(["--compiler", given.compiler] if phase == "3" else []))

    def scored(model: str, name: str, weights: list[Path], phase: str, *extra: str) -> None:
        key = hashlib.sha256((base + results.identity(weights)).encode()).hexdigest()[:16]
        for split in config["phases"][phase]["splits"]:
            held = given.work / "scored" / key / f"{name}.{split}.jsonl"
            run("evaluate.py", given.runner, model, held, "--set", sets[phase], "--split", split, "--threads", str(given.threads), *extra, "--weights", *weights)
            shown = given.work / "evals" / held.name
            shown.parent.mkdir(exist_ok=True)
            shown.write_bytes(held.read_bytes())

    generating = [given.data / "triposr-runtime" / f"triposr-{part}-int8.p2sw" for part in ("triplane", "decoder")]
    for phase in sorted(phases):
        scored("phase1", "phase1", generating, phase)
    # A checkpoint is compared with the one before reinforcement learning, which is therefore evaluated first.
    order = sorted({*given.only, *(before for name in given.only if (before := results.CHECKPOINTS[name].before))}, key=lambda name: results.CHECKPOINTS[name].before is not None)
    for name in order:
        own = results.CHECKPOINTS[name]
        model = MODELS[own.phase, "desktop" if own.taught.endswith("-desktop") else "mobile"]
        weights = results.files(name, given.checkpoints)
        scored(model, name, weights, own.phase, *(["--exact", given.exact] if given.exact and own.phase == "3" else []))
        if own.phase == "2":
            scored(model, f"{name}.one-view", weights, own.phase, "--one-view")
    peaks: dict[str, int] = json.loads(given.peaks.read_text(encoding="utf-8")) if given.peaks else {}
    given.out.mkdir(parents=True, exist_ok=True)
    for name in given.only:
        found = results.result(name, given.checkpoints, given.work / "evals", given.data, peaks.get(name) and whole(peaks[name]), base)
        (given.out / f"{name}.json").write_text(json.dumps(found, indent=1) + "\n", encoding="utf-8")
        print(name, found["digest"], flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
