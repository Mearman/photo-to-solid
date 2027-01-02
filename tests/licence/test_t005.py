"""The suite `licence` of T-005: the image decoders of A-163 in every target's bundle."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from tests.licence.bundles import MANIFEST, TARGETS, bundle, files, judge

DECODERS = {"zune-jpeg", "png", "image-webp"}
# Packages that read images of any encoding, by the start of their name. A new one belongs here or in DECODERS.
IMAGE_PACKAGES = (
    "avif", "dav1d", "exr", "gif", "heif", "image", "jpeg", "jpegxl", "jxl", "kamadak", "libavif", "libheif", "libjpeg", "libpng", "libwebp", "lodepng", "mozjpeg",
    "png", "qoi", "rav1d", "ravif", "spng", "stb", "tiff", "turbojpeg", "webp", "zune",
)  # fmt: skip
# Beside its decoders, the zune family has a crate of readers and options that all of them share.
SHARED = {"zune-core"}


def linked(folder: Path) -> set[str]:
    """The packages that the crates of the bundle link, from what Cargo resolved for its target."""
    metadata = json.loads((folder / "evidence/cargo-metadata.json").read_text(encoding="utf-8"))
    names = {package["id"]: package["name"] for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    shipped = {Path(path).parts[1] for path, entry in files(folder).items() if entry == "photo-to-solid"}
    waiting = [identifier for identifier, name in names.items() if name in shipped and "path+" in identifier]
    seen: set[str] = set()
    while waiting:
        identifier = waiting.pop()
        if identifier not in seen:
            seen.add(identifier)
            waiting += [edge["pkg"] for edge in nodes[identifier]["deps"] if any(kind["kind"] is None for kind in edge["dep_kinds"])]
    return {names[identifier] for identifier in seen}


def image_packages(names: set[str]) -> set[str]:
    return {name for name in names if name.startswith(IMAGE_PACKAGES)} - SHARED


class Decoders(unittest.TestCase):
    """What every bundle holds to decode images."""

    def test_decoders(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertTrue(any("ingestion-calibration" in path for path in files(folder)), sorted(files(folder)))
                self.assertEqual(image_packages(linked(folder)), DECODERS)
                status, lines = judge(folder)
                self.assertEqual(status, 0, "\n".join(lines[:40]))
                # A decoder without its entry fails, and so does one whose terms nobody cleared.
                for decoder in sorted(DECODERS):
                    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
                    manifest["entries"] = [entry for entry in manifest["entries"] if entry["name"] != decoder]
                    with tempfile.TemporaryDirectory() as scratch:
                        changed = Path(scratch, "deps.json")
                        changed.write_text(json.dumps(manifest), encoding="utf-8")
                        self.assertIn(f"pkg:cargo/{decoder}@", "\n".join(judge(folder, changed)[1]))


if __name__ == "__main__":
    unittest.main()
