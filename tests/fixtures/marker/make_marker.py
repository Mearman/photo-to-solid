#!/usr/bin/env python3
"""Draws `tilted-marker.png`: the tag36h11 marker 7, 60 mm wide on its white sheet, seen 45 degrees from the side by a camera of focal length 1000 px.

One such photograph gives its own focal length, which a face-on or cropped one does not. The scene is that of `job_calibration_status` in `crates/ingestion-calibration/tests/ingest.rs`.
"""

from __future__ import annotations

import math
import re
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
SIDE_PX, FOCAL, SIDE_MM, TILT, IDENTIFIER = 1000, 1000.0, 60.0, math.radians(45), 7
CELLS, MARGIN, SAMPLES = 8, 2.0, 3
WHITE = 230.0
BLACK = WHITE * 0.2 / 1.8
WALL = (BLACK + WHITE) / 2


def code() -> int:
    source = (ROOT / "crates/fiducial/src/family.rs").read_text(encoding="utf-8")
    listed = source.split("const TAG_36H11: &[u64] = &[", 1)[1].split("];", 1)[0]
    return int(re.findall(r"0x[0-9a-f_]+", listed)[IDENTIFIER], 16)


def main() -> None:
    bits, c, s = code(), math.cos(TILT), math.sin(TILT)
    half, cell = SIDE_MM / 2, SIDE_MM / CELLS

    def shown(x: float, y: float, distance: float) -> tuple[float, float]:
        depth = -s * x + distance
        return FOCAL * c * x / depth + SIDE_PX / 2, FOCAL * y / depth + SIDE_PX / 2

    def fits(distance: int) -> bool:
        return all(0 <= part <= SIDE_PX for x in (-half, half) for y in (-half, half) for part in shown(x, y, distance))

    distance = next(d for d in range(45, 10_000) if fits(d))
    # The camera's place in the frame of the sheet, which lies in the plane z = 0.
    place = (s * distance, 0.0, -c * distance)

    def brightness(column: float, row: float) -> float:
        x, y = (column - SIDE_PX / 2) / FOCAL, (row - SIDE_PX / 2) / FOCAL
        ray = (c * x - s, y, s * x + c)
        if ray[2] <= 0:
            return WALL
        along = -place[2] / ray[2]
        u = (place[0] + along * ray[0] + half) / cell
        v = (place[1] + along * ray[1] + half) / cell
        if not all(-MARGIN <= value <= CELLS + MARGIN for value in (u, v)):
            return WALL
        if not all(0 <= value < CELLS for value in (u, v)):
            return WHITE
        across, down = int(u), int(v)
        if across in (0, CELLS - 1) or down in (0, CELLS - 1):
            return BLACK
        return WHITE if bits >> (35 - (down - 1) * 6 - (across - 1)) & 1 else BLACK

    offsets = [(index + 0.5) / SAMPLES for index in range(SAMPLES)]
    rows = bytearray()
    for row in range(SIDE_PX):
        rows.append(0)
        for column in range(SIDE_PX):
            rows.append(round(sum(brightness(column + a, row + b) for a in offsets for b in offsets) / SAMPLES**2))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", SIDE_PX, SIDE_PX, 8, 0, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")
    (Path(__file__).parent / "tilted-marker.png").write_bytes(png)


if __name__ == "__main__":
    main()
