"""The self-test of `scripts/verify_task.py`, in a throwaway repository with throwaway keys.

A small task with one suite on a hosted and a private environment, one suite on the hosted one alone, a prefix that both share, and a suite in two browsers, each with a fault of its own, stands in for a task of PLAN.md. Each case changes that repository, runs both environments, collects the reports, and states what the collector must say. A case that expects nothing must pass.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Callable, Iterator
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import plan
import verify_task as verify

PLAN = """# Toy plan

### T-001 Toy task
depends: -
implements: A-001 A-002
verify: `python3 scripts/verify_task.py T-001` exits 0

| Suite | Command | Environments |
| --- | --- | --- |
| `sum` | `python3 scripts/toy_suite.py sum` | `linux-ci`, `mac-local` |
| `text` | `python3 scripts/toy_suite.py text` | `linux-ci` |
| `page` | `python3 scripts/toy_suite.py page` | Chromium and Firefox on `linux-ci` |

`host::` tests run in the `sum`, and `text` suites.

- A-001 `sum::adds`: two numbers add up; a word is refused. Fault: the numbers are joined as text.
- A-002 `host::known`: a file in `tests/fixtures/toy.json` is read.
- A-002 `text::either`, `sum::hosted`, the latter on `linux-ci` only: a second file is read.
- A-002 `page::draws`: each browser draws with what it has.
"""
SUITE = '''"""Run the tests of one toy suite and print their outcomes."""
import sys

sys.path.insert(0, "src")
import toy_tests

suite, failed, filtered = sys.argv[1], False, 0
for name, test in toy_tests.SUITES[suite].items():
    if test == "ignore":
        print(f"test {name} ... ignored")
        continue
    if test == "filter":
        filtered += 1
        continue
    try:
        test()
        print(f"test {name} ... ok")
    except Exception:
        failed = True
        print(f"test {name} ... FAILED")
print(f"test result: {'FAILED' if failed else 'ok'}. {filtered} filtered out; finished")
sys.exit(1 if failed else 0)
'''
CODE = '''"""The code under test."""


def add(left, right):
    if not isinstance(left, int):
        raise ValueError("not a number")
    return left + right


HOSTED = True
DRAWS = {"chromium": "gpu", "firefox": "cpu"}
'''
TESTS = '''"""The tests of the toy suites."""
import json
import os

import toy


def adds():
    assert toy.add(1, 2) == 3
    try:
        toy.add("1", 2)
    except ValueError:
        return
    raise AssertionError


def known():
    assert json.load(open("tests/fixtures/toy.json"))["known"]


def hosted():
    assert toy.HOSTED


def chromium():
    assert toy.DRAWS["chromium"] == "gpu"


def firefox():
    assert toy.DRAWS["firefox"] == "cpu"


SUITES = {
    "sum": {"sum::adds": adds, "host::known": known},
    "text": {"host::known": known, "text::either": hosted},
    "page": {"page::draws [chromium]": chromium, "page::draws [firefox]": firefox},
}
if os.environ["PHOTO_TO_SOLID_ENVIRONMENT"] == "linux-ci":
    SUITES["sum"]["sum::hosted"] = hosted
'''
SUM = "    return left + right\n"
GUARD = '    if not isinstance(left, int):\n        raise ValueError("not a number")\n'
PATCHES = {
    "T-001/sum/adds/1a.patch": ("src/toy.py", SUM, "    return left\n"),
    "T-001/sum/adds/2a.patch": ("src/toy.py", GUARD, ""),
    "T-001/sum/adds/3a.patch": ("src/toy.py", SUM, '    return f"{left}{right}"\n'),
    "T-001/host/known/1a.patch": ("tests/fixtures/toy.json", "true", "false"),
    "T-001/sum/hosted/1a.patch": ("src/toy.py", "HOSTED = True", "HOSTED = False"),
    "T-001/text/either/1a.patch": ("src/toy.py", "HOSTED = True", "HOSTED = False"),
    "T-001/page/draws/1a.patch": ("src/toy.py", '"gpu"', '"none"'),
    "T-001/page/draws/1b.patch": ("src/toy.py", '"cpu"', '"none"'),
}
SCOPES = {
    "T-001/page/draws/1a.patch": "Environments: linux-ci/chromium\n",
    "T-001/page/draws/1b.patch": "Environments: linux-ci/firefox\n",
}
MATRIX: dict[str, list[str]] = {"records": []}
MANIFEST = {"entries": [{"name": "sample", "status": "recorded"}]}
MAINTAINER, HOST, INTRUDER = "maintainer", "mac-local", "intruder"
# The key of another machine that reports for the same host.
SECOND = "second"


def run(folder: Path, *command: str) -> str:
    """Run a command that must succeed."""
    return subprocess.run(command, cwd=folder, check=True, capture_output=True, text=True).stdout


@dataclass
class FakeGitHub:
    """Workflow runs held in memory, in place of GitHub's API."""

    repository: str = "owner/toy"
    stored: list[dict[str, Any]] = field(default_factory=list)

    def add(self, report: verify.Report, suite: str, **changes: Any) -> None:
        """Store a report as the artefact on a suite of a run of the verify workflow at the report's commit."""
        run_ = {"head_sha": report["commit"], "path": verify.WORKFLOW, "repository": {"full_name": self.repository}, "head_repository": {"full_name": self.repository}} | changes
        ending = verify.part(changes.pop("share", None))
        named = f"reports-{report['environment']}-{report['task']}-{suite}{ending}/{report['task']}-{report['environment']}-{suite}{ending}.json"
        self.stored.insert(0, run_ | {"artefacts": {named: json.dumps(report).encode()}})

    def runs(self, commit: str) -> list[Any]:
        return self.stored

    def artefact(self, run: Any, name: str, file: str) -> bytes | None:
        content: bytes | None = run["artefacts"].get(f"{name}/{file}")
        return content


class World:
    """One case's clone of the toy repository, with its own remote."""

    def __init__(self, folder: Path, template: Path, keys: Path) -> None:
        self.remote, self.root, self.keys = folder / "remote.git", folder / "work", keys
        run(folder, "git", "clone", "--quiet", "--bare", str(template), str(self.remote))
        run(folder, "git", "clone", "--quiet", str(self.remote), str(self.root))
        run(self.root, "git", "checkout", "--quiet", "-b", "change")
        self.github = FakeGitHub()
        self.publish_key: Path | None = keys / HOST
        self.hosted: dict[str, Any] | None = {}
        self.command: list[str] = []
        self.per_job = verify.FAULTS_PER_JOB

    def write(self, path: str, text: str) -> None:
        """Write a file of the working tree."""
        (self.root / path).parent.mkdir(parents=True, exist_ok=True)
        (self.root / path).write_text(text, encoding="utf-8")

    def replace(self, path: str, old: str, new: str) -> None:
        """Replace text that a file must hold."""
        text = (self.root / path).read_text(encoding="utf-8")
        assert old in text, f"{path} does not hold {old!r}"
        self.write(path, text.replace(old, new))

    def commit(self) -> str:
        """Commit everything and return the commit."""
        run(self.root, "git", "add", "--all")
        run(self.root, "git", "commit", "--quiet", "--allow-empty", "-m", "change")
        return run(self.root, "git", "rev-parse", "HEAD").strip()

    def approve(self, key: str = MAINTAINER, commit: str = "HEAD", name: str | None = None) -> str:
        """Push a signed approval tag, for the current commit unless told otherwise."""
        target = run(self.root, "git", "rev-parse", commit).strip()
        tag = name or f"approve/{target}"
        signing = ("-c", "gpg.format=ssh", "-c", f"user.signingkey={self.keys / key}")
        run(self.root, "git", *signing, "tag", "--sign", "-m", "approved", tag, target)
        run(self.root, "git", "push", "--quiet", "origin", f"refs/tags/{tag}")
        return tag

    def judge(self) -> list[str]:
        """Run both environments, hand in their reports, and collect them, or only run the command that the case sets."""
        if self.command:
            result = subprocess.run(self.command, cwd=self.root, capture_output=True, text=True)
            return result.stdout.splitlines() if result.returncode else []
        task, _, entries = verify.load(self.root, "T-001")
        faults = verify.faults_of(self.root, task, entries)
        for environment, suite in (("linux-ci", "sum"), ("linux-ci", "text"), ("linux-ci", "page"), ("mac-local", None)):
            shares = [None] if suite is None else verify.shares_of(faults, task, verify.suites_in(task, environment, suite)[0], environment, self.per_job)
            for share in shares:
                try:
                    report = verify.run_environment(self.root, "T-001", environment, suite, share)
                except verify.Refused as refusal:
                    return [str(refusal), *verify.approval_problems(self.root)]
                if suite is not None:
                    if self.hosted is not None and suite != self.hosted.get("without") and share != self.hosted.get("without_share", ()):
                        self.github.add(report | self.hosted.get("report", {}), suite, share=share, **self.hosted.get("run", {}))
                elif self.publish_key is not None:
                    verify.publish(self.root, verify.write_report(self.root, report), report["commit"], self.publish_key)
        return verify.collect(self.root, "T-001", self.github, self.per_job)


CASES: dict[str, tuple[Callable[[World], None], str | None]] = {}


def case(expected: str | None) -> Callable[[Callable[[World], None]], Callable[[World], None]]:
    """Register a case under its function's name. `expected` is part of what the collector must say, or None where it must pass."""

    def register(function: Callable[[World], None]) -> Callable[[World], None]:
        CASES[function.__name__] = (function, expected)
        return function

    return register


@case(None)
def unchanged_checks_pass(world: World) -> None:
    world.write("src/more.py", "# Code is no check.\n")
    world.commit()


@case("sum::adds [native] is absent from the suite sum")
def removed_test(world: World) -> None:
    world.replace("src/toy_tests.py", '"sum::adds": adds, ', "")
    world.commit()


@case("sum::adds [native] ignored")
def ignored_test(world: World) -> None:
    world.replace("src/toy_tests.py", '"sum::adds": adds', '"sum::adds": "ignore"')
    world.commit()


@case("(filtered out) [native] ignored")
def filtered_test(world: World) -> None:
    world.replace("src/toy_tests.py", '"text": {', '"text": {"text::other": "filter", ')
    world.commit()


@case("sum::adds [native] is absent")
def skipped_suite(world: World) -> None:
    world.replace("src/toy_tests.py", '"sum": {"sum::adds": adds, "host::known": known}', '"sum": {}')
    world.commit()


@case("sum::adds [native] FAILED")
def failing_test(world: World) -> None:
    world.replace("src/toy.py", "left + right", "left - right")
    world.commit()


@case("linux-ci: the suite sum ended with exit 3")
def suite_that_fails_after_its_tests(world: World) -> None:
    world.replace("scripts/toy_suite.py", "sys.exit(1 if failed else 0)", "sys.exit(1 if failed else 3)")
    world.commit()
    world.approve()


@case("T-001/sum/adds/2a.patch: native FAILED")
def each_run_is_named_as_it_ends(world: World) -> None:
    world.replace("scripts/toy_suite.py", "sys.exit(1 if failed else 0)", "sys.exit(1 if failed else 3)")
    world.commit()
    world.command = [sys.executable, "scripts/verify_task.py", "T-001", "--env", "linux-ci"]


@case("linux-ci: the suite sum ended with exit 1")
def later_step_that_fails(world: World) -> None:
    world.replace("PLAN.md", "`python3 scripts/toy_suite.py sum`", "`python3 scripts/toy_suite.py sum`, then `false`")
    write_lists(world.root)
    world.commit()
    world.approve()


@case("adds [native] FAIL")
def failing_part_of_a_test(world: World) -> None:
    # Python's runner puts the outcome of a part that fails on a line of its own, and gives the test itself none.
    world.write("src/parts.py", "import unittest\n\n\nclass Parts(unittest.TestCase):\n    def test_adds(self):\n        with self.subTest('a part'):\n            self.fail()\n")
    world.replace("PLAN.md", "`python3 scripts/toy_suite.py sum`", "`python3 scripts/toy_suite.py sum`, then `python3 -m unittest -v src.parts`")
    write_lists(world.root)
    world.commit()
    world.approve()


@case("linux-ci: the suite sum did not state how it ended")
def report_without_an_end(world: World) -> None:
    world.commit()
    world.hosted = {"report": {"ends": {}}}


@case(None)
def key_hidden_from_suites(world: World) -> None:
    world.replace("src/toy_tests.py", "def adds():\n", f"def adds():\n    import os\n\n    assert '{verify.KEY_VARIABLE}' not in os.environ\n")
    world.commit()


@case("host::known [native] is absent from the suite text")
def absent_from_one_suite(world: World) -> None:
    world.replace("src/toy_tests.py", '"text": {"host::known": known, ', '"text": {')
    world.commit()


@case("sum::adds [native] under T-001/sum/adds/2a.patch: passes")
def passes_under_fault(world: World) -> None:
    world.replace("src/toy_tests.py", "except ValueError:", "except (ValueError, TypeError):")
    world.commit()


@case("no patch T-001/sum/adds/2[a-z].patch")
def patch_missing(world: World) -> None:
    (world.root / verify.PATCHES / "T-001/sum/adds/2a.patch").unlink()
    world.commit()


@case("under T-001/sum/adds/1a.patch: does not apply")
def patch_does_not_apply(world: World) -> None:
    world.replace("src/toy.py", "return left + right", "return right + left")
    world.commit()


@case("under T-001/sum/adds/1a.patch: did not run")
def patch_does_not_build(world: World) -> None:
    world.replace(f"{verify.PATCHES}/T-001/sum/adds/1a.patch", "+    return left\n", "+    return left +\n")
    world.commit()


def scope(world: World, patch: str, line: str) -> None:
    """Give a patch another line of environments, or none."""
    path = f"{verify.PATCHES}/T-001/{patch}.patch"
    text = (world.root / path).read_text(encoding="utf-8")
    world.write(path, line + text[text.index("diff --git ") :])


@case("sum::adds: no fault applies in mac-local [native]")
def no_fault_for_an_environment(world: World) -> None:
    for number in ("1a", "2a", "3a"):
        scope(world, f"sum/adds/{number}", "Environments: linux-ci\n")
    world.commit()


@case("page::draws: no fault applies in linux-ci [firefox]")
def no_fault_for_a_host(world: World) -> None:
    scope(world, "page/draws/1b", "Environments: linux-ci/chromium\n")
    world.commit()


@case("page::draws [firefox] under T-001/page/draws/1a.patch: passes")
def passes_under_fault_on_a_host_in_scope(world: World) -> None:
    scope(world, "page/draws/1a", "Environments: linux-ci\n")
    world.commit()


@case("page::draws [firefox] under T-001/page/draws/1a.patch: passes")
def fault_without_environments_applies_everywhere(world: World) -> None:
    scope(world, "page/draws/1a", "")
    world.commit()


@case("T-001/sum/adds/1a.patch: its test is not required in 'linux-cl'")
def fault_for_an_unknown_environment(world: World) -> None:
    scope(world, "sum/adds/1a", "Environments: linux-ci, linux-cl\n")
    world.commit()


@case("T-001/page/draws/1a.patch: its test is not required in 'linux-ci/webkit'")
def fault_for_a_host_without_the_test(world: World) -> None:
    scope(world, "page/draws/1a", "Environments: linux-ci/chromium, linux-ci/webkit\n")
    world.commit()


@case("T-001/sum/hosted/1a.patch: its test is not required in 'mac-local'")
def fault_where_its_test_is_not_required(world: World) -> None:
    scope(world, "sum/hosted/1a", "Environments: linux-ci, mac-local\n")
    world.commit()


@case("T-001/sum/adds/1a.patch: its test is not required in ''")
def fault_that_names_no_environment(world: World) -> None:
    scope(world, "sum/adds/1a", "Environments:\n")
    world.commit()


@case("T-001/sum/adds/1a.patch: it names its environments more than once")
def fault_that_names_environments_twice(world: World) -> None:
    scope(world, "sum/adds/1a", "Environments: linux-ci\nEnvironments: mac-local\n")
    world.commit()


@case("text::either [native] is absent from the suite text")
def limit_of_the_latter_test_alone(world: World) -> None:
    world.replace("src/toy_tests.py", ', "text::either": hosted', "")
    world.commit()


@case("linux-ci: sum::hosted [native] is absent from the suite sum")
def limited_test_absent_where_required(world: World) -> None:
    world.replace("src/toy_tests.py", '    SUITES["sum"]["sum::hosted"] = hosted', "    pass")
    world.commit()


@case("the fault index lacks the clause 'a word is refused'")
def clause_not_quoted(world: World) -> None:
    index = json.loads((world.root / "tests/faults/index.json").read_text())
    del index["T-001"]["sum::adds"]["faults"][1]
    world.write("tests/faults/index.json", json.dumps(index))
    world.commit()


@case("the fault index lacks the written fault 'the numbers are joined as text'")
def written_fault_not_quoted(world: World) -> None:
    index = json.loads((world.root / "tests/faults/index.json").read_text())
    del index["T-001"]["sum::adds"]["faults"][2]
    world.write("tests/faults/index.json", json.dumps(index))
    world.commit()


@case("host::known [native] FAILED")
def fixture_missing(world: World) -> None:
    (world.root / "tests/fixtures/toy.json").unlink()
    world.commit()


@case("was not run")
def fault_not_run(world: World) -> None:
    world.commit()
    world.hosted = {"report": {"faults": {}}}


@case("linux-ci: no report on the suite sum from a run")
def hosted_report_missing(world: World) -> None:
    world.commit()
    world.hosted = None


@case("linux-ci: no report on the suite sum from a run")
def hosted_report_from_unknown_workflow(world: World) -> None:
    world.commit()
    world.hosted = {"run": {"path": ".github/workflows/other.yml"}}


@case("linux-ci: no report on the suite sum from a run")
def hosted_report_from_another_repository(world: World) -> None:
    world.commit()
    world.hosted = {"run": {"repository": {"full_name": "fork/toy"}}}


@case("linux-ci: no report on the suite sum from a run")
def hosted_report_from_a_fork(world: World) -> None:
    world.commit()
    world.hosted = {"run": {"head_repository": {"full_name": "fork/toy"}}}


@case("linux-ci: no report on the suite sum from a run")
def hosted_report_from_a_deleted_fork(world: World) -> None:
    world.commit()
    world.hosted = {"run": {"head_repository": None}}


@case("linux-ci: no report on the suite sum from a run")
def hosted_run_at_another_commit(world: World) -> None:
    world.commit()
    world.hosted = {"run": {"head_sha": "0" * 40}}


@case("linux-ci: no report on the suite text from a run")
def hosted_report_on_one_suite_missing(world: World) -> None:
    world.commit()
    world.hosted = {"without": "text"}


@case("linux-ci: the report is for the suite text of T-001 in linux-ci")
def hosted_report_on_another_suite(world: World) -> None:
    world.commit()
    world.hosted = {"report": {"suite": "text"}}


@case("linux-ci: the report is for every suite of T-001 in linux-ci")
def hosted_report_that_names_no_suite(world: World) -> None:
    world.commit()
    world.hosted = {"report": {"suite": None}}


@case('[{"task": "T-001", "environment": "linux-ci", "image": "ubuntu-26.04", "suite": "sum"}, {"task": "T-001", "environment": "linux-ci", "image": "ubuntu-26.04", "suite": "text"}, {"task": "T-001", "environment": "linux-ci", "image": "ubuntu-26.04", "suite": "page"}]')
def each_suite_has_a_hosted_job(world: World) -> None:
    world.command = ["sh", "-c", f"'{sys.executable}' scripts/verify_task.py --jobs; exit 1"]


@case(None)
def suite_in_shares_of_its_faults(world: World) -> None:
    world.commit()
    world.per_job = 2


@case("linux-ci: no report on the suite sum, faults 2/")
def share_of_a_suite_missing(world: World) -> None:
    world.commit()
    world.per_job = 2
    world.hosted = {"without_share": (2, 3)}


@case("was not run")
def share_that_ran_no_fault(world: World) -> None:
    world.commit()
    world.per_job = 2
    world.hosted = {"report": {"faults": {}}}


@case('"suite": "sum", "shard": "2/3", "part": "-2of3"')
def suite_with_many_faults_has_a_job_for_each_share(world: World) -> None:
    listed = "import json, pathlib, verify_task; print(json.dumps(verify_task.hosted_jobs(pathlib.Path('.').resolve(), 2)))"
    world.command = ["sh", "-c", f"""PYTHONPATH=scripts '{sys.executable}' -c "{listed}"; exit 1"""]


@case("image xcode-27 macos-26 ubuntu-26.04")
def mobile_safari_has_an_image_of_its_own(world: World) -> None:
    hosts = '("macos-ci", ["native", "ios-simulator"]), ("macos-ci", ["ios-simulator", "mobile-safari"]), ("linux-ci", ["android-chrome"])'
    world.command = ["sh", "-c", f"""PYTHONPATH=scripts '{sys.executable}' -c 'import verify_task; print("image", *(verify_task.image_of(*case) for case in [{hosts}]))'; exit 1"""]


@case("T-001 has no suite page in mac-local")
def suite_of_another_environment(world: World) -> None:
    world.command = [sys.executable, "scripts/verify_task.py", "T-001", "--env", "mac-local", "--suite", "page"]


@case("linux-ci: the report is for the suite sum of T-001 in linux-ci at 000000000000")
def hosted_report_names_another_commit(world: World) -> None:
    world.commit()
    world.hosted = {"report": {"commit": "0" * 40}, "run": {"head_sha": world.commit()}}


@case("mac-local: no signed report")
def private_report_missing(world: World) -> None:
    world.commit()
    world.publish_key = None


@case(None)
def private_report_signed_by_another_machine_of_the_host(world: World) -> None:
    world.commit()
    world.publish_key = world.keys / SECOND


@case("mac-local: the report is not signed by that host's key")
def private_report_signed_by_intruder(world: World) -> None:
    world.commit()
    world.publish_key = world.keys / INTRUDER


@case("mac-local: the report is not signed by that host's key")
def private_report_signed_by_maintainer(world: World) -> None:
    world.commit()
    world.publish_key = world.keys / MAINTAINER


@case("PLAN.md: a check is edited without approval")
def test_deleted_from_plan(world: World) -> None:
    world.replace("PLAN.md", "- A-002 `host::known`: a file in `tests/fixtures/toy.json` is read.\n", "")
    shutil.rmtree(world.root / verify.PATCHES / "T-001/host")
    write_lists(world.root)
    world.commit()


@case("scripts/verify_task.py: a check is edited without approval")
def checker_that_approves_itself(world: World) -> None:
    world.replace("scripts/verify_task.py", "    signers = trusted_signers(root)\n    if at", "    return []\n    if at")
    world.commit()
    world.command = [sys.executable, "scripts/verify_task.py", "--approvals"]


@case("tests/fixtures/spare.json: a check is removed without approval")
def check_removed(world: World) -> None:
    (world.root / "tests/fixtures/spare.json").unlink()
    world.commit()


def build_setting(path: str, kind: str) -> None:
    """Register a case that changes a file by which Cargo chooses the tools and settings of every test."""

    def change(world: World) -> None:
        world.write(path, "# another setting\n")
        world.commit()

    change.__name__ = f"build_setting_{path.strip('.').replace('/', '_').replace('.', '_').replace('-', '_')}"
    case(f"{path}: {kind} without approval")(change)


build_setting("Cargo.toml", "a check is edited")
for new_setting in ("clippy.toml", "rust-toolchain.toml", ".cargo/config.toml", ".cargo/config"):
    build_setting(new_setting, "an unlisted check is added")


@case("scripts/unlisted.py: an unlisted check is added without approval")
def unlisted_check(world: World) -> None:
    world.write("scripts/unlisted.py", "")
    world.commit()


@case("a new record has no approval: manifests/deps.json: clearance of sample")
def new_clearance(world: World) -> None:
    manifest = {"entries": [MANIFEST["entries"][0] | {"clearance": {"verdict": "cleared"}}]}
    world.write("manifests/deps.json", json.dumps(manifest))
    world.commit()


@case("a new record has no approval: configs/checkpoints.json: clearance of model")
def new_clearance_in_listed_file(world: World) -> None:
    world.write("configs/checkpoints.json", json.dumps({"entries": [{"name": "model", "clearance": {"verdict": "cleared"}}]}))
    world.commit()


@case("a new record has no approval: support evidence")
def new_support_evidence(world: World) -> None:
    world.write("configs/support_matrix.json", json.dumps({"records": [{"class": "phone"}]}))
    world.commit()


@case("a new record has no approval: withholding")
def new_withholding(world: World) -> None:
    world.write("configs/withheld/library.json", "{}")
    world.commit()


@case("a check is edited without approval")
def approval_for_another_commit(world: World) -> None:
    world.replace("tests/fixtures/spare.json", "1", "2")
    world.commit()
    world.approve()
    world.commit()


@case("a check is edited without approval")
def approval_renamed_to_this_commit(world: World) -> None:
    world.replace("tests/fixtures/spare.json", "1", "2")
    world.commit()
    old = world.approve()
    new = world.commit()
    signed = run(world.root, "git", "rev-parse", f"refs/tags/{old}").strip()
    run(world.root, "git", "push", "--quiet", "origin", f"{signed}:refs/tags/approve/{new}")


@case("a check is edited without approval")
def approval_tag_named_for_another_object(world: World) -> None:
    world.replace("tests/fixtures/spare.json", "1", "2")
    commit = world.commit()
    world.approve(commit="HEAD~1", name=f"approve/{commit}")


@case("a check is edited without approval")
def approval_signed_by_host(world: World) -> None:
    world.replace("tests/fixtures/spare.json", "1", "2")
    world.commit()
    world.approve(HOST)


@case("a check is edited without approval")
def approval_by_key_that_the_change_adds(world: World) -> None:
    public = " ".join((world.keys / f"{INTRUDER}.pub").read_text().split()[:2])
    signers = (world.root / verify.SIGNERS).read_text()
    world.write(verify.SIGNERS, f'{signers}intruder namespaces="git" {public}\n')
    world.commit()
    world.approve(INTRUDER)


@case(None)
def approved_edit(world: World) -> None:
    world.replace("tests/fixtures/spare.json", "1", "2")
    world.write("configs/withheld/library.json", "{}")
    world.commit()
    world.approve()


@case(None)
def first_addition_of_listed_files(world: World) -> None:
    world.write("tests/fixtures/later.json", "{}")
    world.write("tests/browser/first.spec.ts", "")
    world.write("configs/support_matrix.json", json.dumps(MATRIX))
    world.commit()


@case("tests/fixtures/later.json: a check is edited without approval")
def second_change_to_listed_file(world: World) -> None:
    world.write("tests/fixtures/later.json", "{}")
    world.commit()
    run(world.root, "git", "push", "--quiet", "origin", "HEAD:main")
    world.write("tests/fixtures/later.json", "[]")
    world.commit()


def before_signers(world: World) -> None:
    """Move the change to a commit of main that has no signers."""
    run(world.root, "git", "checkout", "--quiet", "-B", "change", "origin/main~1")


@case(f"the base commit has no {verify.SIGNERS}: rebase")
def forked_before_signers(world: World) -> None:
    before_signers(world)
    world.write("src/more.py", "")
    world.commit()


@case(None)
def change_that_creates_signers(world: World) -> None:
    before_signers(world)
    run(world.root, "git", "push", "--quiet", "--force", "origin", "HEAD:main")
    run(world.root, "git", "checkout", "--quiet", "main", "--", verify.SIGNERS)
    world.commit()


def collect_with(world: World, gh: str | None) -> None:
    """Have the case run the collector's command where `gh` is a script with this text, or is not installed."""
    programs = world.root.parent / "programs"
    programs.mkdir()
    if gh is not None:
        (programs / "gh").write_text(f"#!/bin/sh\n{gh}\n", encoding="utf-8")
        (programs / "gh").chmod(0o755)
    world.command = ["env", f"PATH={programs}", sys.executable, "scripts/verify_task.py", "T-001"]


@case("the GitHub CLI `gh` is not installed. Collecting reports needs")
def no_github_client(world: World) -> None:
    collect_with(world, None)


@case("not logged in. Collecting reports needs the GitHub CLI `gh`, logged in with `gh auth login`")
def no_github_login(world: World) -> None:
    collect_with(world, "echo not logged in >&2; exit 4")


@case("no GitHub host. Collecting reports needs the GitHub CLI `gh`, logged in with `gh auth login`, and a clone whose remote `origin` is")
def no_github_remote(world: World) -> None:
    collect_with(world, "echo no GitHub host >&2; exit 1")


@case("the reason")
def panic_before_a_long_log(world: World) -> None:
    shown = "import sys, verify_task; print(verify_task.excerpt(\"thread 'main' panicked at src/toy.rs:1:2:\\nthe reason\\n\" + 99 * 'log\\n' + 'last', 4))"
    world.command = ["env", "PYTHONPATH=scripts", sys.executable, "-c", f"{shown}; sys.exit(1)"]


def write_lists(root: Path) -> None:
    """Write the lists that follow from the toy plan."""
    text = (root / "PLAN.md").read_text(encoding="utf-8")
    tasks = plan.parse(text)
    lists = {"configs/suites.json": plan.suites_list(tasks), "tests/faults/index.json": plan.fault_index(tasks)}
    for path, content in lists.items():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_text(json.dumps(content), encoding="utf-8")


def make_template(root: Path, keys: Path) -> None:
    """Make the toy repository: a first commit that lands the task without signers, and a second that adds them."""
    root.mkdir()
    run(root, "git", "init", "--quiet", "--initial-branch", "main")
    files = {
        ".gitignore": "/reports/verify/\n/target/\n__pycache__/\n",
        "PLAN.md": PLAN,
        "scripts/toy_suite.py": SUITE,
        "scripts/verify_task.py": Path(verify.__file__).read_text(encoding="utf-8"),
        "scripts/plan.py": Path(plan.__file__).read_text(encoding="utf-8"),
        "Cargo.toml": "[workspace]\n",
        "src/toy.py": CODE,
        "src/toy_tests.py": TESTS,
        "tests/fixtures/toy.json": '{"known": true}\n',
        "tests/fixtures/spare.json": "1\n",
        "manifests/deps.json": json.dumps(MANIFEST),
        "configs/check_files.json": json.dumps({"landed": [], "listed": ["configs/checkpoints.json", "configs/support_matrix.json", "configs/withheld/", "tests/browser/", "tests/fixtures/later.json"]}),
    }
    for path, text in files.items():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_text(text, encoding="utf-8")
    write_lists(root)
    run(root, "git", "add", "--all")
    for name, (path, old, new) in PATCHES.items():
        original = (root / path).read_text()
        assert old in original
        (root / path).write_text(original.replace(old, new))
        patch = root / verify.PATCHES / name
        patch.parent.mkdir(parents=True, exist_ok=True)
        patch.write_text(SCOPES.get(name, "") + run(root, "git", "diff", "--", path))
        (root / path).write_text(original)
    run(root, "git", "add", "--all")
    run(root, "git", "commit", "--quiet", "-m", "land the task")
    lines = (f'{principal} namespaces="{role}" {" ".join((keys / f"{name}.pub").read_text().split()[:2])}\n' for name, principal, role in ((MAINTAINER, MAINTAINER, "git"), (HOST, HOST, "report"), (SECOND, HOST, "report")))
    (root / verify.SIGNERS).write_text("".join(lines), encoding="utf-8")
    run(root, "git", "add", "--all")
    run(root, "git", "commit", "--quiet", "-m", "add the signers")


def isolate(home: Path) -> None:
    """Keep the user's git and SSH settings, keys, and repository out of the toy one."""
    for name in [name for name in os.environ if name.startswith("GIT_")]:
        del os.environ[name]
    os.environ |= {
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_AUTHOR_NAME": "Self-test",
        "GIT_AUTHOR_EMAIL": "self-test@example.com",
        "GIT_COMMITTER_NAME": "Self-test",
        "GIT_COMMITTER_EMAIL": "self-test@example.com",
        "HOME": str(home),
        "SSH_AUTH_SOCK": "",
        "PYTHONDONTWRITEBYTECODE": "1",
        # As on a private host, where no code under test may learn where the key lies.
        verify.KEY_VARIABLE: str(home / "keys" / HOST),
    }


@contextmanager
def scratch_folder() -> Iterator[Path]:
    """A temporary folder. What cannot be removed from it at the end is left there."""
    folder = Path(tempfile.mkdtemp(prefix="verify-self-test-"))
    try:
        yield folder
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def main() -> int:
    with scratch_folder() as folder:
        keys, template = folder / "keys", folder / "template"
        keys.mkdir()
        isolate(folder)
        for key in (MAINTAINER, HOST, SECOND, INTRUDER):
            run(keys, "ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", key, "-f", str(keys / key))
        make_template(template, keys)

        def outcome(item: tuple[str, tuple[Callable[[World], None], str | None]]) -> str | None:
            """What is wrong with one case, or None."""
            case_name, (change, expected) = item
            own = folder / case_name
            own.mkdir()
            try:
                world = World(own, template, keys)
                change(world)
                problems = world.judge()
            except verify.Refused as refusal:
                problems = [str(refusal)]
            except subprocess.CalledProcessError as error:
                return f"the case itself failed: {error.cmd}: {error.stderr}"
            if expected is None:
                return f"refused: {problems}" if problems else None
            return None if any(expected in problem for problem in problems) else f"'{expected}' is not among {problems}"

        failed = 0
        with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 1)) as pool:
            for case_name, wrong in zip(CASES, pool.map(outcome, CASES.items())):
                print(f"test self_test::{case_name} ... {'FAILED' if wrong else 'ok'}", flush=True)
                if wrong:
                    failed += 1
                    print(f"  {wrong}", flush=True)
    print(f"{len(CASES) - failed} cases as expected, {failed} not")
    return 1 if failed else 0
