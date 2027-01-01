#!/usr/bin/env python3
"""Draws `marker.png`: the tag36h11 marker 7, 60 mm wide on its white sheet, seen squarely from far enough that the sheet fills a part of the frame.

Its Exif states the focal length, as a phone's photograph does: one face-on view cannot give it, and a tilted one would show the side walls of the part.
"""

from __future__ import annotations

import math
import re
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
# The focal length as Exif states it, in millimetres on 35 mm film, whose frame has this diagonal.
SIDE_PX, FOCAL_35, FILM_DIAGONAL, SIDE_MM, MARKER_PX, IDENTIFIER = 1000, 31, 43.266615, 60.0, 250, 7
FOCAL = FOCAL_35 * math.hypot(SIDE_PX, SIDE_PX) / FILM_DIAGONAL
CELLS, MARGIN, SAMPLES = 8, 2.0, 3
WHITE = 230.0
BLACK = WHITE * 0.2 / 1.8
WALL = (BLACK + WHITE) / 2


def code() -> int:
    source = (ROOT / "crates/fiducial/src/family.rs").read_text(encoding="utf-8")
    listed = source.split("const TAG_36H11: &[u64] = &[", 1)[1].split("];", 1)[0]
    return int(re.findall(r"0x[0-9a-f_]+", listed)[IDENTIFIER], 16)


def main() -> None:
    bits, half, cell = code(), SIDE_MM / 2, SIDE_MM / CELLS
    distance = FOCAL * SIDE_MM / MARKER_PX

    def brightness(column: float, row: float) -> float:
        u = ((column - SIDE_PX / 2) * distance / FOCAL + half) / cell
        v = ((row - SIDE_PX / 2) * distance / FOCAL + half) / cell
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
    # A TIFF structure: the first folder points to the Exif folder, which holds the focal length in 35 mm film.
    exif = b"II*\0" + struct.pack("<IHHHIIIHHHIHHI", 8, 1, 0x8769, 4, 1, 26, 0, 1, 0xA405, 3, 1, FOCAL_35, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"eXIf", exif) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")
    (Path(__file__).parent / "marker.png").write_bytes(png)


if __name__ == "__main__":
    main()
