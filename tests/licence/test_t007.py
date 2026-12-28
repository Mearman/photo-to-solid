"""The suite `licence` of T-007."""

from __future__ import annotations

import hashlib
import json
import shutil
import tarfile
import tempfile
import unittest
from pathlib import Path

from tests.licence.bundles import MANIFEST, TARGETS, bundle, files, judge

# The exact kernel of each target, by its entry.
KERNELS = {target: "replicad-opencascadejs" if target == "pwa" else "occt" for target in TARGETS}
# The rules on a weak-copyleft module: that a user can replace it, that no other job loads it, and that its bundle is complete.
RULES = ("A-016: ", "A-044: ", "A-097: ")


def entries() -> dict[str, dict[str, object]]:
    """The entries of the manifest by name."""
    return {entry["name"]: entry for entry in json.loads(MANIFEST.read_text(encoding="utf-8"))["entries"]}


def lacking(target: str, folder: Path) -> list[str]:
    """What the bundle of a target lacks of what A-044 asks for its exact kernel."""
    name = KERNELS[target]
    module = entries()[name]["module"]
    assert isinstance(module, dict)
    listed, own = files(folder), f"licences/{name}/"
    if name not in listed.values():
        return [f"{target} ships no {name}"]
    wanted = [f"{own}{part}" for part in ("LICENSE", "COPYRIGHT", "EXCEPTION.txt")]
    wanted += [module["terms"], module["source"]["archive"], *module["source"]["build_scripts"], *module["source"]["patches"], *module["replace"][target]["files"]]
    if "script" in module["replace"][target]:
        wanted.append(module["replace"][target]["script"])
    return [path for path in wanted if path not in listed or not (folder / path).stat().st_size]


def judged(folder: Path, target: str) -> list[str]:
    """What the licence gate says against the exact kernel of a bundle."""
    name = KERNELS[target]
    return [line for line in judge(folder)[1] if line.startswith(RULES) and (f" {name}: " in line or f" {name}/" in line)]


def copied(folder: Path, name: str) -> Path:
    """A copy of a bundle that a test may change."""
    copy = Path(name, folder.name)
    shutil.copytree(folder, copy)
    return copy


def relisted(copy: Path, change: dict[str, str | None]) -> None:
    """Take files out of the listing of a copy, or add them with the entry that is given."""
    listing = json.loads((copy / "bundle.json").read_text(encoding="utf-8"))
    listing["files"] = [file for file in listing["files"] if file["path"] not in change]
    listing["files"] += [{"path": path, "sha256": hashlib.sha256((copy / path).read_bytes()).hexdigest(), "entry": entry} for path, entry in change.items() if entry is not None]
    (copy / "bundle.json").write_text(json.dumps(listing), encoding="utf-8")


class ExactKernelLicences(unittest.TestCase):
    """What every bundle holds of its exact kernel."""

    def test_exact_kernels(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertEqual(lacking(target, folder), [])
                self.assertEqual(judged(folder, target), [])
                module = entries()[KERNELS[target]]["module"]
                assert isinstance(module, dict)
                # The source is OCCT's own, and nothing but an archive that opens counts as one.
                with tarfile.open(folder / module["source"]["archive"]) as packed:
                    names = packed.getnames()
                self.assertTrue(any("OCCT" in name or "b8f597c677811d1f9f4d8a97f5ae2825c0353a42" in name for name in names), names[:5])
        # A bundle without the text of the exception, and one without the source, are refused.
        target = TARGETS[0]
        name = KERNELS[target]
        for path in (f"licences/{name}/EXCEPTION.txt", f"licences/{name}/SOURCE/source.tar.gz"):
            with self.subTest(path), tempfile.TemporaryDirectory() as scratch:
                copy = copied(bundle(target), scratch)
                (copy / path).unlink()
                relisted(copy, {path: None})
                self.assertEqual(lacking(target, copy), [path])
                self.assertNotEqual(judged(copy, target), [])

    def test_excluded_tools(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertIn(KERNELS[target], files(folder).values())
                self.assertEqual([line for line in judge(folder)[1] if line.startswith("A-062: ")], [])
        # One that is slipped in beside the kernel is found.
        with tempfile.TemporaryDirectory() as scratch:
            copy = copied(bundle(TARGETS[0]), scratch)
            tool = "photo-to-solid/cadquery.js"
            (copy / tool).write_text("export default 1;\n", encoding="utf-8")
            relisted(copy, {tool: "cadquery"})
            self.assertTrue(any("cadquery" in line for line in judge(copy)[1] if line.startswith("A-062: ")))


if __name__ == "__main__":
    unittest.main()
