"""The suite `licence` of T-006."""

from __future__ import annotations

import hashlib
import json
import shutil
import tempfile
import unittest
from pathlib import Path

from tests.licence.bundles import MANIFEST, TARGETS, bundle, files, judge, refusals

# A function that only the library itself defines, by the native library.
LIBRARIES = {"manifold": ("manifold-adapter", b"manifold_of_meshgl64"), "Clipper2": ("clipper-adapter", b"InflatePaths64")}
MODULES = ("manifold-3d", "clipper2-wasm")


def holds_kernels(target: str, folder: Path) -> list[str]:
    """The kernels that a bundle lacks."""
    listed = files(folder)
    if target == "pwa":
        entries = {entry["name"]: entry for entry in json.loads(MANIFEST.read_text(encoding="utf-8"))["entries"]}
        pins = [(module, file) for module in MODULES for file in entries[module]["files"]]
        held = {path: hashlib.sha256((folder / path).read_bytes()).hexdigest() for path in listed}
        return [f"{module}/{file['path']}" for module, file in pins if held.get(f"{module}/{file['path']}") != file["sha256"]]
    lacking = []
    for library, (crate, symbol) in LIBRARIES.items():
        built = [folder / path for path in listed if path.startswith(f"photo-to-solid/{crate}/")]
        if not any(symbol in path.read_bytes() for path in built):
            lacking.append(library)
    return lacking


class SolidEngineLicences(unittest.TestCase):
    """What every bundle holds of the solid engine."""

    def test_real_bundle(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertEqual(holds_kernels(target, folder), [])
                self.assertEqual(refusals(judge(folder)[1]), [])
        # An excluded tool that is slipped into a copy has to be found.
        with tempfile.TemporaryDirectory() as name:
            copy = Path(name, TARGETS[0])
            shutil.copytree(bundle(TARGETS[0]), copy)
            tool = copy / "photo-to-solid/imagetracerjs.js"
            tool.write_text("export default 1;\n", encoding="utf-8")
            listing = json.loads((copy / "bundle.json").read_text(encoding="utf-8"))
            listing["files"].append({"path": "photo-to-solid/imagetracerjs.js", "sha256": hashlib.sha256(tool.read_bytes()).hexdigest(), "entry": "imagetracerjs"})
            (copy / "bundle.json").write_text(json.dumps(listing), encoding="utf-8")
            status, lines = judge(copy)
            self.assertEqual(status, 1)
            self.assertTrue(any("imagetracerjs" in line for line in lines), lines[:20])

    # Only the system that builds the browser bundle has the tools to rebuild its modules.
    if "pwa" in TARGETS:

        def test_browser_kernels(self) -> None:
            folder = bundle("pwa")
            self.assertEqual(holds_kernels("pwa", folder), [])
            entries = {entry["name"]: entry for entry in json.loads(MANIFEST.read_text(encoding="utf-8"))["entries"]}
            for module in MODULES:
                # A file that the recipe leaves out would not be compared with what the build gives.
                self.assertEqual(set(entries[module]["prebuilt"]["products"]), {file["path"] for file in entries[module]["files"]})
            self.assertEqual(refusals(judge(folder)[1]), [])


if __name__ == "__main__":
    unittest.main()
