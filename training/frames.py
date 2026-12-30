"""The 24 ways in which a part can stand along the axes, and the one that a camera sees as its own."""

from __future__ import annotations

from typing import Any

import numpy as np

Array = np.ndarray[Any, Any]


def turned_frames() -> Array:
    """The 24 rotations that map the axes onto each other."""
    found = []
    for first in range(3):
        for second in range(3):
            if first == second:
                continue
            for one in (1.0, -1.0):
                for two in (1.0, -1.0):
                    rows = np.zeros((3, 3))
                    rows[0, first], rows[1, second] = one, two
                    rows[2] = np.cross(rows[0], rows[1])
                    found.append(rows)
    return np.array(found)


FRAMES = turned_frames()


def facing(turn: Array) -> int:
    """Which of `FRAMES` takes the object into the frame of `A-095`: its third axis is the one turned most directly to the camera, and its first runs most to the right of the image."""
    # In the camera's frame a frame's axes are the columns of turn * frame^T.
    seen = turn @ np.swapaxes(FRAMES, 1, 2)
    return int(np.argmax(-seen[:, 2, 2] * 8 + seen[:, 0, 0]))
