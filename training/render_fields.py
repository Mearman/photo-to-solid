"""Prepare solids for the field generator: `render_fields.py OUT SOURCE... [--compiler COMPILER]`.

A source is a tar archive of Google Scanned Objects, or a file of kept parts, which needs the compiler. Each solid is centred and scaled so that its longest side runs from -1 to 1, seen as `render_parts.py` does, and stored with places near its surface and all around it, each marked as inside or outside.
"""

from __future__ import annotations

import argparse
import json
import sys
import tarfile
import tempfile
import zlib
from pathlib import Path
from typing import Any, Iterator

import numpy as np

import check_programs
import shapes
from packs import AROUND, NEAR, Writer
from render_parts import seen

Array = np.ndarray[Any, Any]
# The share of edges that may lack their second face. Beyond it no place is surely inside.
OPEN_MAX = 0.002


def read_obj(text: str) -> tuple[Array, Array]:
    """The corners and triangles of a scan, with equal corners joined."""
    return read_painted(text)[:2]


def read_painted(text: str) -> tuple[Array, Array, Array]:
    """The corners and triangles of a scan, with equal corners joined, and for the corners of each triangle their places on its texture."""
    places, spots, faces, painted = [], [], [], []
    for line in text.splitlines():
        if line.startswith("v "):
            places.append(line.split()[1:4])
        elif line.startswith("vt "):
            spots.append(line.split()[1:3])
        elif line.startswith("f "):
            corners = [[int(own) - 1 for own in one.split("/")[:2]] for one in line.split()[1:]]
            for at in range(1, len(corners) - 1):
                three = (corners[0], corners[at], corners[at + 1])
                faces.append([own[0] for own in three])
                painted.append([own[1] for own in three])
    own, index = np.unique(np.array(places, float).round(7), axis=0, return_inverse=True)
    found = index.reshape(-1)[np.array(faces)]
    kept = (found[:, 0] != found[:, 1]) & (found[:, 1] != found[:, 2]) & (found[:, 2] != found[:, 0])
    return own, found[kept], np.array(spots, float)[np.array(painted)[kept]]


def open_share(faces: Array) -> float:
    edges = np.sort(np.concatenate([faces[:, [0, 1]], faces[:, [1, 2]], faces[:, [2, 0]]]), 1)
    return float((np.unique(edges, axis=0, return_counts=True)[1] != 2).mean())


def solids(sources: list[Path], compiler: str | None) -> Iterator[tuple[str, Array, Array]]:
    for source in sources:
        if source.suffix == ".tar":
            with tarfile.open(source) as archive:
                for member in archive:
                    if member.name.endswith(".obj"):
                        content = archive.extractfile(member)
                        assert content is not None
                        yield (Path(member.name).stem, *read_obj(content.read().decode("utf-8", "replace")))
            continue
        if compiler is None:
            raise SystemExit(f"{source} holds parts, so --compiler is needed")
        rows = [json.loads(line) for line in source.read_text(encoding="utf-8").splitlines()]
        with tempfile.TemporaryDirectory() as folder:
            answers = check_programs.compiled([compiler, folder], [{"given": {"tokens": row["tokens"]}} for row in rows])
            for at, (row, answer) in enumerate(zip(rows, answers)):
                if answer["valid"]:
                    yield (str(row["uuid"]), *shapes.load(Path(folder, f"{at}.stl")))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="the name of the pack, without an ending")
    parser.add_argument("sources", metavar="source", type=Path, nargs="+", help="a tar archive of scans, or a file of kept parts")
    parser.add_argument("--compiler", help="the built example compile_parts")
    given = parser.parse_args()
    random = np.random.default_rng(zlib.crc32(given.out.name.encode()))
    target = Writer(given.out)
    for name, places, faces in solids(given.sources, given.compiler):
        if open_share(faces) > OPEN_MAX:
            continue
        low, high = places.min(0), places.max(0)
        places = ((places - (low + high) / 2) / ((high - low).max() / 2)).astype(np.float32)
        images, turns, moves, focals = seen(places, faces, random)
        near = shapes.sampled(places, faces, NEAR, random)
        near += random.normal(0, 1, near.shape) * np.where(random.random((NEAR, 1)) < 0.5, 0.015, 0.06)
        points = np.concatenate([near, random.uniform(-1.6, 1.6, (AROUND, 3))]).astype(np.float16)
        inside = shapes.distances(shapes.mesh(places, faces, winding=True), points.astype(np.float32), signed=True)[0] < 0
        told = {"uuid": name, "turns": turns.tolist(), "moves": moves.tolist(), "focals": focals.tolist()}
        contents = {f"image-{view}": image for view, image in enumerate(images)}
        target.add(told, {**contents, "points": points.tobytes(), "inside": np.packbits(inside).tobytes()})
    target.close()
    print(json.dumps({"solids": len(target.rows)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
