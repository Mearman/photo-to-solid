"""Parts as features in global coordinates, as the representation of `A-010`, and as the tokens that a decoder emits.

The words, the numbers, and the order in which they may follow each other stand in `crates/cad-ir/src/grammar.json`, which the deployed decoder reads too.
"""

from __future__ import annotations

import json
import math
from dataclasses import dataclass, replace
from pathlib import Path as File
from typing import Any, Callable, Union

GRAMMAR = json.loads((File(__file__).resolve().parent.parent / "crates/cad-ir/src/grammar.json").read_text(encoding="utf-8"))
WORDS: dict[str, int] = {word: at for at, word in enumerate(GRAMMAR["words"])}
NUMBERS: int = GRAMMAR["numbers"]
VOCABULARY = len(WORDS) + NUMBERS
# How far a direction may be from an axis of the part.
ALONG = 1e-6

Point = tuple[float, float, float]


class Unsuited(Exception):
    """A part that the tokens cannot express, although the representation may."""


@dataclass(frozen=True)
class Circle:
    centre: Point
    radius: float


@dataclass(frozen=True)
class Path:
    start: Point
    # Each curve is the point that it ends in, or a point on an arc and the one that it ends in.
    curves: tuple[tuple[Point, ...], ...]


Loop = Union[Circle, Path]


@dataclass(frozen=True)
class Extrusion:
    boolean: str
    loops: tuple[Loop, ...]
    direction: Point
    depth: float


@dataclass(frozen=True)
class Revolution:
    boolean: str
    loops: tuple[Loop, ...]
    normal: Point
    origin: Point
    axis: Point
    angle: float


@dataclass(frozen=True)
class Blend:
    kind: str
    points: tuple[Point, ...]
    size: float


Feature = Union[Extrusion, Revolution, Blend]



def dot(one: Point, two: Point) -> float:
    return one[0] * two[0] + one[1] * two[1] + one[2] * two[2]


def cross(one: Point, two: Point) -> Point:
    return (one[1] * two[2] - one[2] * two[1], one[2] * two[0] - one[0] * two[2], one[0] * two[1] - one[1] * two[0])


def add(one: Point, two: Point, factor: float = 1.0) -> Point:
    return (one[0] + two[0] * factor, one[1] + two[1] * factor, one[2] + two[2] * factor)


def moved(feature: Feature, place: Callable[[Point], Point]) -> Feature:
    """The feature under a rigid motion or a reflection."""
    zero = place((0.0, 0.0, 0.0))

    def turn(vector: Point) -> Point:
        return add(place(vector), zero, -1.0)

    def own(loop: Loop) -> Loop:
        if isinstance(loop, Circle):
            return Circle(place(loop.centre), loop.radius)
        return Path(place(loop.start), tuple(tuple(place(point) for point in curve) for curve in loop.curves))

    if isinstance(feature, Blend):
        return replace(feature, points=tuple(place(point) for point in feature.points))
    loops = tuple(own(loop) for loop in feature.loops)
    if isinstance(feature, Extrusion):
        return replace(feature, loops=loops, direction=turn(feature.direction))
    # The angle runs by the right hand, which a reflection turns round.
    one, two, three = (turn(axis) for axis in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)))
    axis = turn(feature.axis)
    if dot(cross(one, two), three) < 0:
        axis = (-axis[0], -axis[1], -axis[2])
    return replace(feature, loops=loops, normal=turn(feature.normal), origin=place(feature.origin), axis=axis)


def points_of(feature: Feature) -> list[Point]:
    if isinstance(feature, Blend):
        return list(feature.points)
    found: list[Point] = []
    for loop in feature.loops:
        found += [loop.centre] if isinstance(loop, Circle) else [loop.start, *(point for curve in loop.curves for point in curve)]
    return found


def fitted(features: tuple[Feature, ...], low: Point, high: Point) -> tuple[Feature, ...]:
    """The part in the cube from -1 to 1, with its middle at 0 and its longest side as long as the cube, and with every cut no longer than the part."""
    middle = tuple((one + two) / 2 for one, two in zip(low, high))
    size = max(two - one for one, two in zip(low, high)) / 2
    if not size > 0:
        raise Unsuited("the part has no size")
    half = tuple((two - one) / 2 / size for one, two in zip(low, high))

    def place(point: Point) -> Point:
        return ((point[0] - middle[0]) / size, (point[1] - middle[1]) / size, (point[2] - middle[2]) / size)

    made: list[Feature] = []
    for feature in features:
        own = moved(feature, place)
        if isinstance(own, Extrusion):
            whole = replace(own, direction=unit(own.direction), depth=own.depth / size)
            own = shortened(whole, half) if own.boolean != "union" else whole
            if own is None:
                continue
        elif isinstance(own, Revolution):
            own = replace(own, normal=unit(own.normal), axis=unit(own.axis))
        else:
            own = replace(own, size=own.size / size)
        if not isinstance(own, Blend):
            own = replace(own, loops=tuple(replace(loop, radius=loop.radius / size) if isinstance(loop, Circle) else loop for loop in own.loops))
        made.append(own)
    return tuple(made)


def unit(vector: Point) -> Point:
    length = math.hypot(*vector)
    return (vector[0] / length, vector[1] / length, vector[2] / length)


def clipped(loop: Loop) -> Loop | None:
    """A profile of straight lines without what lies outside the cube, where a cut takes nothing. None if nothing is left."""
    if isinstance(loop, Circle) or any(len(curve) == 2 for curve in loop.curves):
        return loop
    corners = [curve[0] for curve in loop.curves]
    for axis in range(3):
        for side in (1.0, -1.0):
            kept: list[Point] = []
            for one, two in zip(corners, corners[1:] + corners[:1]):
                inside = [side * point[axis] <= 1 + ALONG for point in (one, two)]
                if inside[0]:
                    kept.append(one)
                if inside[0] != inside[1]:
                    share = (side - one[axis]) / (two[axis] - one[axis])
                    kept.append(add(one, add(two, one, -1.0), share))
            corners = kept
    if len(corners) < 3:
        return None
    return Path(corners[-1], tuple((corner,) for corner in corners))


def shortened(feature: Extrusion, half: Point) -> Extrusion | None:
    """A cut that begins and ends no farther than the part does, or None for one that misses it."""
    reach = sum(abs(one) * two for one, two in zip(feature.direction, half))
    start = dot(points_of(feature)[0], feature.direction)
    low, high = max(start, -reach), min(start + feature.depth, reach)
    if high - low <= ALONG:
        return None
    lifted = moved(feature, lambda point: add(point, feature.direction, low - start))
    assert isinstance(lifted, Extrusion)
    outer = clipped(lifted.loops[0])
    return None if outer is None else replace(lifted, depth=high - low, loops=(outer, *lifted.loops[1:]))


# --- the representation -------------------------------------------------------------


def representation(features: tuple[Feature, ...]) -> dict[str, Any]:
    """The part as `core-contracts` writes it."""
    made = []
    for at, feature in enumerate(features):
        own: dict[str, Any] = {"name": f"feature-{at + 1}"}
        if isinstance(feature, Blend):
            size = {"fillet": "radius", "chamfer": "distance"}[feature.kind]
            made.append({**own, "operation": feature.kind, "edges": [list(point) for point in feature.points], size: feature.size})
            continue
        normal = feature.direction if isinstance(feature, Extrusion) else feature.normal
        across = unit(cross((0.0, 0.0, 1.0) if abs(normal[2]) < 0.9 else (0.0, 1.0, 0.0), normal))
        up = cross(normal, across)
        origin = points_of(feature)[0]

        def flat(point: Point) -> list[float]:
            own = add(point, origin, -1.0)
            return [dot(own, across), dot(own, up)]

        loops = []
        for loop in feature.loops:
            if isinstance(loop, Circle):
                loops.append({"circle": {"centre": flat(loop.centre), "radius": loop.radius}})
                continue
            start = flat(loop.start)
            ends = [flat(curve[-1]) for curve in loop.curves[:-1]] + [start]
            curves = [{"arc": {"through": flat(curve[0]), "to": end}} if len(curve) == 2 else {"line": {"to": end}} for curve, end in zip(loop.curves, ends)]
            loops.append({"path": {"start": start, "curves": curves}})
        sketch = {"origin": list(origin), "x_axis": list(across), "normal": list(normal), "outer": loops[0], "inner": loops[1:]}
        if isinstance(feature, Extrusion):
            made.append({**own, "operation": "extrusion", "sketch": sketch, "depth": feature.depth, "boolean": feature.boolean})
        else:
            axis = [dot(feature.axis, across), dot(feature.axis, up)]
            made.append({**own, "operation": "revolution", "sketch": sketch, "axis_origin": flat(feature.origin), "axis_direction": axis, "angle_degrees": feature.angle, "boolean": feature.boolean})
    return {"features": made}


# --- the tokens -----------------------------------------------------------------------


def number(scale: str, value: float) -> int:
    """The nearest number that stands for a value."""
    own = GRAMMAR["scales"][scale]
    found = round(value * own["step"]) + own["zero"]
    if not 0 <= found < NUMBERS:
        raise Unsuited(f"a {scale} beyond the numbers")
    return len(WORDS) + int(found)


def place(value: float) -> int:
    found = number("place", value)
    if found == len(WORDS):
        # The first number has no opposite, so a part that holds it could not be turned round.
        raise Unsuited("a place beyond the numbers")
    return found


def plane_of(normal: Point) -> str:
    for name, own in GRAMMAR["planes"].items():
        if dot(normal, own["normal"]) > 1 - ALONG:
            return str(name)
    raise Unsuited("a plane along no axis")


def tokens(features: tuple[Feature, ...]) -> list[int]:
    """The part as a decoder emits it, from `start` to `end`."""
    return [WORDS["start"], *(token for feature in features for token in feature_tokens(feature)), WORDS["end"]]


def feature_tokens(feature: Feature) -> list[int]:
    if isinstance(feature, Blend):
        points = sorted({(place(point[0]), place(point[1]), place(point[2])) for point in feature.points})
        return [WORDS[feature.kind], number("size", feature.size), *(part for point in points for part in point), WORDS["edges-end"]]
    name = plane_of(feature.direction if isinstance(feature, Extrusion) else feature.normal)
    own = GRAMMAR["planes"][name]
    across, up = own["across"], cross(own["normal"], own["across"])
    verb = "extrude" if isinstance(feature, Extrusion) else "revolve"
    along = (abs(own["normal"][0]), abs(own["normal"][1]), abs(own["normal"][2]))
    found = [WORDS[f"{verb}-{feature.boolean}"], WORDS[name], place(dot(points_of(feature)[0], along))]
    for loop in feature.loops:
        found += loop_tokens(loop, lambda point: (place(dot(point, across)), place(dot(point, up))))
    found.append(WORDS["sketch-end"])
    if isinstance(feature, Extrusion):
        return [*found, number("depth", feature.depth)]
    turn = [dot(feature.axis, across), dot(feature.axis, up)]
    if max(map(abs, turn)) < 1 - ALONG:
        raise Unsuited("an axis along no side of its plane")
    flat = abs(turn[0]) > 0.5
    back = "-back" if turn[0 if flat else 1] < 0 else ""
    return [*found, WORDS[("axis-u" if flat else "axis-v") + back], place(dot(feature.origin, up if flat else across)), number("angle", feature.angle)]


def loop_tokens(loop: Loop, flat: Callable[[Point], tuple[int, int]]) -> list[int]:
    if isinstance(loop, Circle):
        return [WORDS["circle"], *flat(loop.centre), number("radius", loop.radius)]
    start = last = flat(loop.start)
    curves: list[tuple[tuple[int, int], ...]] = []
    for curve in loop.curves:
        own = tuple(flat(point) for point in curve)
        if len(own) == 2 and own[0] in (last, own[1]):
            own = own[1:]
        if own[-1] != last:
            curves.append(own)
            last = own[-1]
        elif len(own) == 2:
            raise Unsuited("an arc too small for the numbers")
    if len(curves) < 2 or last != start:
        raise Unsuited("a loop too small for the numbers")
    found = [WORDS["path"], *start]
    for curve in curves[:-1]:
        found += [WORDS["arc"], *curve[0], *curve[1]] if len(curve) == 2 else [WORDS["line"], *curve[0]]
    if len(curves[-1]) == 2:
        return [*found, WORDS["close-arc"], *curves[-1][0]]
    if len(curves) == 2 and len(curves[0]) == 1:
        raise Unsuited("a loop without an area")
    return [*found, WORDS["close-line"]]


class Grammar:
    """Which token may follow. `crates/cad-ir/src/grammar.rs` has the same rules."""

    def __init__(self) -> None:
        self.state = "first"
        # The pending first coordinate, and the start of the loop, the last point, and the one before it.
        self.first = self.start = self.last = self.before = (-1, -1)

    def allowed(self) -> list[bool]:
        """For each token whether it may come next."""
        own = GRAMMAR["states"][self.state]
        found = [False] * VOCABULARY
        for word in own.get("words", {}):
            # A line of no length closes nothing.
            found[WORDS[word]] = word != "close-line" or self.last != self.start
        if "number" in own:
            found[len(WORDS) :] = [True] * NUMBERS
            barred = {"line": [self.last], "through": [self.last], "arc": [self.last, self.before], "close-arc": [self.last, self.start]}.get(own["role"], [])
            for across, up in barred:
                if across == self.first[0]:
                    found[len(WORDS) + up] = False
        return found

    def take(self, token: int) -> None:
        """Goes on by a token that is allowed."""
        own = GRAMMAR["states"][self.state]
        if token < len(WORDS):
            self.state = own["words"][GRAMMAR["words"][token]]
            return
        value, role = token - len(WORDS), own["role"]
        self.state = own["number"]
        if role == "u":
            self.first = (value, -1)
        elif role == "start":
            self.start = self.last = (self.first[0], value)
        elif role in ("line", "through", "arc"):
            self.before, self.last = self.last, (self.first[0], value)


def valid(found: list[int]) -> bool:
    """Whether the grammar allows the tokens of a whole part."""
    grammar = Grammar()
    for token in found[1:]:
        if not grammar.allowed()[token]:
            return False
        grammar.take(token)
    return grammar.state == "done"
