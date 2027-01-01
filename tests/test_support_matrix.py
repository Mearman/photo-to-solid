"""The suite `support` of T-010."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))

import offline_build  # noqa: E402
import parity  # noqa: E402
import publish  # noqa: E402
import support  # noqa: E402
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
            # A copy that holds the same files and is no repository has the same digest.
            with tempfile.TemporaryDirectory() as other:
                shutil.copytree(root, other, dirs_exist_ok=True, ignore=shutil.ignore_patterns(".git"))
                self.assertEqual(digest(Path(other)), first)
        self.assert_release_builds_need_only_what_is_covered()

    def assert_release_builds_need_only_what_is_covered(self) -> None:
        """A release build of each target of this environment, in a copy with an empty package cache and no network, lists the same files as the ordinary one, and fails without a file that it needs."""
        for target in {"linux": ("pwa", "linux", "android"), "win32": ("windows",), "darwin": ("macos", "ios")}[sys.platform]:
            with self.subTest(target), tempfile.TemporaryDirectory() as folder:
                subprocess.run([sys.executable, "scripts/build_dist.py", target], cwd=ROOT, check=True, capture_output=True)
                ordinary = sorted(item["path"] for item in json.loads((ROOT / "dist" / target / "bundle.json").read_text(encoding="utf-8"))["files"])
                built = offline_build.build(target, Path(folder, "copy"))
                self.assertEqual(built.returncode, 0, built.stderr[-4000:])
                listed = json.loads(Path(folder, "copy", "dist", target, "bundle.json").read_text(encoding="utf-8"))["files"]
                self.assertEqual(sorted(item["path"] for item in listed), ordinary)
                lacking = offline_build.build(target, Path(folder, "lacking"), leave_out="configs/limits.json")
                self.assertNotEqual(lacking.returncode, 0)


class Repository:
    """A scratch repository with the files that `scripts/support.py` reads and a key of its own that stands for a maintainer's."""

    def __init__(self, folder: str) -> None:
        self.root = Path(folder, "repository")
        self.key = Path(folder, "maintainer")
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(self.key)], check=True)
        public = self.key.with_suffix(".pub").read_text(encoding="utf-8")
        self.write("configs/signers", f'maintainer@example.invalid namespaces="git" {public}')
        self.write("tests/parity/notices.json", (ROOT / "tests/parity/notices.json").read_text(encoding="utf-8"))
        self.write(support.MATRIX, json.dumps({"records": [], "unverified": []}))
        self.write("crates/a/src/lib.rs", "one\n")
        self.git("init", "--quiet", "--initial-branch=main")
        for name, value in {"user.name": "Maintainer", "user.email": "maintainer@example.invalid", "commit.gpgsign": "false", "tag.gpgsign": "false", "core.autocrlf": "false"}.items():
            self.git("config", name, value)
        self.commit()

    def write(self, path: str, content: str) -> None:
        (self.root / path).parent.mkdir(parents=True, exist_ok=True)
        (self.root / path).write_text(content, encoding="utf-8", newline="\n")

    def git(self, *arguments: str) -> str:
        return subprocess.run(["git", *arguments], cwd=self.root, check=True, capture_output=True, text=True, encoding="utf-8").stdout

    def commit(self) -> str:
        self.git("add", "--all")
        self.git("commit", "--quiet", "--message", "change")
        return self.git("rev-parse", "HEAD").strip()

    def record(self, name: str, approve: bool = True, **changed: object) -> dict[str, object]:
        """Adds a record of a class that shows all that the class needs, apart from what `changed` states, and approves the commit."""
        required = support.classes(self.root)[name] if name in support.classes(self.root) else support.classes(self.root)["depth-sensor arkit"]
        record = {"class": name, "build_digest": digest(self.root), "host": "a synthetic device", "date": "2026-01-01", "passing_checks": sorted(required.checks), "emulated": False, "arch": required.architecture}
        record.update(changed)
        matrix = json.loads((self.root / support.MATRIX).read_text(encoding="utf-8"))
        matrix["records"].append(record)
        self.write(support.MATRIX, json.dumps(matrix))
        commit = self.commit()
        if approve:
            self.git("-c", "gpg.format=ssh", "-c", f"user.signingkey={self.key}", "tag", "--sign", "--message", "approved", f"approve/{commit}", commit)
        return record


class Classes(unittest.TestCase):
    """The committed matrix."""

    def test_classes_listed(self) -> None:
        self.assertEqual(support.unlisted(), [])
        known = support.classes()
        targets = json.loads((ROOT / "tests/parity/notices.json").read_text(encoding="utf-8"))["targets"]
        for target in targets:
            self.assertIn(f"target {target}", known)
        for name in ("accelerator vulkan linux aarch64", "accelerator coreml ios aarch64", "depth-sensor arcore", "distribution app-store-ios"):
            self.assertIn(name, known)
        with tempfile.TemporaryDirectory() as folder:
            world = Repository(folder)
            world.write(support.MATRIX, json.dumps({"records": [], "unverified": list(known)[1:]}))
            self.assertEqual(support.unlisted(world.root), [f"{next(iter(known))}: neither a record nor `unverified`"])


class Advertised(unittest.TestCase):
    """What the application and the release notes call supported."""

    def test_advertised_only_with_evidence(self) -> None:
        name = "target chromium@linux-ci"
        with tempfile.TemporaryDirectory() as folder:
            world = Repository(folder)
            self.assertEqual(support.statuses(world.root)["classes"][name], "unverified")
            refused = {"missing a check": {"passing_checks": []}, "stale": {"build_digest": "0" * 64}, "emulated": {"emulated": True}, "of another architecture": {"arch": "aarch64"}}
            for what, changed in refused.items():
                with self.subTest(what):
                    world.record(name, **changed)
                    self.assertEqual(support.statuses(world.root)["classes"][name], "unverified")
                    self.assertIn(f"| {name} | unverified |", support.release_notes(world.root))
            world.record(name, approve=False, host="unapproved")
            self.assertEqual(support.statuses(world.root)["classes"][name], "unverified")
            world.record(name)
            self.assertEqual(support.statuses(world.root)["classes"][name], "supported")
            self.assertIn(f"| {name} | supported |", support.release_notes(world.root))


class Publishing(unittest.TestCase):
    """What `scripts/publish.sh` refuses."""

    MANIFEST = {"entries": [{"name": "occt", "licence": "LGPL-2.1-only WITH OCCT-exception-1.0"}, {"name": "permissive-kernel", "licence": "MIT"}]}

    def refusals(self, distribution: str, entry: str, approved: list[dict[str, object]], profile: str = "shipped") -> list[str]:
        with tempfile.TemporaryDirectory() as folder:
            manifest = Path(folder, "deps.json")
            manifest.write_text(json.dumps(self.MANIFEST), encoding="utf-8")
            listing = {"target": publish.BUNDLES[distribution], "profile": profile, "digest": "d" * 64, "files": [{"path": f"{entry}/module", "entry": entry}]}
            return publish.refusals(distribution, listing, manifest, "d" * 64, approved, [])

    def test_research_unpublished(self) -> None:
        for distribution in publish.BUNDLES:
            with self.subTest(distribution):
                self.assertTrue(self.refusals(distribution, "permissive-kernel", [], profile="research"))
                self.assertEqual(self.refusals(distribution, "permissive-kernel", []), [])
        self.assert_a_refused_run_reaches_no_store()

    def test_store_signed(self) -> None:
        self.assertEqual(sorted(support.STORE_SIGNED + support.DIRECT), sorted(publish.BUNDLES))
        for distribution in support.STORE_SIGNED:
            review = {"class": f"distribution {distribution}", "build_digest": "d" * 64, "passing_checks": ["legal-review"], "emulated": False, "reviewer": "a qualified person", "items": ["occt"], "decision": support.DUTIES_MET}
            with self.subTest(distribution):
                self.assertTrue(self.refusals(distribution, "occt", []))
                self.assertTrue(self.refusals(distribution, "occt", [review | {"build_digest": "e" * 64}]))
                self.assertTrue(self.refusals(distribution, "occt", [review | {"decision": "duties not met"}]))
                self.assertEqual(self.refusals(distribution, "occt", [review]), [])
                self.assertEqual(self.refusals(distribution, "permissive-kernel", []), [])

    def assert_a_refused_run_reaches_no_store(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            dist = Path(folder, "dist")
            dist.mkdir()
            (dist / "bundle.json").write_text(json.dumps({"target": "pwa", "profile": "research", "digest": "", "files": []}), encoding="utf-8")
            received = Path(folder, "received")
            recorder = Path(folder, "recorder.py")
            recorder.write_text(f"#!{sys.executable}\nopen({str(received)!r}, 'w').close()\n", encoding="utf-8")
            recorder.chmod(0o755)
            for dry in ([], ["--dry-run"]):
                command = [sys.executable, str(ROOT / "scripts/publish.py"), "web", "--dist", str(dist), *dry]
                result = subprocess.run(command, env={**os.environ, "PHOTO_TO_SOLID_STORE": str(recorder)}, capture_output=True, text=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertFalse(received.exists())


class Matrix(unittest.TestCase):
    """`tests/parity/matrix.json`."""

    def test_matrix_complete(self) -> None:
        listed = parity.matrix(ROOT)
        notices = json.loads((ROOT / "tests/parity/notices.json").read_text(encoding="utf-8"))
        self.assertEqual(sorted(listed["targets"]), sorted(notices["targets"]))
        names = (ROOT / "crates/core-contracts/src/names.rs").read_text(encoding="utf-8")
        covered = {target: {what for fixture in parity.fixtures_of(listed, target) for what in fixture["covers"]} for target in listed["targets"]}
        wanted = []
        for enum in ("Capability", "Route", "JobMode", "ExportFormat", "SignalType", "JobState", "StageKind"):
            body = re.search(rf"\n    {enum} \{{(.*?)\n    \}}\n", names, re.S)
            assert body is not None, enum
            wanted += [f"{enum}:{value}" for value in re.findall(r'= "([^"]+)"', body.group(1))]
        cases = ("multi-view-parametric", "multi-view-hybrid", "printed-target-square", "printed-target-marker", "uncalibrated-input", "custom-printer-thresholds", "offline-use")
        wanted += [f"case:{case}" for case in cases]
        wanted += [f"baseline:{job}" for job in json.loads((ROOT / "configs/benchmark.json").read_text(encoding="utf-8"))["baseline"]]
        for target in listed["targets"]:
            own = [f"trigger:{trigger}" for trigger, stated in notices["triggers"].items() if target in stated["targets"]]
            with self.subTest(target):
                self.assertEqual(sorted(set([*wanted, *own]) - covered[target]), [])
                self.assertEqual(sorted(what for what in covered[target] if what.startswith("trigger:") and what not in own), [])



class Device(unittest.TestCase):
    """`scripts/device_evidence.sh`, on the Android Emulator and the iOS Simulator only."""

    @unittest.skipIf(sys.platform == "win32", "A-120 names the emulator of linux-ci and the simulator of macos-ci alone")
    def test_device_script(self) -> None:
        platform = "ios" if sys.platform == "darwin" else "android"
        start = "source scripts/ios_simulator.sh && start_simulator" if platform == "ios" else "source scripts/android_emulator.sh && start_emulator"
        with tempfile.TemporaryDirectory() as folder:
            written = Path(folder, "record.json")
            command = f'{start} && scripts/device_evidence.sh {platform} "{written}"'
            result = subprocess.run(["bash", "-c", command], cwd=ROOT, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            record = json.loads(written.read_text(encoding="utf-8"))
            self.assertLessEqual({"class", "build_digest", "host", "date", "passing_checks", "emulated", "arch"}, set(record))
            self.assertTrue(record["emulated"])
            self.assertNotIn(record["class"], support.supported(ROOT, [record], digest(ROOT)))


if __name__ == "__main__":
    unittest.main()
