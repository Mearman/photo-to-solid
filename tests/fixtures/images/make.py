#!/usr/bin/env python3
"""Make the image fixtures and their manifest, with the pinned OpenCV of the setup environment `linux-ci`.

`make.py` writes every file of this folder but itself. The lossless files hold a raster that `raster()` computes, so their stored digest does not come from the decoder under test. That of the JPEG file is what the libjpeg-turbo inside OpenCV decodes it to.
"""

from __future__ import annotations

import hashlib
import json
import re
import struct
import zlib
from pathlib import Path

import cv2
import numpy as np

HERE = Path(__file__).resolve().parent
WIDTH, HEIGHT = 48, 32


def raster() -> np.ndarray:
    """Red, green, and blue that change from pixel to pixel, so that a swapped axis or channel shows."""
    y, x = np.mgrid[0:HEIGHT, 0:WIDTH]
    return np.stack([x * 5, y * 7, (x * 3 + y * 11) % 256], axis=-1).astype(np.uint8)


def blocks() -> np.ndarray:
    """Eight by eight pixels of one colour each. Their transform is a single exact coefficient, on which correct decoders agree to the last bit."""
    y, x = np.mgrid[0:HEIGHT, 0:WIDTH] // 8
    return np.stack([40 * x, 60 * y, 255 - 30 * x - 10 * y], axis=-1).astype(np.uint8)


def encoded(suffix: str, pixels: np.ndarray, *options: int) -> bytes:
    done, data = cv2.imencode(suffix, pixels[..., ::-1], list(options))
    assert done
    return data.tobytes()


def exif(*, focal: bool, distance: bool) -> bytes:
    """An Exif block with a focal length of 50 mm in 35 mm film, a distance of 0.35 m, or neither."""
    entries = []
    # Tag, type, count, and value or offset. The rational lies behind the folder.
    count = int(focal) + int(distance)
    start = 8 + 2 + 12 + 4
    behind = start + 2 + 12 * count + 4
    if distance:
        entries.append(struct.pack(">HHII", 0x9206, 5, 1, behind))
    if focal:
        entries.append(struct.pack(">HHIHH", 0xA405, 3, 1, 50, 0))
    first = struct.pack(">H", 1) + struct.pack(">HHII", 0x8769, 4, 1, start) + bytes(4)
    folder = struct.pack(">H", count) + b"".join(entries) + bytes(4)
    return b"MM\0*" + struct.pack(">I", 8) + first + folder + struct.pack(">II", 35, 100)


def with_exif(jpeg: bytes, block: bytes) -> bytes:
    body = b"Exif\0\0" + block
    return jpeg[:2] + b"\xff\xe1" + struct.pack(">H", len(body) + 2) + body + jpeg[2:]


def png_of(width: int, height: int) -> bytes:
    """A PNG file whose header states this size, with hardly any pixels behind it."""

    def chunk(kind: bytes, body: bytes) -> bytes:
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(64))) + chunk(b"IEND", b"")


def frame_header(jpeg: bytes) -> int:
    """The place of the height in the frame header."""
    found = re.search(rb"\xff[\xc0-\xc2]\x00\x11\x08", jpeg)
    assert found
    return found.end()


def damaged(data: bytes, at: int, count: int = 24) -> bytes:
    return data[:at] + bytes(byte ^ 0xFF for byte in data[at : at + count]) + data[at + count :]


def extended(webp: bytes, width: int, height: int) -> bytes:
    """The same WebP frame in an extended file whose canvas states this size."""
    canvas = b"VP8X" + struct.pack("<I", 10) + bytes(4) + (width - 1).to_bytes(3, "little") + (height - 1).to_bytes(3, "little")
    body = b"WEBP" + canvas + webp[12:]
    return b"RIFF" + struct.pack("<I", len(body)) + body


def main() -> None:
    lossless, flat = raster(), blocks()
    jpeg = encoded(".jpg", flat, cv2.IMWRITE_JPEG_QUALITY, 100, cv2.IMWRITE_JPEG_SAMPLING_FACTOR, cv2.IMWRITE_JPEG_SAMPLING_FACTOR_444)
    progressive = encoded(".jpg", flat, cv2.IMWRITE_JPEG_QUALITY, 100, cv2.IMWRITE_JPEG_PROGRESSIVE, 1, cv2.IMWRITE_JPEG_SAMPLING_FACTOR, cv2.IMWRITE_JPEG_SAMPLING_FACTOR_444)
    png = encoded(".png", lossless)
    webp = encoded(".webp", lossless, cv2.IMWRITE_WEBP_QUALITY, 101)
    decoded = cv2.imdecode(np.frombuffer(jpeg, np.uint8), cv2.IMREAD_COLOR)[..., ::-1]
    assert (cv2.imdecode(np.frombuffer(progressive, np.uint8), cv2.IMREAD_COLOR)[..., ::-1] == decoded).all()
    # Random pixels compress badly, which gives a corruption in the middle something to hit.
    noise = np.random.default_rng(5).integers(0, 256, (HEIGHT, WIDTH, 3), dtype=np.uint8)
    noisy = {name: encoded(name, noise) for name in (".jpg", ".png")} | {".webp": encoded(".webp", noise, cv2.IMWRITE_WEBP_QUALITY, 101)}
    size = frame_header(jpeg)
    files = {
        "valid.jpg": jpeg,
        "progressive.jpg": progressive,
        "valid.png": png,
        "valid.webp": webp,
        "both-metadata.jpg": with_exif(jpeg, exif(focal=True, distance=True)),
        "lens-only.jpg": with_exif(jpeg, exif(focal=True, distance=False)),
        "scale-only.jpg": with_exif(jpeg, exif(focal=False, distance=True)),
        "corrupt.jpg": noisy[".jpg"][: len(noisy[".jpg"]) * 2 // 3],
        "corrupt.png": damaged(noisy[".png"], len(noisy[".png"]) // 2),
        "corrupt.webp": noisy[".webp"][: len(noisy[".webp"]) // 2],
        "unreadable.jpg": b"\xff\xd8\xff\xe0" + bytes(range(64)),
        "height-later.jpg": jpeg[:size] + bytes(2) + jpeg[size + 2 :],
        "two-sizes.webp": extended(webp, WIDTH * 400, HEIGHT * 400),
        "too-many-pixels.png": png_of(20_000, 5_001),
        "large.png": encoded(".png", np.full((3500, 4000, 3), 90, np.uint8), cv2.IMWRITE_PNG_COMPRESSION, 9),
        "unsupported.heic": struct.pack(">I", 24) + b"ftypheic" + bytes(4) + b"mif1heic",
        "unsupported.avif": struct.pack(">I", 24) + b"ftypavif" + bytes(4) + b"mif1avif",
        "unsupported.gif": b"GIF89a" + struct.pack("<HH", WIDTH, HEIGHT) + bytes(3) + b";",
    }
    for name, data in files.items():
        (HERE / name).write_bytes(data)
    (HERE / "libjpeg-turbo.png").write_bytes(encoded(".png", decoded))
    build = re.search(r"JPEG:\s+(.+)", cv2.getBuildInformation())
    assert build
    digest = lambda pixels: hashlib.sha256(pixels.tobytes()).hexdigest()  # noqa: E731
    entry = lambda name, pixels, origin: {"file": name, "width": WIDTH, "height": HEIGHT, "sha256": digest(pixels), "origin": origin}  # noqa: E731
    reference = f"libjpeg-turbo: {build[1].strip()} in opencv-python-headless {cv2.__version__}"
    manifest = {
        "valid": [
            entry("valid.jpg", decoded, reference),
            entry("progressive.jpg", decoded, reference),
            entry("valid.png", lossless, "raster"),
            entry("valid.webp", lossless, "raster"),
        ],
        "reference": "libjpeg-turbo.png",
    }
    (HERE / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
