#!/usr/bin/env python3
"""Find the corners of every stored target image with the reference detectors, the pinned OpenCV and AprilTag C library of the setup environment `linux-ci`.

`reference.py --write` stores them in `reference_corners.json`, and `reference.py` finds them again and compares. Neither detector is part of the application.

Each corner is stored in the coordinates of A-158, in which the centre of the first pixel is at (0.5, 0.5), and each marker's corners run clockwise from the top left of the upright marker. The AprilTag C library already counts that way, and lists its corners the other way round. So does OpenCV's refinement by lines, CORNER_REFINE_APRILTAG, which holds that library's edge fit. Its other refinements put the centre of the first pixel at (0, 0).
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import cv2
import numpy as np
from pupil_apriltags import Detector

HERE = Path(__file__).resolve().parent
STORED = HERE / "reference_corners.json"
LIMITS = json.loads((HERE.parents[2] / "configs/limits.json").read_text(encoding="utf-8"))
# Below this margin the library itself takes a square for noise.
MARGIN_MIN = 30.0

Marker = dict[str, object]


def aruco(image: np.ndarray) -> list[Marker]:
    parameters = cv2.aruco.DetectorParameters()
    parameters.cornerRefinementMethod = cv2.aruco.CORNER_REFINE_APRILTAG
    dictionary = cv2.aruco.getPredefinedDictionary(cv2.aruco.DICT_6X6_250)
    corners, identifiers, _ = cv2.aruco.ArucoDetector(dictionary, parameters).detectMarkers(image)
    if identifiers is None:
        return []
    return [marker("DICT_6X6_250", found, own[0]) for found, own in zip(identifiers.ravel(), corners)]


def apriltag(image: np.ndarray) -> list[Marker]:
    detector = Detector(families="tag36h11", quad_decimate=1.0)
    found = [tag for tag in detector.detect(image) if tag.hamming == 0 and tag.decision_margin >= MARGIN_MIN]
    # The binding frees a family before the detector that still refers to it, so the detector has to let go of its families first.
    detector.libc.apriltag_detector_clear_families(detector.tag_detector_ptr)
    return [marker("tag36h11", tag.tag_id, tag.corners[::-1]) for tag in found]


def marker(family: str, identifier: int, corners: np.ndarray) -> Marker:
    return {"family": family, "identifier": int(identifier), "corners": [[round(float(value), 3) for value in corner] for corner in corners]}


def detect(path: Path) -> list[Marker]:
    image = cv2.imread(str(path), cv2.IMREAD_GRAYSCALE)
    if image is None:
        raise SystemExit(f"{path}: not an image")
    found = aruco(image) + apriltag(image)
    return sorted(found, key=lambda own: (own["family"], own["identifier"], own["corners"]))


def main(arguments: list[str]) -> int:
    images = sorted((HERE / "images").glob("*.png"))
    found = {path.name: detect(path) for path in images}
    if arguments == ["--write"]:
        STORED.write_text(json.dumps(found, indent=1) + "\n", encoding="utf-8")
        return 0
    stored = json.loads(STORED.read_text(encoding="utf-8"))
    if not images or stored.keys() != found.keys():
        print("the stored corners are of other images")
        return 1
    limit = LIMITS["corner_error_max"]["value"]
    wrong = 0
    for name, markers in stored.items():
        own = found[name]
        same = len(markers) == len(own) and all(a["identifier"] == b["identifier"] and a["family"] == b["family"] for a, b in zip(markers, own))
        off = max((float(np.hypot(*(np.subtract(a["corners"], b["corners"]).T)).max()) for a, b in zip(markers, own)), default=0.0) if same else float("inf")
        if off > limit:
            print(f"{name}: the detectors find other corners, {off} pixels off")
            wrong += 1
    print(f"{sum(len(markers) for markers in found.values())} markers in {len(images)} images")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
