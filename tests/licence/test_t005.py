"""The suite `licence` of T-005: the image decoders of A-163 in every target's bundle."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TARGETS = ("pwa", "linux", "windows", "macos", "ios", "android")
MANIFEST = ROOT / "manifests/deps.json"
DECODERS = {"zune-jpeg", "png", "image-webp"}
# Packages that read images of any encoding, by the start of their name. A new one belongs here or in DECODERS.
IMAGE_PACKAGES = (
    "avif", "dav1d", "exr", "gif", "heif", "image", "jpeg", "jpegxl", "jxl", "kamadak", "libavif", "libheif", "libjpeg", "libpng", "libwebp", "lodepng", "mozjpeg",
    "png", "qoi", "rav1d", "ravif", "spng", "stb", "tiff", "turbojpeg", "webp", "zune",
)  # fmt: skip
# Beside its decoders, the zune family has a crate of readers and options that all of them share.
SHARED = {"zune-core"}


def run(*command: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(command, cwd=ROOT, capture_output=True, text=True, encoding="utf-8")


def linked(bundle: Path) -> set[str]:
    """The packages that the crates of the bundle link, from what Cargo resolved for its target."""
    metadata = json.loads((bundle / "evidence/cargo-metadata.json").read_text(encoding="utf-8"))
    names = {package["id"]: package["name"] for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    shipped = {Path(file["path"]).parts[1] for file in json.loads((bundle / "bundle.json").read_text(encoding="utf-8"))["files"] if file["entry"] == "photo-to-solid"}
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
    def judge(self, manifest: Path, bundle: Path) -> str:
        return run(sys.executable, "scripts/check_licences.py", "--manifest", str(manifest), "--bundle", str(bundle)).stdout

    def test_decoders(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                built = run("bash", "scripts/build_dist.sh", target)
                self.assertEqual(built.returncode, 0, built.stderr)
                bundle = ROOT / "dist" / target
                files = [file["path"] for file in json.loads((bundle / "bundle.json").read_text(encoding="utf-8"))["files"]]
                self.assertTrue(any("ingestion-calibration" in path for path in files), files)
                self.assertEqual(image_packages(linked(bundle)), DECODERS)
                self.assertEqual(self.judge(MANIFEST, bundle), "")
                # A decoder without its entry fails, and so does one whose terms nobody cleared.
                for decoder in sorted(DECODERS):
                    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
                    manifest["entries"] = [entry for entry in manifest["entries"] if entry["name"] != decoder]
                    with tempfile.TemporaryDirectory() as folder:
                        changed = Path(folder, "deps.json")
                        changed.write_text(json.dumps(manifest), encoding="utf-8")
                        self.assertIn(f"pkg:cargo/{decoder}@", self.judge(changed, bundle))


if __name__ == "__main__":
    unittest.main()
