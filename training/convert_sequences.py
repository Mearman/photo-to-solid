"""Convert the command sequences of DeepCAD into the representation of `A-010`: `convert_sequences.py OUT ARCHIVE [LIST]`.

ARCHIVE is the published `cad_json.tar.gz`. With LIST, a JSON list of identifiers, only those are converted, and otherwise all. The lines of OUT have the form that `convert_programs.py` writes, without a volume, since the set holds no solids: `check_programs.py` holds the extents against the published bounding box instead.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import json
import math
import os
import sys
import tarfile
from dataclasses import replace
from pathlib import Path as File
from typing import Any, Callable, Iterable

import parts
from parts import Circle, Extrusion, Feature, Loop, Path, Point, add

Json = dict[str, Any]
BOOLEANS = {"NewBodyFeatureOperation": "union", "JoinFeatureOperation": "union", "CutFeatureOperation": "difference", "IntersectFeatureOperation": "intersection"}
# How closely the ends of neighbouring curves meet, in metres.
REACH = 1e-7


def point(own: Json) -> Point:
    return (float(own["x"]), float(own["y"]), float(own["z"]))


def middle(curve: Json) -> Point:
    """The place half way along an arc, whose angle runs from the reference to the left in the sketch, whatever its normal says."""
    centre, side = point(curve["center_point"]), point(curve["reference_vector"])
    angle, radius = (float(curve["start_angle"]) + float(curve["end_angle"])) / 2, float(curve["radius"])
    cosine, sine = math.cos(angle) * radius, math.sin(angle) * radius
    return add(centre, (cosine * side[0] - sine * side[1], sine * side[0] + cosine * side[1], 0.0))


def loop_of(curves: list[Json], place: Callable[[Point], Point]) -> Loop:
    if len(curves) == 1 and curves[0]["type"] == "Circle3D":
        return Circle(place(point(curves[0]["center_point"])), float(curves[0]["radius"]))
    spans: list[tuple[Point, tuple[Point, ...], Point]] = []
    for curve in curves:
        if curve["type"] not in ("Line3D", "Arc3D"):
            raise parts.Unsuited("curve " + curve["type"])
        inner = (middle(curve),) if curve["type"] == "Arc3D" else ()
        spans.append((point(curve["start_point"]), inner, point(curve["end_point"])))
    start, first, end = spans.pop(0)
    found: list[tuple[Point, ...]] = [(*first, end)]
    while spans:
        for at, (one, inner, two) in enumerate(spans):
            if math.dist(one, end) < REACH or math.dist(two, end) < REACH:
                end = two if math.dist(one, end) < REACH else one
                found.append((*inner, end))
                spans.pop(at)
                break
        else:
            raise parts.Unsuited("open wire")
    if math.dist(start, end) >= REACH:
        raise parts.Unsuited("open wire")
    found[-1] = (*found[-1][:-1], start)
    return Path(place(start), tuple(tuple(place(own) for own in curve) for curve in found))


def features_of(sequence: Json) -> tuple[Feature, ...]:
    entities = sequence["entities"]
    made: list[Feature] = []
    for step in sequence["sequence"]:
        own = entities[step["entity"]]
        if own["type"] != "ExtrudeFeature":
            continue
        for named in own["profiles"]:
            sketch = entities[named["sketch"]]
            frame = {name: point(value) for name, value in sketch["transform"].items()}

            def place(at: Point) -> Point:
                return add(add(add(frame["origin"], frame["x_axis"], at[0]), frame["y_axis"], at[1]), frame["z_axis"], at[2])

            loops = sorted(sketch["profiles"][named["profile"]]["loops"], key=lambda loop: not loop["is_outer"])
            one = float(own["extent_one"]["distance"]["value"])
            two = {"SymmetricFeatureExtentType": one, "OneSideFeatureExtentType": 0.0}.get(own["extent_type"])
            two = float(own["extent_two"]["distance"]["value"]) if two is None else two
            if any(float(own[side]["taper_angle"]["value"]) for side in ("extent_one", "extent_two") if "taper_angle" in own[side]):
                raise parts.Unsuited("taper")
            way, low, high = frame["z_axis"], min(-two, one), max(-two, one)
            prism = Extrusion(BOOLEANS[own["operation"]], tuple(loop_of(loop["profile_curves"], place) for loop in loops), way, high - low)
            made.append(parts.moved(prism, lambda at: add(at, way, low)))
    if made and isinstance(made[0], Extrusion):
        made[0] = replace(made[0], boolean="union")
    return tuple(made)


def converted(given: tuple[str, bytes]) -> Json:
    name, text = given
    try:
        sequence = json.loads(text)
        box = sequence["properties"]["bounding_box"]
        low, high = point(box["min_point"]), point(box["max_point"])
        size = max(two - one for one, two in zip(low, high)) / 2
        features = parts.fitted(features_of(sequence), low, high)
        own: Json = {"uuid": name, "extent": [(two - one) / size for one, two in zip(low, high)], "part": parts.representation(features)}
        try:
            own["tokens"] = [parts.feature_tokens(feature) for feature in features]
        except parts.Unsuited as reason:
            own["unsuited"] = str(reason)
        return own
    except (parts.Unsuited, KeyError, ZeroDivisionError, AssertionError) as error:
        return {"uuid": name, "broken": f"{type(error).__name__}: {error}"[:200]}


def members(archive: str, wanted: set[str] | None) -> Iterable[tuple[str, bytes]]:
    with tarfile.open(archive) as source:
        for member in source:
            name = File(member.name).stem
            if member.isfile() and (wanted is None or name in wanted):
                content = source.extractfile(member)
                assert content is not None
                yield name, content.read()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=File, help="the converted parts, one JSON object on each line")
    parser.add_argument("archive", help="the published cad_json.tar.gz")
    parser.add_argument("list", type=File, nargs="?", help="a JSON list of the identifiers to convert")
    given = parser.parse_args()
    out, archive = given.out, given.archive
    wanted = set(json.loads(given.list.read_text(encoding="utf-8"))) if given.list else None
    count: collections.Counter[str] = collections.Counter()
    with concurrent.futures.ProcessPoolExecutor(len(os.sched_getaffinity(0))) as pool, out.open("w", encoding="utf-8") as target:
        for own in pool.map(converted, members(archive, wanted), chunksize=64):
            count[next((kind for kind in ("broken", "unsuited") if kind in own), "kept")] += 1
            target.write(json.dumps(own) + "\n")
    print(json.dumps(count))
    return 0


if __name__ == "__main__":
    sys.exit(main())
