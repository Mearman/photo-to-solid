"""Write the configuration of every supervised run: `plan_runs.py DATA RUNS`.

The seed and the shapes that no run may see come from `configs/eval.json`. DATA holds the packs and the published weights, and RUNS a folder for each run beside its configuration.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

import parts

Json = dict[str, Any]
EVAL = Path(__file__).resolve().parent.parent / "configs/eval.json"
# The most tokens of a part, with its start and end.
LONGEST = 384


def shape(encoder: str, encoder_sizes: tuple[int, int, int], sizes: tuple[int, int, int]) -> Json:
    names = ("encoder_width", "encoder_depth", "encoder_heads", "width", "depth", "heads")
    return {"encoder": encoder, **dict(zip(names, (*encoder_sizes, *sizes))), "vocabulary": parts.VOCABULARY, "longest": LONGEST}


SMALL, BASE, LINES = (384, 12, 6), (768, 12, 12), (384, 8, 6)
# Each run with its network, its published base, its steps, and whether the teacher guides it.
RUNS: dict[str, tuple[Json, str | None, int, bool]] = {
    "teacher": (shape("dino", BASE, (768, 12, 12)), "dino-vitb16", 60_000, False),
    "dino-mobile": (shape("dino", SMALL, (384, 6, 6)), "dino-vits16", 40_000, True),
    "wireframe-mobile": (shape("wireframe", LINES, (384, 6, 6)), None, 40_000, True),
    "dino-desktop": (shape("dino", BASE, (768, 8, 12)), "dino-vitb16", 40_000, True),
}
# The runs of Phase 2, with their published bases.
FIELDS: dict[str, tuple[Json, str]] = {
    "field-mobile": ({**shape("dino", SMALL, (384, 8, 6)), "vocabulary": 0, "longest": 0}, "dino-vits16"),
    "field-desktop": ({**shape("dino", BASE, (768, 12, 12)), "vocabulary": 0, "longest": 0}, "dino-vitb16"),
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path, help="the folder of the packs and published weights")
    parser.add_argument("runs", type=Path, help="the folder of the runs")
    given = parser.parse_args()
    told: Json = json.loads(EVAL.read_text(encoding="utf-8"))
    given.runs.mkdir(parents=True, exist_ok=True)
    for name, (own, base, steps, guided) in RUNS.items():
        config: Json = {
            "seed": told["seeds"]["training"], "shape": own, "held_out": told["phases"]["3"]["held_out_shapes"], "data": str(given.data / "renders"),
            "rendered": ["train-*", "test-*", "deepcad-*"], "photographs": ["photographs"], "photograph_share": 0.1, "checked": ["val-*"], "checked_parts": 12,
            "batch": 64, "workers": 12, "rate": 3e-4, "steps": steps,
        }
        if base:
            config["base"] = str(given.data / base / "pytorch_model.bin")
        if guided:
            config["teacher"] = {"shape": RUNS["teacher"][0], "checkpoint": str(given.runs / "teacher/final.pt")}
        (given.runs / f"{name}.json").write_text(json.dumps(config, indent=1) + "\n", encoding="utf-8")
    second = told["phases"]["2"]
    for name, (own, base) in FIELDS.items():
        field: Json = {
            "seed": told["seeds"]["training"], "shape": own, "held_out": second["splits"]["sparse-view"]["objects"], "data": str(given.data / "fields"),
            "rendered": ["gso-*", "train-*", "test-*"], "checked": ["val-*"], "checked_solids": 12, "places": 4096, "batch": 32, "workers": 12, "rate": 2e-4, "steps": 60_000,
            "base": str(given.data / base / "pytorch_model.bin"), "teacher": str(given.data / "triposr/model.ckpt"),
        }
        (given.runs / f"{name}.json").write_text(json.dumps(field, indent=1) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
