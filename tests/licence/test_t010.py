"""The suite `licence` of T-010: every target's bundle, with its application, under the gate."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))

import parity  # noqa: E402
from tests.licence.bundles import MANIFEST, ROOT, SUMMARY, TARGETS, bundle, files, judge
from tests.licence.test_t007 import KERNELS, copied, entries, lacking, relisted

# The entry of the application's own code.
OWN = "photo-to-solid"
MPL = "MPL-2.0"


def violations(folder: Path, manifest: Path = MANIFEST) -> list[str]:
    """Everything the gate has against a bundle. The application is built now, so nothing is passed over."""
    return [line for line in judge(folder, manifest)[1] if not SUMMARY.match(line)]


def listing(folder: Path) -> dict[str, object]:
    """What a bundle says of itself."""
    held: dict[str, object] = json.loads((folder / "bundle.json").read_text(encoding="utf-8"))
    return held


def run(*arguments: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run([sys.executable, *arguments], cwd=ROOT, capture_output=True, text=True, encoding="utf-8")


def texts_of(folder: Path) -> set[str]:
    """The entries whose licence text a bundle holds."""
    return {path.split("/")[1] for path in files(folder) if path.startswith("licences/") and path.rsplit("/", 1)[1].startswith("LICENSE")}


class ShippedBundleLicences(unittest.TestCase):
    """What the bundles of the applications hold and leave out."""

    def test_every_shipped_bundle(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertEqual(parity.lacked(folder), [])
                self.assertEqual(violations(folder), [])
                # An entry that nothing in the bundle shows is named.
                with tempfile.TemporaryDirectory() as scratch:
                    copy = copied(folder, scratch)
                    held = listing(copy)
                    held["absent"] = [*held["absent"], "no-such-entry"]
                    (copy / "bundle.json").write_text(json.dumps(held), encoding="utf-8")
                    self.assertIn("no-such-entry", parity.lacked(copy))

    def test_research_bundle(self) -> None:
        # A research build takes the place of the shipped bundle of its target, which is built again for whoever asks next.
        self.addCleanup(bundle.cache_clear)
        with tempfile.TemporaryDirectory() as name:
            effective = Path(name, "effective.json")
            made = run("scripts/check_licences.py", "--manifest", str(MANIFEST), "--profile", "research", "--manifest-only", "--effective-manifest", str(effective))
            self.assertEqual(made.returncode, 0, made.stdout + made.stderr)
            for target in TARGETS:
                with self.subTest(target):
                    built = run("scripts/build_dist.py", target, "--manifest", str(effective), "--profile", "research")
                    self.assertEqual(built.returncode, 0, built.stdout + built.stderr)
                    folder = ROOT / "dist" / target
                    research = run("scripts/check_licences.py", "--manifest", str(MANIFEST), "--profile", "research", "--bundle", str(folder))
                    self.assertEqual(research.returncode, 0, research.stdout + research.stderr)
                    shipped = run("scripts/check_licences.py", "--manifest", str(MANIFEST), "--bundle", str(folder))
                    self.assertEqual(shipped.returncode, 1, shipped.stdout + shipped.stderr)

    def test_compliance_bundles(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertEqual(lacking(target, folder), [])
                self.assertEqual(violations(folder), [])
                # Without the licence text of its exact kernel the bundle is refused.
                name = KERNELS[target]
                self.assertIn(name, texts_of(folder))
                with tempfile.TemporaryDirectory() as scratch:
                    copy = copied(folder, scratch)
                    (copy / "licences" / name / "LICENSE").unlink()
                    relisted(copy, {f"licences/{name}/LICENSE": None})
                    self.assertNotEqual(violations(copy), [])

    def test_mpl_per_target(self) -> None:
        manifest = entries()
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertEqual([line for line in violations(folder) if line.startswith("A-098: ")], [])
                built_in = set(files(folder).values())
                self.assertEqual({name for name in built_in if MPL in str(manifest.get(name, {}).get("licence", ""))}, set())
                # An MPL file in what ships is refused as such.
                with tempfile.TemporaryDirectory() as scratch:
                    changed = json.loads(MANIFEST.read_text(encoding="utf-8"))
                    for entry in changed["entries"]:
                        if entry["name"] == KERNELS[target]:
                            entry["licence"] = MPL
                    path = Path(scratch, "deps.json")
                    path.write_text(json.dumps(changed), encoding="utf-8")
                    self.assertTrue(any(line.startswith(f"A-098: {KERNELS[target]}: ") for line in violations(folder, path)))


if __name__ == "__main__":
    unittest.main()
