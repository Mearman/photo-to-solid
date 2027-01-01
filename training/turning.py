"""Turn a part that is written as tokens onto other axes, without rounding its numbers again."""

from __future__ import annotations

import hashlib
import json
from typing import Any

import numpy as np

import frames
import parts

Array = np.ndarray[Any, Any]
COUNT = len(parts.WORDS)
ZERO = int(parts.GRAMMAR["scales"]["place"]["zero"])
NAMES: list[str] = parts.GRAMMAR["words"]


def frame(name: str) -> tuple[Array, Array, Array]:
    own = parts.GRAMMAR["planes"][name]
    normal, across = np.array(own["normal"]), np.array(own["across"])
    return normal, across, np.cross(normal, across)


def named(normal: Array) -> str:
    return next(name for name in parts.GRAMMAR["planes"] if np.array_equal(frame(name)[0], normal))


def turned(tokens: list[int], turn: Array) -> list[int]:
    """The tokens of the same part after `turn`, one of `frames.FRAMES`."""
    matrix = np.rint(turn).astype(int)
    made = [tokens[0]]
    at = 1

    def number() -> int:
        nonlocal at
        at += 1
        return tokens[at - 1] - COUNT - ZERO

    def put(value: int) -> int:
        found = int(value) + ZERO + COUNT
        if not COUNT < found < COUNT + parts.NUMBERS:
            raise parts.Unsuited("a place without an opposite")
        return found

    while at < len(tokens):
        word = NAMES[tokens[at]]
        made.append(tokens[at])
        at += 1
        if word == "end":
            break
        if word in ("fillet", "chamfer"):
            made.append(tokens[at])
            at += 1
            points = []
            while tokens[at] >= COUNT:
                points.append(tuple(put(part) for part in matrix @ np.array([number(), number(), number()])))
            made += [part for point in sorted(points) for part in point]
            made.append(tokens[at])
            at += 1
            continue
        normal, across, up = frame(NAMES[tokens[at]])
        at += 1
        name = named(matrix @ normal)
        new_normal, new_across, new_up = frame(name)
        offset = np.abs(normal) * number()
        made += [parts.WORDS[name], put(int(np.abs(new_normal) @ (matrix @ offset)))]

        def point() -> list[int]:
            own = matrix @ (across * number() + up * number())
            return [put(int(new_across @ own)), put(int(new_up @ own))]

        while (word := NAMES[tokens[at]]) != "sketch-end":
            made.append(tokens[at])
            at += 1
            made += {"circle": point, "path": point, "line": point, "close-arc": point, "arc": lambda: point() + point(), "close-line": list}[word]()
            if word == "circle":
                made.append(tokens[at])
                at += 1
        made.append(tokens[at])
        at += 1
        if NAMES[made_verb(made)].startswith("extrude"):
            made.append(tokens[at])
            at += 1
            continue
        word = NAMES[tokens[at]]
        at += 1
        sign = -1 if word.endswith("back") else 1
        way = matrix @ (sign * (across if word.startswith("axis-u") else up))
        place = matrix @ ((up if word.startswith("axis-u") else across) * number())
        flat = bool(abs(int(new_across @ way)))
        back = "-back" if int((new_across if flat else new_up) @ way) < 0 else ""
        made += [parts.WORDS[("axis-u" if flat else "axis-v") + back], put(int((new_up if flat else new_across) @ place)), tokens[at]]
        at += 1
    return made


def made_verb(made: list[int]) -> int:
    """The verb of the feature that is being written."""
    return next(token for token in reversed(made) if token < COUNT and NAMES[token].split("-")[0] in ("extrude", "revolve"))


def key(tokens: list[int]) -> str:
    """A name that a part shares only with those that are equal to it but for the axes on which they stand."""
    least = min(tuple(turned(tokens, frame)) for frame in frames.FRAMES)
    return hashlib.sha256(bytes(json.dumps(least), "ascii")).hexdigest()
