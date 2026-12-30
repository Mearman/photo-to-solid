"""The suite `support` of T-010."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))

from build_digest import digest  # noqa: E402

# One file of each kind that A-120 names, and what the digest leaves out.
COVERED = {"crates/a/src/lib.rs": "source", "configs/limits.json": "configuration", "Cargo.lock": "lockfile", "rust-toolchain.toml": "toolchain", "reports/phase1_baseline.json": "report that the build reads"}
LEFT_OUT = ("configs/support_matrix.json", "RELEASE_NOTES.md", "reports/benchmark/a.json", "reports/verify/a.json")


class BuildDigest(unittest.TestCase):
    """`scripts/build_digest.py`."""

    def test_build_digest(self) -> None:
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            for path in (*COVERED, *LEFT_OUT):
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_text("one\n", encoding="utf-8")
            subprocess.run(["git", "init", "--quiet"], cwd=root, check=True)
            subprocess.run(["git", "add", "--all"], cwd=root, check=True)
            first = digest(root)
            for path, kind in COVERED.items():
                with self.subTest(kind):
                    (root / path).write_text("two\n", encoding="utf-8")
                    self.assertNotEqual(digest(root), first)
                    (root / path).write_text("one\n", encoding="utf-8")
                    self.assertEqual(digest(root), first)
            for path in LEFT_OUT:
                with self.subTest(path):
                    (root / path).write_text("two\n", encoding="utf-8")
                    self.assertEqual(digest(root), first)


if __name__ == "__main__":
    unittest.main()
