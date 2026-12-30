#!/usr/bin/env python3
"""Renders the depth and camera poses of a generated bowl as ARKit and ARCore give them (`A-038`).

`make_sensor_frames.py [FILE]` writes FILE, by default `tests/fixtures/sensor/bowl.json`. For each of two interfaces it holds raw frames, in that interface's pixel and pose formats, and beside each frame the truth that the core should read from it: the depth in metres along the optical axis, and the pose from the scene to the camera in the core's convention (x right, y down, z forward).

- ARKit: depth as little-endian `f32` metres with a `u8` confidence map, and the camera-to-world transform as 16 numbers, column by column.
- ARCore: depth as little-endian `u16` millimetres, and the camera pose as a translation and a quaternion (x, y, z, w).

Both interfaces give a camera that looks along its negative z axis with y up.
"""

from __future__ import annotations

import json
import math
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests/fixtures/sensor/bowl.json"
# The bowl is the lower half of a shell around the origin, which stands on the ground.
OUTER, INNER = 0.10, 0.09
GROUND = -OUTER
IMAGE = (640, 480)
DEPTH = (32, 24)
FOCAL = 520.0
# Where the cameras stand, as azimuth and elevation in degrees, and how far from the origin.
VIEWS = ((0.0, 60.0), (90.0, 45.0), (180.0, 75.0), (270.0, 30.0))
DISTANCE = 0.45

Vector = tuple[float, float, float]


def add(a: Vector, b: Vector, scale: float = 1.0) -> Vector:
    return (a[0] + scale * b[0], a[1] + scale * b[1], a[2] + scale * b[2])


def dot(a: Vector, b: Vector) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def cross(a: Vector, b: Vector) -> Vector:
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def unit(a: Vector) -> Vector:
    length = math.sqrt(dot(a, a))
    return (a[0] / length, a[1] / length, a[2] / length)


def camera(azimuth: float, elevation: float) -> tuple[Vector, tuple[Vector, Vector, Vector]]:
    """The place of a camera that looks at the origin, and its right, up, and backward axes in the scene."""
    a, e = math.radians(azimuth), math.radians(elevation)
    back = (math.cos(e) * math.sin(a), math.sin(e), math.cos(e) * math.cos(a))
    place = (DISTANCE * back[0], DISTANCE * back[1], DISTANCE * back[2])
    right = unit(cross((0.0, 1.0, 0.0), back))
    return place, (right, cross(back, right), back)


def hit(origin: Vector, ray: Vector) -> float | None:
    """How far along `ray` the first surface lies."""
    found = []
    for radius in (OUTER, INNER):
        a, b, c = dot(ray, ray), 2 * dot(origin, ray), dot(origin, origin) - radius * radius
        root = b * b - 4 * a * c
        if root >= 0:
            found += [t for sign in (-1, 1) if (t := (-b + sign * math.sqrt(root)) / (2 * a)) > 0 and origin[1] + t * ray[1] <= 0]
    if ray[1] < 0:
        for height, inner, outer in ((0.0, INNER, OUTER), (GROUND, 0.0, math.inf)):
            t = (height - origin[1]) / ray[1]
            point = add(origin, ray, t)
            if t > 0 and inner <= math.hypot(point[0], point[2]) <= outer:
                found.append(t)
    return min(found, default=None)


def depth_of(place: Vector, axes: tuple[Vector, Vector, Vector]) -> list[float]:
    """The depth along the optical axis at each pixel's centre, row by row from the top, and zero where nothing is."""
    right, up, back = axes
    scale = DEPTH[0] / IMAGE[0]
    focal, centre = FOCAL * scale, (DEPTH[0] / 2, DEPTH[1] / 2)
    readings = []
    for row in range(DEPTH[1]):
        for column in range(DEPTH[0]):
            x, y = (column + 0.5 - centre[0]) / focal, (row + 0.5 - centre[1]) / focal
            # One unit deep along the axis, so that the parameter of the hit is the depth.
            ray = add(add((-back[0], -back[1], -back[2]), right, x), up, -y)
            readings.append(hit(place, ray) or 0.0)
    return readings


def quaternion(axes: tuple[Vector, Vector, Vector]) -> list[float]:
    """The rotation that turns the camera's axes into the scene's, as x, y, z, w."""
    m = [[axes[column][row] for column in range(3)] for row in range(3)]
    w = math.sqrt(max(0.0, 1 + m[0][0] + m[1][1] + m[2][2])) / 2
    x = math.copysign(math.sqrt(max(0.0, 1 + m[0][0] - m[1][1] - m[2][2])) / 2, m[2][1] - m[1][2])
    y = math.copysign(math.sqrt(max(0.0, 1 - m[0][0] + m[1][1] - m[2][2])) / 2, m[0][2] - m[2][0])
    z = math.copysign(math.sqrt(max(0.0, 1 - m[0][0] - m[1][1] + m[2][2])) / 2, m[1][0] - m[0][1])
    return [x, y, z, w]


def frame(interface: str, azimuth: float, elevation: float) -> dict[str, object]:
    place, axes = camera(azimuth, elevation)
    readings = depth_of(place, axes)
    right, up, back = axes
    raw: dict[str, object] = {"interface": interface, "sensor_model": f"synthetic {interface}", "width": DEPTH[0], "height": DEPTH[1], "image_width": IMAGE[0], "image_height": IMAGE[1], "intrinsics": [FOCAL, FOCAL, IMAGE[0] / 2, IMAGE[1] / 2]}
    if interface == "arkit":
        raw["depth"] = struct.pack(f"<{len(readings)}f", *readings).hex()
        raw["confidence"] = bytes(2 if value else 0 for value in readings).hex()
        raw["pose"] = [*right, 0.0, *up, 0.0, *back, 0.0, *place, 1.0]
        truth = [struct.unpack("<f", struct.pack("<f", value))[0] for value in readings]
    else:
        millimetres = [round(value * 1000) for value in readings]
        raw["depth"] = struct.pack(f"<{len(readings)}H", *millimetres).hex()
        raw["confidence"] = None
        raw["pose"] = [*place, *quaternion(axes)]
        truth = [value / 1000 for value in millimetres]
    # The core's camera has y down and z forward, and its rotation turns the scene into the camera.
    rows = [list(right), [-value for value in up], [-value for value in back]]
    scale = DEPTH[0] / IMAGE[0]
    return {"raw": raw, "truth": {"depth": truth, "rotation": rows, "translation": [-dot(tuple(row), place) for row in rows], "depth_focal_px": FOCAL * scale, "image_focal_px": FOCAL, "principal_point": [IMAGE[0] / 2, IMAGE[1] / 2]}}


def rendered() -> str:
    frames = [frame(interface, *view) for interface in ("arkit", "arcore") for view in VIEWS]
    return json.dumps({"frames": frames}, indent=1) + "\n"


if __name__ == "__main__":
    target = Path(sys.argv[1]) if len(sys.argv) > 1 else FIXTURE
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(rendered(), encoding="utf-8", newline="\n")
