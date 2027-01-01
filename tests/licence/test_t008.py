"""The suite `licence` of T-008: which weights may ship, and what the manifest records of each."""

from __future__ import annotations

import copy
import json
import re
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

from tests.licence.bundles import MANIFEST, ROOT, TARGETS, bundle, files, judge, refusals

sys.path.insert(0, str(ROOT / "scripts"))
import build_dist  # noqa: E402
import check_licences  # noqa: E402
import slot_status  # noqa: E402

DATASETS = ROOT / "tests/fixtures/weights/datasets.json"
COMPONENTS = ROOT / "tests/fixtures/licences/architecture_components.json"
SLOTS_FILE = "photo-to-solid/weights/slots.json"
ANCHOR_FILE = "photo-to-solid/weights/anchor.json"
GRANTS = ("commercial_use", "redistribution", "modification", "output_use", "worldwide", "irrevocable")
DIGEST = re.compile(r"[0-9a-f]{64}")

Entry = dict[str, object]


def manifest() -> list[Entry]:
    return slot_status.entries(MANIFEST)


def table_weights() -> list[str]:
    """Every weight of the Phase 1 component table, optional and user-selected ones included."""
    return [name for _, weights in slot_status.SLOTS.values() for name in weights]


def by_name(listed: list[Entry]) -> dict[str, Entry]:
    return {str(entry["name"]): entry for entry in listed}


def ancestry(name: str, listed: dict[str, Entry]) -> set[str]:
    """The bases, teachers, and datasets behind a weight, transitively."""
    found: set[str] = set()
    lineage = listed[name].get("lineage")
    for role in ("bases", "teachers", "datasets"):
        own = lineage.get(role) if isinstance(lineage, dict) else None
        for ancestor in own if isinstance(own, list) else []:
            found |= {str(ancestor)} | ancestry(str(ancestor), listed)
    return found


def datasets(name: str, listed: dict[str, Entry]) -> set[str]:
    return {own for own in ancestry(name, listed) if listed[own]["kind"] == "dataset"}


def listed_restricted(claim: str) -> set[str]:
    """The entries that the architecture's list of a claim names, by the words of that list."""
    words = {
        "A-067": ("hunyuan3d", "flashvdm", "triposg", "llama-3.2-vision", "ultrashape-1.0", "spe3dup", "pixal3d"),
        "A-153": ("rmbg", "dust3r", "mast3r", "cad-recode", "cadrille", "da3-large-1.1"),
    }[claim]
    text = (ROOT / "ARCHITECTURE.md").read_text(encoding="utf-8").lower()
    section = text[text.index(f"- {claim.lower()}:") :].split("\n- a-", 1)[0]
    letters = re.sub(r"[^a-z0-9]", "", section)
    for word in words:
        if re.sub(r"[^a-z0-9]", "", word) not in letters:
            raise AssertionError(f"{claim} does not name {word}")
    return set(words)


class PhaseOneLicences(unittest.TestCase):
    """The weights of the Phase 1 component table in the manifest, the slot table, and the bundles."""

    def synthetic(self) -> tuple[list[Entry], dict[str, object], str]:
        """A copy of the manifest in which one weight of the table is a synthetic one that is cleared, and a report that keeps it."""
        entries = copy.deepcopy(manifest())
        listed = by_name(entries)
        cleared = copy.deepcopy(listed["websfm"]["clearance"])
        generator = {"name": "synthetic-values", "kind": "dataset", "source": "scripts/make_synthetic_weight.py", "targets": [], "status": "recorded", "reason": "not-chosen", "licence": "MIT", "clearance": copy.deepcopy(cleared)}
        base = {"name": "synthetic-base", "kind": "weight", "source": "scripts/make_synthetic_weight.py", "targets": [], "status": "recorded", "reason": "not-chosen", "licence": "MIT", "clearance": copy.deepcopy(cleared), "lineage": {"bases": {"none": "It is generated."}, "teachers": {"none": "It is generated."}, "datasets": ["synthetic-values"]}, "files": []}
        entries += [generator, base]
        weight = listed["ormbg"]
        weight["clearance"] = copy.deepcopy(cleared)
        weight["lineage"] = {"bases": ["synthetic-base"], "teachers": {"none": "A conversion."}, "datasets": ["synthetic-values"]}
        weight["converted"] = [{"precision": "int8", "weights": ["ormbg@int8"], "peak": 1 << 28, "files": [{"identifier": "ormbg@int8", "chunks": ["0" * 64]}]}]
        report: dict[str, object] = {"slots": {"automatic-masking": {"components": {"graph-cut-segmenter": {"score": 0.8}, "ormbg": {"score": 0.9}}}}}
        return entries, report, "ormbg"

    def test_phase1_lineage(self) -> None:
        entries, report = manifest(), slot_status.read_report(slot_status.REPORT)
        self.assertEqual(slot_status.faults(entries, report), [])
        listed = by_name(entries)
        for name in table_weights():
            if listed[name]["status"] == "shipped":
                self.assertEqual(slot_status.uncleared(name, listed), [], name)
        table = slot_status.table(entries, report)["shipped"]
        shipped = [weight["id"] for weight in table]
        anchor = {file["identifier"]: file["chunks"] for weight in table for form in weight["forms"] for file in form["files"]}
        self.assertEqual(shipped, [name for name in table_weights() if listed[name]["status"] == "shipped"])

        entries, report, name = self.synthetic()
        ships = lambda: [weight["id"] for weight in slot_status.table(entries, report)["shipped"]]
        self.assertEqual(ships(), [name])
        listed = by_name(entries)
        for part in (name, "synthetic-base", "synthetic-values"):
            with self.subTest(part):
                held = listed[part].pop("clearance")
                self.assertEqual(ships(), [])
                listed[part]["clearance"] = held
                self.assertEqual(ships(), [name])
        components = report["slots"]["automatic-masking"]["components"]  # type: ignore[index]
        for score in (None, 0.8, 0.5):
            with self.subTest(score=score):
                components["ormbg"] = {} if score is None else {"score": score}
                self.assertEqual(ships(), [])
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertEqual({SLOTS_FILE, ANCHOR_FILE} - set(files(folder)), set())
                held = json.loads((folder / SLOTS_FILE).read_text(encoding="utf-8"))
                self.assertEqual([weight["id"] for weight in held["shipped"]], shipped)
                # `signatures::trust_anchor` proves on one system that these digests are those of the published files, and here every other bundle holds the same.
                self.assertEqual(json.loads((folder / ANCHOR_FILE).read_text(encoding="utf-8")), {"weights": anchor})
                self.assertEqual(refusals(judge(folder)[1]), [])

    def test_parity_bar(self) -> None:
        entries, report, name = self.synthetic()
        by_name(entries)[name]["barred"] = ["metal"]
        schema = json.loads(check_licences.SCHEMA.read_text(encoding="utf-8"))
        errors = lambda barred: list(check_licences.schema_errors({"schema": 1, "entries": [{**by_name(manifest())[name], "barred": barred}]}, schema, schema, "deps.json"))
        self.assertEqual(errors(["metal"]), [])
        # A misspelt backend would bar nothing, and the CPU has to be left.
        for wrong in ("mtl", "cpu"):
            self.assertNotEqual(errors([wrong]), [], wrong)
        status = slot_status.wanted(entries, report)
        entries = [slot_status.corrected(entry, status[str(entry["name"])][0]) if entry["name"] in status else entry for entry in entries]
        # The weights and the slot table need no crate, so the project's entry names a file in place of its sources, and every target's bundle is built on each system.
        project = {**by_name(entries)["photo-to-solid"], "source": "LICENSE-MIT"}
        kept = [project, *(entry for entry in entries if entry["kind"] in ("weight", "dataset"))]
        with tempfile.TemporaryDirectory(prefix="parity-bar-") as held:
            changed, baseline = Path(held) / "deps.json", Path(held) / "baseline.json"
            changed.write_text(json.dumps({"schema": 1, "entries": kept}), encoding="utf-8")
            baseline.write_text(json.dumps(report), encoding="utf-8")
            for target in slot_status.TARGETS:
                # The other tests of this suite share the real bundles, which are put back.
                folder, aside = ROOT / "dist" / target, ROOT / "dist" / f"{target}.aside"
                if folder.exists():
                    folder.rename(aside)
                try:
                    with self.subTest(target):
                        build_dist.build(target, changed, "shipped", False, baseline)
                        shipped = json.loads((folder / SLOTS_FILE).read_text(encoding="utf-8"))["shipped"]
                        self.assertEqual({weight["id"]: weight["barred"] for weight in shipped}, {name: ["metal"]})
                finally:
                    shutil.rmtree(folder, ignore_errors=True)
                    if aside.exists():
                        aside.rename(folder)

    def test_phase1_commercial(self) -> None:
        listed = by_name(manifest())
        for name in table_weights():
            with self.subTest(name):
                self.assertEqual(slot_status.verdict(listed[name], "commercial"), "cleared")
                grant = listed[name]["clearance"]["commercial"]["grant"]  # type: ignore[index]
                self.assertEqual([right for right in GRANTS if grant.get(right) is not True], [])
                self.assertEqual(grant["caps"], [])

    def test_phase1_provenance(self) -> None:
        listed = by_name(manifest())
        expected = json.loads(DATASETS.read_text(encoding="utf-8"))
        self.assertEqual(set(expected), set(table_weights()))
        for name in table_weights():
            with self.subTest(name):
                sources = expected[name]
                self.assertTrue(all(own["stated_by"].startswith("https://") for own in sources))
                self.assertEqual(datasets(name, listed), {own["dataset"] for own in sources})
                for own in sources:
                    dataset = listed[own["dataset"]]
                    self.assertTrue(str(dataset.get("licence", "")).strip(), own["dataset"])
                    self.assertNotEqual(slot_status.verdict(dataset, "territory"), "missing")
        for entry in listed.values():
            if slot_status.verdict(entry, "territory") == "unknown":
                self.assertNotEqual(entry["status"], "shipped", entry["name"])

    def test_no_restricted_checkpoint(self) -> None:
        self.never_ships(listed_restricted("A-067"))

    def test_no_research_checkpoint(self) -> None:
        self.never_ships(listed_restricted("A-153"))

    def never_ships(self, names: set[str]) -> None:
        listed = by_name(manifest())
        self.assertEqual(names - set(listed), set())
        shipped = {name for name, entry in listed.items() if entry["status"] == "shipped"}
        self.assertEqual(shipped & names, set())
        for name in shipped:
            if listed[name]["kind"] == "weight":
                self.assertEqual(ancestry(name, listed) & names, set(), name)
        for slot, (weight_free, weights) in slot_status.SLOTS.items():
            self.assertEqual({weight_free, *weights} & names, set(), slot)

    def test_pinned_components(self) -> None:
        listed = by_name(manifest())
        for name in table_weights():
            with self.subTest(name):
                self.assertEqual(unpinned(listed[name]), [])
        self.assertEqual({"sam2.1-tiny-int8", "sam2.1-tiny-fp16", "sam2.1-tiny-q4f16"} - set(listed), set())
        # A weight without a precision, a digest, or a commit in its source is refused.
        for change in ({"precision": None}, {"sha256": "ab"}):
            spoiled = copy.deepcopy(listed["ormbg"])
            spoiled["files"][0] = {key: value for key, value in {**spoiled["files"][0], **change}.items() if value is not None}  # type: ignore[index]
            self.assertNotEqual(unpinned(spoiled), [])
        self.assertNotEqual(unpinned({**listed["ormbg"], "source": "https://huggingface.co/onnx-community/ormbg-ONNX"}), [])
        websfm = listed["websfm"]
        self.assertEqual(websfm["version"], "1.2.0")
        script = (ROOT / "scripts/measured_references.sh").read_text(encoding="utf-8")
        commit = str(websfm["source"]).rsplit("/", 1)[1]
        self.assertRegex(commit, r"^[0-9a-f]{40}$")
        self.assertIn(commit, script + (ROOT / "crates/measured-recon/PROVENANCE.md").read_text(encoding="utf-8"))
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                self.assertTrue(all(name in listed for name in files(folder).values()))


def unpinned(entry: Entry) -> list[str]:
    """What of a weight is not pinned by commit, precision, and digest (`A-149`). A list of the parts of a pack is no tensor and has no precision."""
    faults = []
    if not re.search(r"/tree/[0-9a-f]{40}(/|$)", str(entry["source"])):
        faults.append("its source names no commit")
    held = entry.get("files")
    if not isinstance(held, list) or not held:
        return [*faults, "it lists no file"]
    for file in held:
        if not DIGEST.fullmatch(str(file.get("sha256", ""))):
            faults.append(f"{file['path']} has no digest")
        if not Path(str(file["path"])).name.endswith(".json") and not file.get("precision"):
            faults.append(f"{file['path']} has no precision")
    return faults


if __name__ == "__main__":
    unittest.main()
