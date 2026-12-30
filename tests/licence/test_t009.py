"""The suite `licence` of T-009: what the custom checkpoints come from, and which of them may ship."""

from __future__ import annotations

import copy
import json
import re
import sys
import unittest
from typing import Any

from tests.licence.bundles import MANIFEST, ROOT, TARGETS, bundle, judge, refusals

sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "training")]
import check_licences  # noqa: E402
import publish  # noqa: E402
import slot_status  # noqa: E402

Json = dict[str, Any]
REPORT = ROOT / "reports/custom_models.json"
LOCKFILES = ("training/requirements-prepare.txt", "training/requirements-train.txt")
# What each part of a lineage needs besides a clean territory verdict.
NEEDS = {"bases": ("territory", "commercial"), "teachers": ("territory", "commercial"), "datasets": ("territory",)}
GRANTS = ("commercial_use", "redistribution", "modification", "output_use", "worldwide", "irrevocable")
SLOTS_FILE = "photo-to-solid/weights/slots.json"


def read(path: Any) -> Json:
    found: Json = json.loads(path.read_text(encoding="utf-8"))
    return found


def ancestors(entry: Json, entries: dict[str, Json]) -> list[tuple[str, str]]:
    """The bases, teachers, and datasets that a checkpoint names itself, and those that the repository's own models among them name."""
    found = []
    for role in NEEDS:
        named = entry["lineage"][role]
        for name in named if isinstance(named, list) else []:
            found.append((role, name))
            if entries[name]["source"] == "training/":
                found += ancestors(entries[name], entries)
    return found


class CustomLicences(unittest.TestCase):
    """The stored checkpoints, their ancestors in the manifest, and the source that trains them."""

    def setUp(self) -> None:
        self.manifest, self.stored = read(MANIFEST), read(publish.STORED)
        self.merged = publish.merged(self.manifest, self.stored)
        self.entries = {str(entry["name"]): entry for entry in self.merged["entries"]}
        self.assertEqual({entry["name"] for entry in self.stored["entries"]}, set(publish.results.CHECKPOINTS))

    def test_custom_lineage(self) -> None:
        self.assertEqual(publish.refused(self.merged), [])
        for entry in self.stored["entries"]:
            with self.subTest(entry["name"]):
                self.assertEqual(entry["status"], "shipped")
                found = ancestors(entry, self.entries)
                self.assertTrue(any(role == "datasets" for role, _ in found))
                for role, name in found:
                    for part in NEEDS[role]:
                        self.assertEqual(slot_status.verdict(self.entries[name], part), "cleared", f"{name}: {part}")
        # The gate refuses a checkpoint as soon as one ancestor of any role is not cleared.
        for role, name in sorted({own for entry in self.stored["entries"] for own in ancestors(entry, self.entries)}):
            with self.subTest(role=role, name=name):
                spoiled = copy.deepcopy(self.merged)
                own = next(entry for entry in spoiled["entries"] if entry["name"] == name)
                own["clearance"][NEEDS[role][-1]] = {"verdict": "excluded", "term": "NonCommercial"}
                self.assertTrue(any(line for line in publish.refused(spoiled) if name in line))

    def test_custom_commercial(self) -> None:
        for entry in self.stored["entries"]:
            weights = [entry, *(self.entries[name] for role, name in ancestors(entry, self.entries) if role != "datasets")]
            for own in weights:
                with self.subTest(checkpoint=entry["name"], weight=own["name"]):
                    commercial = own["clearance"]["commercial"]
                    self.assertEqual(commercial["verdict"], "cleared")
                    self.assertEqual([right for right in GRANTS if commercial["grant"].get(right) is not True], [])
                    self.assertEqual(commercial["grant"]["caps"], [])
        # The source under training/ is the project's own, under its licence: no file states another one.
        licence = self.entries[publish.OWN_TERMS]["licence"]
        cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        self.assertIn(f'license = "{licence}"', cargo)
        foreign = re.compile(r"copyright|licen[cs]ed under|SPDX-License-Identifier", re.IGNORECASE)
        for path in sorted((ROOT / "training").glob("*")):
            if path.suffix in (".py", ".sh", ".sbatch"):
                self.assertIsNone(foreign.search(path.read_text(encoding="utf-8")), path.name)
        owners = {url: entry for entry in self.manifest["entries"] for url in entry.get("packages", [])}
        for lockfile in LOCKFILES:
            packages = list(check_licences.read_requirements((ROOT / lockfile).read_text(encoding="utf-8")))
            self.assertTrue(packages)
            for package in packages:
                with self.subTest(lockfile=lockfile, package=package):
                    self.assertIn(package, owners)
                    self.assertEqual(owners[package]["status"], "build-only")
                    self.assertEqual(slot_status.verdict(owners[package], "commercial"), "cleared")

    def test_only_promoted_shipped(self) -> None:
        report = read(REPORT)
        self.assertEqual(publish.unpromoted(self.manifest, self.stored, report, set()), [])
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertEqual(refusals(judge(folder)[1]), [])
                held = {file["sha256"] for file in read(folder / "bundle.json")["files"]} | {weight["id"] for weight in read(folder / SLOTS_FILE)["shipped"]}
                self.assertEqual(publish.unpromoted(self.manifest, self.stored, report, held), [])
        # Each way to ship one that is not promoted is found, and a promoted one with the same digest passes.
        entry = self.stored["entries"][0]
        name, digest = entry["name"], publish.checkpoint_digest(entry)
        promoted, dropped = ({"checkpoints": {digest: {"status": status}}} for status in ("promoted", "not promoted"))
        ships = {"entries": [entry]}
        other = copy.deepcopy(entry)
        other["files"][0]["sha256"] = "0" * 64
        weight = entry["files"][0]["sha256"]
        find = lambda manifest, report, held: publish.unpromoted(manifest, {"entries": [entry]}, report, held)
        self.assertEqual(find(ships, promoted, {name, weight}), [])
        for manifest, told, held in ((ships, dropped, set()), (ships, {"checkpoints": {}}, set()), ({"entries": [other]}, promoted, set()), ({"entries": []}, dropped, {name}), ({"entries": []}, dropped, {weight})):
            self.assertEqual(find(manifest, told, held), [name])


if __name__ == "__main__":
    unittest.main()
