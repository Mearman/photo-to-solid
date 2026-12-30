"""Make and score the solids of one model for one split: `evaluate.py RUNNER MODEL OUT --set FOLDER --split NAME [--weights FILE...]`.

RUNNER is the built example `make_solids`, which runs the third and the fourth stage of the application, and MODEL what it calls a model. FOLDER is what `held_out.py` set out. OUT gets one line for each object, in the form that `scripts/eval_custom_models.py` reads, and an evaluation that was stopped goes on after the objects that it already holds.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import multiprocessing
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

import numpy as np

import scoring
import shapes

Json = dict[str, Any]
EVAL = Path(__file__).resolve().parent.parent / "configs/eval.json"
# The objects of one round, after which the results are stored.
ROUND = 12


def largest(photos: list[Json]) -> int:
    """The view that `A-066` takes as the primary one: that with the largest outline, as every outline here is clear of the image's border."""
    shares = [np.mean(np.fromfile(photo["file"], np.uint8).reshape(-1, 4)[:, 3] > 0) for photo in photos]
    return int(np.argmax(shares))


def judged(answer: Json, solid: str, told: Json, search: Json, camera: Json | None) -> Json:
    """The line of one object."""
    found: Json = {"object": told["object"], **{key: told[key] for key in ("shape", "kind") if key in told}, "output": answer["solid"]}
    organic = "kind" not in told
    # What the first decode of a decoder told, which a part that no attempt compiled has too.
    first = {key: answer[key] for key in ("parsed", "unmasked", "blended", "exact") if answer.get(key) is not None}
    if not answer["solid"]:
        # A decoder's part that no attempt compiled has no solid either.
        return {**found, "attempts": answer["attempts"], "reason": answer["reason"], **({} if organic else {"compiled_first": False, "compiled_retried": False, **first})}
    own, reference = shapes.load(Path(solid)), shapes.load(Path(told["reference"]))
    if not organic:
        return {**found, "attempts": answer["attempts"], "compiled_first": answer["first"], "compiled_retried": True, **first, "overlap": scoring.overlap(own, reference, search)}
    found |= {"closed_before_repair": answer["closed"], "surface_error": scoring.surface_error(own, reference, search)}
    if camera is not None:
        pose = camera["pose"]
        found["hidden_error"] = scoring.hidden_error(own, reference, search, (np.array(pose["rotation"]), np.array(pose["translation"]), camera["focal"]), camera["size"][0])
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runner", help="the built example make_solids")
    parser.add_argument("model", help="phase1, or the size and kind of a custom model")
    parser.add_argument("out", type=Path, help="the file of lines to write or go on with")
    parser.add_argument("--set", type=Path, required=True, dest="folder", help="the folder that held_out.py filled")
    parser.add_argument("--split", required=True, help="a split of configs/eval.json")
    parser.add_argument("--weights", nargs="*", default=[], help="the files of the model, in the order in which its component loads them")
    parser.add_argument("--exact", help="the folder with the libraries of the exact kernel, for whether it makes the first decodes")
    parser.add_argument("--one-view", action="store_true", help="give a custom model the primary view alone, for the ablation of the further ones")
    parser.add_argument("--threads", type=int, default=4, help="how many objects are made at once (default: %(default)s)")
    given = parser.parse_args()
    told: Json = json.loads(EVAL.read_text(encoding="utf-8"))
    listed: list[Json] = json.loads((given.folder / "objects.json").read_text(encoding="utf-8"))[given.split]

    def jobs(who: str) -> list[Json]:
        return [json.loads(line) for line in (given.folder / f"{given.split}.{who}.jsonl").read_text(encoding="utf-8").splitlines()]

    mine, posed = jobs("phase1" if given.model == "phase1" else "custom"), jobs("phase1")
    held = [json.loads(line) for line in given.out.read_text(encoding="utf-8").splitlines()] if given.out.exists() else []
    if [one["object"] for one in held] != [one["object"] for one in listed[: len(held)]]:
        raise SystemExit(f"{given.out} holds the results of another split")
    given.out.parent.mkdir(parents=True, exist_ok=True)
    command = [given.runner, *(["--exact", given.exact] if given.exact else []), given.model, told["configuration"]["backend"], str(given.threads)]
    with concurrent.futures.ProcessPoolExecutor(given.threads, mp_context=multiprocessing.get_context("spawn")) as pool, given.out.open("a", encoding="utf-8") as out:
        for start in range(len(held), len(listed), ROUND):
            cameras: list[Json | None] = []
            lines = mine[start : start + ROUND]
            for job, known in zip(lines, posed[start : start + ROUND]):
                primary = largest(known["photos"]) if job["kind"] == "organic" else None
                cameras.append(None if primary is None else known["photos"][primary])
                if given.one_view and primary is not None:
                    job["photos"] = [job["photos"][primary]]
            with tempfile.TemporaryDirectory() as folder:
                ended = subprocess.run([*command, folder, *given.weights], input="".join(json.dumps(line) + "\n" for line in lines), stdout=subprocess.PIPE, text=True, check=True)
                answers = sorted((json.loads(line) for line in ended.stdout.splitlines()), key=lambda answer: int(answer["line"]))
                work = [pool.submit(judged, answer, f"{folder}/{at}.stl", listed[start + at], told["search"], cameras[at]) for at, answer in enumerate(answers)]
                out.write("".join(json.dumps(one.result()) + "\n" for one in work))
                out.flush()
            print(start + len(lines), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
