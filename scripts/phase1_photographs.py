#!/usr/bin/env python3
"""Make the photographs with known answers of `tests/fixtures/phase1/benchmark.json` from what their publishers offer (`A-030`).

`--write` fetches each source by a pinned address, checks its digest where `tests/fixtures/PHOTOS.json` already pins one, applies the changes that are stated there, and writes the files below `tests/fixtures/phase1/photographs/` with their entries. `--check` makes everything again and compares it with what is stored. It needs the Python packages `numpy` and `opencv-python-headless`.

The answers are the publishers' own, and none comes from a component that is scored:
- Masks of everyday objects: drawn by people for Open Images.
- Poses, masks, and scanned models of industrial parts: T-LESS.
- The normals of a basketball: those of the ball that its outline fits, so they need no measurement of the lights.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import sys
import urllib.request
import zipfile
from pathlib import Path
from typing import Any

import cv2
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
PHOTOS = ROOT / "tests/fixtures/PHOTOS.json"
BENCHMARK = ROOT / "tests/fixtures/phase1/benchmark.json"
FOLDER = "phase1/photographs"
Array = np.ndarray[Any, Any]
Json = dict[str, Any]

# Everyday objects: the image in Open Images, its mask, the page of the photograph, its author, and its title. The rule for a choice was one clear, whole, unhidden object with a mask of its own and a licence that the photograph's page confirms, made before any component ran.
OBJECTS = {
    "football": ("118a6246888728ca", "118a6246888728ca_m01226z_75a550e8.png", "https://www.flickr.com/photos/chingster23/11174202354", "Lee Davy", "football-is-a-business"),
    "bowl": ("1a164284f6016581", "1a164284f6016581_m04kkgm_be19e33c.png", "https://www.flickr.com/photos/debspottery/6589797517", "Deborah Schwartzkopf", "Oval Serving Dish"),
    "pumpkin": ("1bea26c3c656a0aa", "1bea26c3c656a0aa_m05zsy_0296d527.png", "https://www.flickr.com/photos/28685147@N04/5120971844", "ShellVacationsHospitality", "The Carriage Pumpkin for tiny Cinderalla."),
    "mouse": ("398328305b2ed3d7", "398328305b2ed3d7_m020lf_ef29ab48.png", "https://www.flickr.com/photos/free-stock/4817557344", "Emilian Robert Vicol", "Notebook-Mouse_26022-480x360"),
    "flowerpot": ("1a65ac537f92de02", "1a65ac537f92de02_m0fm3zh_4e973358.png", "https://www.flickr.com/photos/rictor-and-david/4372371137", "Rictor Norton & David Allen", "Benington Lordship Garden"),
}
AUTOMATIC, CLICKED = ("football", "bowl", "pumpkin", "mouse"), ("football", "bowl", "pumpkin", "flowerpot")
OPEN_IMAGES = "https://open-images-dataset.s3.amazonaws.com/validation"
OPEN_MASKS = "https://storage.googleapis.com/openimages/v5/validation-masks"
LONGEST = 512

# Industrial parts, whose photographs lie on rings of 72, each 5 degrees after the last.
TLESS = "https://huggingface.co/datasets/bop-benchmark/tless/resolve/5fd309a04476a842d93abfb584fba9ee7caecdf1"
PARTS = (5, 10, 24, 28)
ROUND = (10, 28)
RING, EACH = range(288, 360), 2
WINDOW = 320
PLACES = 2500

# The ball, the camera, and the lights: of the photographs that light at least most of the side that the camera sees, those whose light directions lie farthest apart.
BALL = "https://huggingface.co/datasets/OpenIllumination/OpenIllumination/resolve/006beced878d3fb7187ded8e20ee63d9c5020fcb/OLAT/obj_14_basketball"
CAMERA, LIGHTS = "A1", (2, 11, 24, 26, 38, 42, 77, 89)
SMALLER = 8


class Remote(io.RawIOBase):
    """A file behind an address, of which only what is read is fetched."""

    def __init__(self, address: str) -> None:
        with urllib.request.urlopen(request(address, "bytes=0-0"), timeout=60) as answer:
            self.size, self.address = int(answer.headers["Content-Range"].split("/")[1]), answer.geturl()
        self.at = 0

    def seekable(self) -> bool:
        return True

    def readable(self) -> bool:
        return True

    def tell(self) -> int:
        return self.at

    def seek(self, offset: int, whence: int = 0) -> int:
        self.at = offset + (0, self.at, self.size)[whence]
        return self.at

    def readinto(self, target: Any) -> int:
        end = min(self.at + len(target), self.size)
        if end <= self.at:
            return 0
        with urllib.request.urlopen(request(self.address, f"bytes={self.at}-{end - 1}"), timeout=120) as answer:
            data = answer.read()
        target[: len(data)] = data
        self.at += len(data)
        return len(data)


def request(address: str, part: str | None = None) -> urllib.request.Request:
    """A request under a plain name."""
    return urllib.request.Request(address, headers={"User-Agent": "phase1-photographs", **({"Range": part} if part else {})})


def archive(address: str) -> zipfile.ZipFile:
    """An archive behind an address."""
    return zipfile.ZipFile(io.BufferedReader(Remote(address), 1 << 20))


def fetched(address: str) -> bytes:
    """A whole file."""
    with urllib.request.urlopen(request(address), timeout=120) as answer:
        data: bytes = answer.read()
    return data


def picture(data: bytes, how: int = cv2.IMREAD_COLOR) -> Array:
    """The pixels of an image file, turned as they are stored."""
    found = cv2.imdecode(np.frombuffer(data, np.uint8), how | cv2.IMREAD_IGNORE_ORIENTATION)
    if found is None:
        raise SystemExit("a source is no image")
    return np.asarray(found)


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class Made:
    """The files and entries under construction."""

    def __init__(self) -> None:
        self.files: dict[str, bytes] = {}
        self.entries: list[Json] = []

    def png(self, name: str, pixels: Array) -> str:
        """Stores an image and gives its digest."""
        data = cv2.imencode(".png", pixels, [cv2.IMWRITE_PNG_COMPRESSION, 9])[1].tobytes()
        self.files[f"{FOLDER}/{name}"] = data
        return digest(data)

    def photo(self, name: str, pixels: Array, fetched: bytes, changes: Json, **stated: Any) -> None:
        """Stores a photograph with its entry."""
        self.entries.append({"file": f"{FOLDER}/{name}", "sha256": self.png(name, pixels), **stated, "source_sha256": digest(fetched), "changes": {"grey": False, **changes}})


def objects(made: Made) -> None:
    """Everyday objects with the masks that people drew."""
    for name, (image, mask, page, author, title) in OBJECTS.items():
        source = fetched(f"{OPEN_IMAGES}/{image}.jpg")
        masks = f"{OPEN_MASKS}/validation-masks-{image[0]}.zip"
        with archive(masks) as packed:
            drawn = packed.read(mask)
        pixels = picture(source)
        height, width = pixels.shape[:2]
        share = LONGEST / max(height, width)
        size = (round(width * share), round(height * share))
        made.png(f"{name}-mask.png", cv2.resize(picture(drawn, cv2.IMREAD_GRAYSCALE), size, interpolation=cv2.INTER_AREA) // 128 * 255)
        answer = {"what": "mask", "publisher": "https://storage.googleapis.com/openimages/web/index.html", "author": "Google LLC", "licence": "CC-BY-4.0", "source": masks, "member": mask, "source_sha256": digest(drawn)}
        made.photo(f"{name}.png", cv2.resize(pixels, size, interpolation=cv2.INTER_AREA), source, {"resized": list(size)}, publisher=page, author=author, licence="CC-BY-2.0", title=title, source=f"{OPEN_IMAGES}/{image}.jpg", answer=answer)


def scanned(data: bytes) -> tuple[Array, Array]:
    """The corners and triangles of a PLY file as text or in binary."""
    head, body = data.split(b"end_header\n", 1)
    lines = head.decode().splitlines()
    counts = {line.split()[1]: int(line.split()[2]) for line in lines if line.startswith("element")}
    fields, own = [], ""
    kinds = {"float": "<f4", "uchar": "u1", "int": "<i4", "double": "<f8"}
    for line in lines:
        if line.startswith("element"):
            own = line.split()[1]
        elif line.startswith("property") and own == "vertex":
            fields.append((line.split()[2], kinds[line.split()[1]]))
    if "format ascii 1.0" in lines:
        rows = body.decode().splitlines()
        corners = np.array([row.split()[:3] for row in rows[: counts["vertex"]]], float)
        faces = np.array([row.split()[1:4] for row in rows[counts["vertex"] :][: counts["face"]]], int)
        return corners, faces
    table = np.frombuffer(body, np.dtype(fields), counts["vertex"])
    faces = np.frombuffer(body, np.dtype([("count", "u1"), ("corners", "<i4", 3)]), counts["face"], table.nbytes)
    return np.stack([table[axis] for axis in "xyz"], 1).astype(float), faces["corners"].astype(int)


def spread(corners: Array, faces: Array) -> Array:
    """Places on a surface, as many on each part as it is large."""
    a, b, c = (corners[faces[:, corner]] for corner in range(3))
    areas = np.linalg.norm(np.cross(b - a, c - a), axis=1)
    random = np.random.default_rng(0)
    chosen = random.choice(len(faces), PLACES, p=areas / areas.sum())
    u, v = random.random((2, PLACES, 1))
    over = u + v > 1
    u, v = np.where(over, 1 - u, u), np.where(over, 1 - v, v)
    return a[chosen] + u * (b - a)[chosen] + v * (c - a)[chosen]


def parts(made: Made) -> tuple[list[Json], list[Json]]:
    """Industrial parts: one photograph of each, and rounds of two of them. A photograph is cut so that its optical axis goes through its middle, to half a pixel."""
    train, single, rounds = f"{TLESS}/tless_train_primesense.zip", [], []
    with archive(f"{TLESS}/tless_models.zip") as models, archive(train) as packed:
        for part in PARTS:
            model = models.read(f"models_reconst/obj_{part:06d}.ply")
            corners, faces = scanned(model)
            made.files[f"{FOLDER}/part-{part}.f32"] = spread(corners, faces).astype("<f4").tobytes()
            size = float((corners.max(0) - corners.min(0)).max())
            folder = f"train_primesense/{part:06d}"
            cameras, poses = (json.loads(packed.read(f"{folder}/{name}.json")) for name in ("scene_camera", "scene_gt"))
            answer = {"what": "mask, pose, and scanned model", "publisher": "https://cmp.felk.cvut.cz/t-less/", "author": "Tomáš Hodaň and others", "licence": "CC-BY-4.0", "source": f"{TLESS}/tless_models.zip", "member": f"models_reconst/obj_{part:06d}.ply", "source_sha256": digest(model)}
            focal = 0.0
            for turn, at in enumerate(RING[::EACH] if part in ROUND else RING[:1]):
                own = cameras[str(at)]["cam_K"]
                focal = (own[0] + own[4]) / 2
                left, top = (round(middle + 0.5 - WINDOW / 2) for middle in (own[2], own[5]))
                source = packed.read(f"{folder}/rgb/{at:06d}.png")
                cut = np.s_[top : top + WINDOW, left : left + WINDOW]
                name = f"part-{part}-{turn:02d}"
                made.png(f"{name}-mask.png", picture(packed.read(f"{folder}/mask/{at:06d}_000000.png"), cv2.IMREAD_GRAYSCALE)[cut])
                made.photo(f"{name}.png", picture(source)[cut], source, {"crop": [left, top, left + WINDOW, top + WINDOW]}, publisher="https://cmp.felk.cvut.cz/t-less/", author="Tomáš Hodaň and others", licence="CC-BY-4.0", title=f"T-LESS, object {part}, training image {at}", source=train, member=f"{folder}/rgb/{at:06d}.png", answer=answer)
                if turn == 0:
                    pose = poses[str(at)][0]
                    single.append({"kind": "photograph", "photo": f"{FOLDER}/{name}.png", "mask": f"{FOLDER}/{name}-mask.png", "focal": round(focal, 3), "scan": {"places": f"{FOLDER}/part-{part}.f32", "rotation": pose["cam_R_m2c"], "translation": pose["cam_t_m2c"]}})
            if part in ROUND:
                rounds.append({"kind": "walk", "photos": f"{FOLDER}/part-{part}", "views": len(RING[::EACH]), "focal": round(focal, 3), "places": f"{FOLDER}/part-{part}.f32", "size": round(size, 1)})
    return single, rounds


def ball(made: Made) -> Json:
    """Photographs of a basketball from one place, each under one light, with the ball that its outline fits."""
    shown = picture(fetched(f"{BALL}/output/obj_masks/{CAMERA}.png"), cv2.IMREAD_GRAYSCALE) > 0
    frames: Json = {}
    for name in ("train", "test"):
        frames |= json.loads(fetched(f"{BALL}/output/transforms_{name}.json"))["frames"]
    height, width = shown.shape
    focal = width / 2 / np.tan(frames[CAMERA]["camera_angle_x"] / 2)
    outline = max(cv2.findContours(shown.astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)[0], key=len)[:, 0] + 0.5
    rays = np.column_stack([(outline - np.array([width, height]) / 2) / focal, np.ones(len(outline))])
    rays /= np.linalg.norm(rays, axis=1, keepdims=True)
    # The rays that touch a ball form a cone around the one through its middle: each has the same product with that direction. The stand hides a part of the outline, whose rays are left out.
    kept = np.ones(len(rays), bool)
    axis = np.zeros(3)
    for _ in range(10):
        axis = np.linalg.lstsq(rays[kept], np.ones(int(kept.sum())), rcond=None)[0]
        far = np.abs(rays @ axis - 1)
        kept = far < 3 * np.median(far)
    middle, edge = axis / np.linalg.norm(axis), float(np.arccos(1 / np.linalg.norm(axis)))
    lines, columns = np.nonzero(shown)
    top, left = int(lines.min()), int(columns.min())
    rows, wide = (int(np.ptp(own)) // SMALLER * SMALLER for own in (lines, columns))
    cut, size = np.s_[top : top + rows, left : left + wide], (wide // SMALLER, rows // SMALLER)
    made.png("ball-mask.png", cv2.resize(shown[cut].astype(np.uint8) * 255, size, interpolation=cv2.INTER_AREA) // 255 * 255)
    for index, light in enumerate(LIGHTS):
        address = f"{BALL}/Lights/{light:03d}/raw_undistorted/{CAMERA}.jpg"
        source = fetched(address)
        made.photo(f"ball-{index:02d}.png", cv2.resize(picture(source)[cut], size, interpolation=cv2.INTER_AREA), source, {"crop": [left, top, left + wide, top + rows], "reduced_by": SMALLER}, publisher="https://oppo-us-research.github.io/OpenIllumination", author="Isabella Liu, Linghao Chen, and others", licence="CC-BY-4.0", title=f"OpenIllumination, basketball, camera {CAMERA}, light {light}", source=address)
    corner = [round((start - full / 2) / focal, 9) for start, full in ((left, width), (top, height))]
    return {"kind": "ball", "photos": f"{FOLDER}/ball", "lights": len(LIGHTS), "mask": f"{FOLDER}/ball-mask.png", "corner": corner, "step": round(SMALLER / focal, 9), "middle": [round(float(own), 9) for own in middle], "edge": round(edge, 9)}


def build() -> tuple[Made, dict[str, list[Json]]]:
    """Every file with the fixtures of each slot."""
    made = Made()
    objects(made)
    single, rounds = parts(made)
    shown = lambda name: {"kind": "photograph", "photo": f"{FOLDER}/{name}.png", "mask": f"{FOLDER}/{name}-mask.png"}
    return made, {
        "automatic-masking": [shown(name) for name in AUTOMATIC],
        "click-guided-masking": [{**shown(name), "clicks": [0.9, 0.1, -0.1]} for name in CLICKED],
        "single-image": single,
        "relief": [ball(made)],
        "dense": rounds,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--write", action="store_true")
    arguments = parser.parse_args()
    made, slots = build()
    listed = json.loads(PHOTOS.read_text(encoding="utf-8"))
    others = [entry for entry in listed["photographs"] if not entry["file"].startswith(FOLDER)]
    benchmark = json.loads(BENCHMARK.read_text(encoding="utf-8"))
    fixtures = PHOTOS.parent
    if arguments.check:
        wrong = [f"{name} is not what its source gives" for name, data in made.files.items() if not (fixtures / name).is_file() or (fixtures / name).read_bytes() != data]
        wrong += [f"{path.name} has no source" for path in sorted((fixtures / FOLDER).iterdir()) if f"{FOLDER}/{path.name}" not in made.files]
        wrong += ["PHOTOS.json differs"] if listed["photographs"] != [*others, *made.entries] else []
        wrong += [f"the photographs of {slot} differ in benchmark.json" for slot, own in slots.items() if benchmark["slots"][slot]["photographs"] != own]
        print("\n".join(wrong), end="\n" if wrong else "")
        return 1 if wrong else 0
    (fixtures / FOLDER).mkdir(parents=True, exist_ok=True)
    for name, data in made.files.items():
        (fixtures / name).write_bytes(data)
    listed["photographs"] = [*others, *made.entries]
    PHOTOS.write_text(json.dumps(listed, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    for slot, own in slots.items():
        benchmark["slots"][slot]["photographs"] = own
    BENCHMARK.write_text(json.dumps(benchmark, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
