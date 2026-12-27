"""The suite `licence` of T-011."""

from __future__ import annotations

import json
import shutil
import tempfile
import unittest
from pathlib import Path

from tests.licence.bundles import ROOT, TARGETS, bundle, files, judge

CRATE = ROOT / "crates/measured-recon"
LICENCE = CRATE / "LICENSE-WEBSFM"
NOTICE = "licences/websfm/LICENSE"


def record_faults(crate: Path) -> list[str]:
    """What is wrong with the clean-room record of a crate's graph cut: a field that is missing or empty, a file that is missing, or a source file that the record omits."""
    record = json.loads((crate / "clean-room.json").read_text(encoding="utf-8"))
    faults = [f"{field} is empty" for field in ("component", "entry_point", "files", "sources") if not record.get(field)]
    if record.get("no_copyleft_source") is not True:
        faults.append("nothing confirms that no source was copyleft")
    faults += [f"source {number} has no {field}" for number, source in enumerate(record.get("sources", [])) for field in ("title", "url", "licence") if not str(source.get(field, "")).strip()]
    if faults:
        return faults
    folder = crate / Path(record["component"]).relative_to("crates/measured-recon")
    present = {path.relative_to(folder).as_posix() for path in folder.rglob("*") if path.is_file()}
    listed = set(record["files"])
    faults += [f"{name} is missing" for name in sorted(listed - present)]
    faults += [f"{name} is not in the record" for name in sorted(present - listed)]
    if record["entry_point"] not in listed & present:
        faults.append(f"the entry point {record['entry_point']} is not one of the files")
    return faults


class MeasuredReconstructionLicences(unittest.TestCase):
    """What every bundle holds of the port of WebSfM, and what is recorded of the graph cut."""

    def test_ported_code(self) -> None:
        for target in TARGETS:
            with self.subTest(target):
                folder = bundle(target)
                listed = files(folder)
                self.assertTrue([path for path in listed if path.startswith("photo-to-solid/measured-recon/")], "the bundle does not hold the port")
                self.assertEqual(listed.get(NOTICE), "websfm")
                self.assertEqual((folder / NOTICE).read_bytes(), LICENCE.read_bytes())
                status, lines = judge(folder)
                self.assertEqual(status, 0, "\n".join(lines[:40]))
        text = LICENCE.read_text(encoding="utf-8")
        self.assertIn("MIT License", text)
        self.assertIn("Copyright (c) 2026 Felix Dahle", text)
        # A bundle that lost the notice has to be found.
        with tempfile.TemporaryDirectory() as name:
            copy = Path(name, "pwa")
            shutil.copytree(bundle("pwa"), copy)
            (copy / NOTICE).unlink()
            listing = json.loads((copy / "bundle.json").read_text(encoding="utf-8"))
            listing["files"] = [file for file in listing["files"] if file["path"] != NOTICE]
            (copy / "bundle.json").write_text(json.dumps(listing), encoding="utf-8")
            status, lines = judge(copy)
            self.assertEqual(status, 1)
            self.assertTrue(any(line.startswith("A-044: websfm") for line in lines), lines[:20])

    def test_segmenter_record(self) -> None:
        self.assertEqual(record_faults(CRATE), [])
        record = json.loads((CRATE / "clean-room.json").read_text(encoding="utf-8"))
        spoiled = {f"an empty {field}": {**record, field: type(value)()} for field, value in record.items()}
        spoiled |= {f"a source without its {field}": {**record, "sources": [{**record["sources"][0], field: " "}, *record["sources"][1:]]} for field in record["sources"][0]}
        spoiled |= {
            "a missing file": {**record, "files": [*record["files"], "gone.rs"]},
            "an omitted source file": {**record, "files": [name for name in record["files"] if name != "flow.rs"]},
            "an omitted entry point": {**record, "files": [name for name in record["files"] if name != record["entry_point"]]},
            "an entry point that is not there": {**record, "entry_point": "main.rs"},
        }
        with tempfile.TemporaryDirectory() as name:
            crate = Path(name, "crate")
            shutil.copytree(CRATE / "src/segment", crate / "src/segment")
            for fault, content in spoiled.items():
                with self.subTest(fault):
                    (crate / "clean-room.json").write_text(json.dumps(content), encoding="utf-8")
                    self.assertNotEqual(record_faults(crate), [])
            (crate / "clean-room.json").write_text(json.dumps(record), encoding="utf-8")
            self.assertEqual(record_faults(crate), [])
            (crate / "src/segment/new.rs").write_text("", encoding="utf-8")
            self.assertEqual(record_faults(crate), ["new.rs is not in the record"])


if __name__ == "__main__":
    unittest.main()
