"""Render the solids of converted parts: `render_parts.py COMPILER OUT PARTS...`.

Each part is seen from `CAMERAS` places around it, and each image holds the normals of what is seen, from which training makes photographs under chance lights and colours. The images are framed as a photograph is cut out around its mask.
"""

from __future__ import annotations

import argparse
import json
import sys
import tempfile
import zlib
from pathlib import Path
from typing import Any

import numpy as np

import check_programs
import frames
import parts
import shapes
import turning
from packs import Writer
from photographs import framed

Array = np.ndarray[Any, Any]
CAMERAS, SIDE = 8, 256


def cameras(random: np.random.Generator) -> tuple[Array, Array]:
    """Rotations and distances: two rounds of four a quarter apart, with chance heights, and a chance side up."""
    turns = []
    for _ in range(CAMERAS // 4):
        up = frames.FRAMES[random.integers(24)]
        azimuth = random.uniform(0, 2 * np.pi) + np.arange(4) * np.pi / 2 + random.normal(0, 0.25, 4)
        height = np.clip(random.uniform(0.2, 1.25) + random.normal(0, 0.12, 4), 0.05, 1.5)
        turns.append(shapes.looking(azimuth, height, random.normal(0, 0.06, 4)) @ up)
    return np.concatenate(turns), np.repeat(random.uniform(3.2, 9.0, CAMERAS // 4), 4)


def seen(places: Array, faces: Array, random: np.random.Generator) -> tuple[list[bytes], Array, Array, Array]:
    """The images as compressed bytes, and the rotation, move, and focal length of each camera."""
    turns, away = cameras(random)
    mesh = shapes.mesh(places, faces)
    corners = np.unique(places.round(3), axis=0)
    framing = [framed(corners, turn[None], float(own), SIDE) for turn, own in zip(turns, away)]
    moves, focals = np.concatenate([own[0] for own in framing]), np.concatenate([own[1] for own in framing])
    normals, _ = shapes.look(mesh, turns, moves, focals, SIDE)
    images = []
    for own in normals:
        coded = np.where(np.abs(own).sum(-1, keepdims=True) > 0, np.rint(own * 127 + 128), 0).astype(np.uint8)
        images.append(zlib.compress(coded.tobytes(), 6))
    return images, turns, moves, focals


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", help="the built example compile_parts")
    parser.add_argument("out", type=Path, help="the name of the pack, without an ending")
    parser.add_argument("files", metavar="parts", type=Path, nargs="+", help="a file of kept parts")
    given = parser.parse_args()
    compiler, out = given.compiler, given.out
    rows = [json.loads(line) for path in given.files for line in path.read_text(encoding="utf-8").splitlines()]
    random = np.random.default_rng(zlib.crc32(out.name.encode()))
    target = Writer(out)
    with tempfile.TemporaryDirectory() as folder:
        answers = check_programs.compiled([compiler, folder], [{"given": {"tokens": row["tokens"]}} for row in rows])
        for at, (row, answer) in enumerate(zip(rows, answers)):
            if not answer["valid"]:
                continue
            try:
                key = turning.key(row["tokens"])
            except parts.Unsuited:
                continue
            images, turns, moves, focals = seen(*shapes.load(Path(folder, f"{at}.stl")), random)
            told = {"uuid": row["uuid"], "key": key, "tokens": row["tokens"], "volume": answer["volume"], "turns": turns.tolist(), "moves": moves.tolist(), "focals": focals.tolist()}
            target.add(told, {f"image-{view}": image for view, image in enumerate(images)})
    target.close()
    print(json.dumps({"parts": len(target.rows)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
