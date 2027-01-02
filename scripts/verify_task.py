#!/usr/bin/env python3
"""Verify a task of PLAN.md by the rules of its "Verification Conventions".

    verify_task.py T-NNN --env ENVIRONMENT [--publish]   run the task's suites and faults here and write a report
    verify_task.py T-NNN --env ENVIRONMENT --suite NAME  the same for one suite alone, as each hosted job does
    verify_task.py T-NNN                                 collect every report of the current commit and judge the task
    verify_task.py --jobs                                list the hosted jobs that the tasks in the tree need, as JSON
    verify_task.py --approvals                           only judge the change's edits to the project's checks
    verify_task.py --self-test                           prove that each rejected case is rejected

A report is `reports/verify/<task>-<environment>.json`, or `<task>-<environment>-<suite>.json` for one suite. `--publish` signs it with the key at PHOTO_TO_SOLID_REPORT_KEY and pushes it to the branch `verify-reports`, which is how a private host reports. The exit status is 0 only when nothing is wrong.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import logging
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Protocol

sys.path.insert(0, str(Path(__file__).resolve().parent))
import plan  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ".github/workflows/verify.yml"
REPORTS_BRANCH = "verify-reports"
SIGNERS = "configs/signers"
PATCHES = "tests/faults/patches"
KEY_VARIABLE = "PHOTO_TO_SOLID_REPORT_KEY"

Json = Any
Report = dict[str, Json]


class Refused(Exception):
    """The task cannot be verified for the reason given."""


# ---- Git


def git(root: Path, *arguments: str, check: bool = True) -> str:
    """Run git in `root` and return what it prints."""
    result = subprocess.run(["git", *arguments], cwd=root, capture_output=True, text=True, encoding="utf-8")
    if check and result.returncode:
        raise Refused(f"git {' '.join(arguments[:2])}: {result.stderr.strip()}")
    return result.stdout if result.returncode == 0 else ""


def at(root: Path, commit: str, path: str) -> str | None:
    """The text of a file at a commit, or None if the commit has none."""
    result = subprocess.run(["git", "show", f"{commit}:{path}"], cwd=root, capture_output=True)
    return result.stdout.decode("utf-8") if result.returncode == 0 else None


# ---- The project's checks


def records(root: Path, commit: str) -> set[str]:
    """Every clearance, item of support evidence, and withholding at a commit, each as text that holds its content."""
    found: set[str] = set()
    paths = git(root, "ls-tree", "-r", "--name-only", commit, "--", "manifests", "configs").splitlines()

    def clearances(value: Json, name: str) -> Iterator[str]:
        if isinstance(value, dict):
            name = str(value.get("name", name))
            if value.get("clearance") is not None:
                yield f"clearance of {name}: {json.dumps(value['clearance'], sort_keys=True)}"
            for item in value.values():
                yield from clearances(item, name)
        elif isinstance(value, list):
            for item in value:
                yield from clearances(item, name)

    for path in paths:
        content = at(root, commit, path) or ""
        if path.startswith("configs/withheld/"):
            found.add(f"withholding {path}: {content}")
        elif path == "configs/support_matrix.json":
            found |= {f"support evidence: {json.dumps(item, sort_keys=True)}" for item in json.loads(content).get("records", [])}
        elif path.endswith(".json") and (path.startswith("manifests/") or path == "configs/checkpoints.json"):
            found |= {f"{path}: {item}" for item in clearances(json.loads(content), path)}
    return found


def approved(root: Path, commit: str, signers: str) -> bool:
    """Whether a maintainer in `signers` signed the tag `approve/<commit>` for exactly this commit."""
    name = f"approve/{commit}"
    git(root, "fetch", "--quiet", "origin", f"+refs/tags/{name}:refs/tags/{name}", check=False)
    signed = git(root, "cat-file", "tag", f"refs/tags/{name}", check=False)
    head = signed.split("\n\n")[0].splitlines()
    # The names inside the signed object count, since a tag can be renamed. An OpenPGP signature is judged by the local keyring and not by the signers, so it does not count.
    if head[:3] != [f"object {commit}", "type commit", f"tag {name}"] or "-----BEGIN SSH SIGNATURE-----" not in signed:
        return False
    with tempfile.TemporaryDirectory() as folder:
        allowed = Path(folder, "signers")
        allowed.write_text(signers, encoding="utf-8")
        command = ["git", "-c", "gpg.format=ssh", "-c", f"gpg.ssh.allowedSignersFile={allowed}", "verify-tag", name]
        return subprocess.run(command, cwd=root, capture_output=True).returncode == 0


def trusted_signers(root: Path) -> str:
    """The signers that judge this change: those of its base commit, or its own while main has none."""
    commit = "HEAD"
    if at(root, "origin/main", SIGNERS) is not None:
        commit = git(root, "merge-base", "HEAD", "origin/main").strip()
    signers = at(root, commit, SIGNERS)
    if signers is None:
        raise Refused(f"the base commit has no {SIGNERS}: rebase the change on main")
    return signers


def approval_problems(root: Path) -> list[str]:
    """The edits to checks, unlisted additions, and new records of this change that no maintainer has approved."""
    signers = trusted_signers(root)
    if at(root, "origin/main", SIGNERS) is None:
        return []
    head = git(root, "rev-parse", "HEAD").strip()
    base = git(root, "merge-base", "HEAD", "origin/main").strip()
    listed = json.loads(at(root, base, "configs/check_files.json") or '{"listed": []}')["listed"]
    problems = []
    for line in git(root, "diff", "--name-status", "--no-renames", base, head).splitlines():
        kind, path = line.split("\t", 1)
        if not plan.is_check(path):
            continue
        if kind != "A":
            problems.append(f"{path}: a check is {'removed' if kind == 'D' else 'edited'} without approval")
        elif not any(path == entry or entry.endswith("/") and path.startswith(entry) for entry in listed):
            problems.append(f"{path}: an unlisted check is added without approval")
    problems += [f"a new record has no approval: {record[:120]}" for record in sorted(records(root, head) - records(root, base))]
    return [] if problems and approved(root, head, signers) else problems


def judged_by_base(root: Path) -> list[str] | None:
    """What the base commit's copy of this script says of the change's edits to checks, or None where the base has no such copy.

    After it finds nothing, the scripts in the tree are the base's own or approved ones.
    """
    if at(root, "origin/main", SIGNERS) is None:
        return None
    base = git(root, "merge-base", "HEAD", "origin/main").strip()
    with tempfile.TemporaryDirectory() as name:
        for path in git(root, "ls-tree", "-r", "--name-only", base, "--", "scripts").splitlines():
            if path.endswith(".py"):
                copy = Path(name, path)
                copy.parent.mkdir(parents=True, exist_ok=True)
                copy.write_text(at(root, base, path) or "", encoding="utf-8")
        script = Path(name, "scripts/verify_task.py")
        if not script.is_file():
            return None
        result = subprocess.run([sys.executable, str(script), "--approvals", "--root", str(root)], capture_output=True, text=True, encoding="utf-8")
    if result.returncode == 0:
        return []
    return (result.stdout + result.stderr).splitlines() or ["the base commit's checker failed"]


# ---- The plan and its lists


def load(root: Path, task_id: str) -> tuple[plan.Task, Json, Json]:
    """The task with its suites and fault entries, once the lists are known to say what the plan says."""
    tasks = plan.parse((root / "PLAN.md").read_text(encoding="utf-8"))
    if task_id not in tasks:
        raise Refused(f"PLAN.md has no task {task_id}")
    suites = json.loads((root / "configs/suites.json").read_text(encoding="utf-8"))
    index = json.loads((root / "tests/faults/index.json").read_text(encoding="utf-8"))
    if suites.get(task_id) != plan.suites_list(tasks)[task_id]:
        raise Refused(f"configs/suites.json does not hold the suites of {task_id} as PLAN.md states them")
    expected = plan.fault_index(tasks)[task_id]
    assert isinstance(expected, dict)
    for name, entry in expected.items():
        stored = index.get(task_id, {}).get(name, {"faults": []})
        for fault in entry["faults"]:
            if fault not in stored["faults"]:
                kind, quote = ("clause", fault["clause"]) if "clause" in fault else ("written fault", fault["written"])
                raise Refused(f"{name}: the fault index lacks the {kind} '{quote}'")
    if index.get(task_id) != expected:
        raise Refused(f"tests/faults/index.json holds more than PLAN.md states for {task_id}")
    return tasks[task_id], suites[task_id], index[task_id]


@dataclass(frozen=True)
class Fault:
    """What a fault patch is seeded for."""

    test: plan.Test
    # The environments with their hosts in which the test must fail under the patch.
    places: frozenset[tuple[str, str]]

    def hosts(self, environment: str, hosts: list[str]) -> list[str]:
        """Those of `hosts` in this environment on which the patch applies."""
        return [host for host in hosts if (environment, host) in self.places]


SCOPE = "Environments:"


def scope_of(patch: str, text: str, required: set[tuple[str, str]]) -> frozenset[tuple[str, str]]:
    """The places that a patch names above its first difference, on a line that begins with `Environments:`, or all in which its test is required. A name is an environment, or one host of it after a slash."""
    lines = [line for line in text.split("diff --git ")[0].splitlines() if line.startswith(SCOPE)]
    if not lines:
        return frozenset(required)
    if len(lines) > 1:
        raise Refused(f"{patch}: it names its environments more than once")
    found: set[tuple[str, str]] = set()
    for name in lines[0].removeprefix(SCOPE).split(","):
        environment, slash, host = name.strip().partition("/")
        places = {place for place in required if place[0] == environment and (not slash or place[1] == host)}
        if not places:
            raise Refused(f"{patch}: its test is not required in '{name.strip()}'")
        found |= places
    return frozenset(found)


def faults_of(root: Path, task: plan.Task, entries: Json) -> dict[str, Fault]:
    """Each fault patch of a task. Every clause and written fault needs one, and every test needs one that applies in each place where the test is required."""
    found: dict[str, Fault] = {}
    for test in task.tests:
        required = [task.places_of(test, suite) for suite in task.suites_of(test)]
        everywhere = {place for places in required for place in places}
        own: dict[str, Fault] = {}
        for fault in entries[test.name]["faults"]:
            matching = sorted((root / PATCHES).glob(fault["patches"]))
            if not matching:
                raise Refused(f"{test.name}: no patch {fault['patches']}")
            for path in matching:
                patch = path.relative_to(root / PATCHES).as_posix()
                own[patch] = Fault(test, scope_of(patch, path.read_text(encoding="utf-8"), everywhere))
        uncovered = everywhere.difference(*(fault.places for fault in own.values()))
        if uncovered:
            named = ", ".join(f"{environment} [{host}]" for environment, host in sorted(uncovered))
            raise Refused(f"{test.name}: no fault applies in {named}")
        found |= own
    return found


# ---- Running suites

LIBTEST = re.compile(r"^test (?P<name>[\w:]+)(?: \[(?P<host>[\w-]+)\])?(?: - should panic)? \.\.\. (?P<outcome>ok|FAILED|ignored)\b", re.M)
# Python's runner gives a part of a test that does not pass a line of its own, two spaces in, and may then give the test none.
UNITTEST = re.compile(r"^(?: {2})?(?P<name>test_\w+) \([\w.]+\).*? \.\.\. (?P<outcome>ok|FAIL|ERROR|skipped|expected failure)\b", re.M)
# A step that a fault makes hang ends here, and its test then counts as not run. The limit is half of the 360 minutes that .github/workflows/verify.yml gives a job: a suite may first compile the native exact kernel for two places, and a job must outlive a step that hangs to report it.
STEP_LIMIT_SECONDS = 180 * 60
# The line with which `run_steps` ends what a suite printed.
END = re.compile(r"\[exit ([^\]\n]+)\]\n\Z")
# Where a Rust test panics, and the first line of its message.
PANIC = re.compile(r"^.*\bpanicked at .*\n.*", re.M)
# What a test measured of its environment, which it prints after this word for the report to keep. WebdriverIO puts the number of its worker before it.
MEASURED = re.compile(r"^(?:\[[\w-]+\] )?measured (.+)$", re.M)
FILTERED = re.compile(r"^test result: .* ([1-9]\d*) filtered out", re.M)


def outcomes(output: str, suite: str, prefixes: set[str]) -> dict[str, dict[str, str]]:
    """What each test of a suite's output did on each host, by the test's full name in PLAN.md, whose `prefixes` the task uses. A test that ran more than once keeps an outcome other than `ok`."""
    found: dict[str, dict[str, str]] = {}
    for match in [*LIBTEST.finditer(output), *UNITTEST.finditer(output)]:
        name, host = match["name"], match.groupdict().get("host") or "native"
        # A runner that knows no suites prints the test's own name, after its modules.
        prefix, _, short = name.rpartition("::")
        if match.re is UNITTEST and suite != plan.LICENCE_MODULE:
            # Python's runner demands a start of the name that PLAN.md gives only to the tests of T-002.
            short = short.removeprefix("test_")
        if prefix not in prefixes:
            name = f"{suite}::{short}"
        outcome = match["outcome"]
        known = found.setdefault(name, {})
        if known.get(host, "ok") == "ok":
            known[host] = outcome
    return found


def excerpt(output: str, size: int) -> str:
    """The last `size` characters of an output, after the reason of each panic before them, which a long log in the panic's own message would otherwise push out."""
    cut = max(len(output) - size, 0)
    reasons = [match[0][:1000] for match in PANIC.finditer(output, 0, cut)]
    return "\n".join([*reasons, output[cut:]])


def host_environment(environment: str) -> dict[str, str]:
    """The variables that `scripts/setup_env.sh` stored for this environment, on top of the current ones. The code under test does not learn where this host's report key lies."""
    variables = {name: value for name, value in os.environ.items() if name != KEY_VARIABLE}
    try:
        import setup_env
    except ImportError:
        return variables
    return setup_env.activated(environment, variables)


def run_steps(root: Path, steps: list[str], environment: str, hosts: list[str], variables: dict[str, str], only: str | None = None) -> str:
    """Run a suite's commands in `root`, up to the first that fails, and return all that they print, with a line after each that says how it ended. `only` limits a Cargo test run to one test."""
    printed = ""
    # Windows would otherwise look for a bare name in its system folder first, where `bash` belongs to its Linux subsystem.
    bash = shutil.which("bash", path=variables["PATH"]) or "bash"
    for step in steps:
        for host in hosts if "<target>" in step else hosts[:1]:
            command = step.replace("<environment>", environment).replace("<target>", host)
            if only is not None and command.startswith("cargo test "):
                command += f" -- {only.split('::')[-1]}"
            # A suite with a runner of its own chooses the test itself, and may have to know which hosts it must reach.
            named = variables | {"PHOTO_TO_SOLID_ENVIRONMENT": environment} | ({} if only is None else {"PHOTO_TO_SOLID_ONLY": only})
            try:
                result = subprocess.run([bash, "-c", command], cwd=root, env=named, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=STEP_LIMIT_SECONDS)
                output, ended = result.stdout, str(result.returncode)
            except subprocess.TimeoutExpired as expired:
                output, ended = expired.stdout or b"", "by the time limit"
            printed += f"$ {command}\n{output.decode('utf-8', 'replace')}\n[exit {ended}]\n"
            if ended != "0":
                return printed
    return printed


def end_of(printed: str) -> str:
    """How the last command that `run_steps` ran for a suite ended, `0` being the only good end."""
    match = END.search(printed)
    return match[1] if match else "without a command"


def hosts_in(suite: plan.Suite, environment: str) -> list[str]:
    """The browsers and devices on which a suite runs in an environment, `native` alone being the machine itself."""
    return suite.environments[environment]


def suites_in(task: plan.Task, environment: str, only: str | None = None) -> list[plan.Suite]:
    """The suites of a task that run in an environment, or the one named `only` if it is among them."""
    return [suite for suite in task.suites if environment in suite.environments and only in (None, suite.name)]


# The image of the hosted runner for each environment.
IMAGES = {"linux-ci": "ubuntu-26.04", "linux-arm-ci": "ubuntu-26.04-arm", "windows-ci": "windows-2025", "macos-ci": "xcode-27"}
# The simulator of iOS 27, Mobile Safari, and WebDriver together need more memory than a hosted macOS runner has, so Safari runs on the image of iOS 26.
SAFARI_IMAGE = "macos-26"


def image_of(environment: str, hosts: list[str]) -> str:
    """The image on which a suite with these hosts runs in a hosted environment."""
    return SAFARI_IMAGE if "mobile-safari" in hosts else IMAGES[environment]


# The most faults that one hosted job runs. A run under a fault can take five minutes on a hosted runner, which allows a job six hours.
FAULTS_PER_JOB = 30
# A run under a fault takes Mobile Safari twice as long as any other host, and thirty of them outlast the job.
SAFARI_FAULTS_PER_JOB = 15

# Which part of a suite's faults a job runs, and of how many parts, counted from one.
Share = tuple[int, int]


def part(share: Share | None) -> str:
    """What the name of a report on a share of a suite ends with."""
    return "" if share is None else f"-{share[0]}of{share[1]}"


def faults_for(faults: dict[str, Fault], task: plan.Task, suite: plan.Suite, environment: str, share: Share | None = None) -> list[str]:
    """The patches under which a suite runs in an environment, or those of one share of them."""
    hosts = hosts_in(suite, environment)
    found = sorted(patch for patch, fault in faults.items() if suite in task.suites_of(fault.test) and fault.hosts(environment, hosts))
    return found if share is None else found[share[0] - 1 :: share[1]]


def shares_of(faults: dict[str, Fault], task: plan.Task, suite: plan.Suite, environment: str, per_job: int) -> list[Share | None]:
    """The shares into which the hosted jobs of a suite divide its faults, or only None where one job runs them all."""
    if "mobile-safari" in hosts_in(suite, environment):
        per_job = min(per_job, SAFARI_FAULTS_PER_JOB)
    count = -(-len(faults_for(faults, task, suite, environment)) // per_job)
    return [None] if count <= 1 else [(index, count) for index in range(1, count + 1)]


def run_environment(root: Path, task_id: str, environment: str, only: str | None = None, share: Share | None = None) -> Report:
    """Run every suite of a task for one environment, or the suite `only`, clean and under each fault, on a copy of the current commit. Of a `share` of a suite, the first alone runs it clean."""
    if git(root, "status", "--porcelain"):
        raise Refused("the working tree has changes that no commit holds")
    commit = git(root, "rev-parse", "HEAD").strip()
    task, suites, entries = load(root, task_id)
    prefixes = {test.prefix for test in task.tests}
    here = suites_in(task, environment, only)
    if not here:
        raise Refused(f"{task_id} has no suite {'' if only is None else f'{only} '}in {environment}")
    if task_id == "T-002":
        return run_own_command(root, task, environment, commit, only)
    faults = faults_of(root, task, entries)
    report: Report = {"task": task_id, "environment": environment, "suite": only, "commit": commit, "tests": {}, "ends": {}, "faults": {}, "measurements": {}, "notes": [], "bundles": {}}
    with tempfile.TemporaryDirectory(prefix="verify-") as name:
        scratch = Path(name, "tree")
        git(root, "clone", "--quiet", "--shared", "--no-checkout", str(root), str(scratch))
        git(scratch, "checkout", "--quiet", "--detach", commit)
        variables = host_environment(environment) | {"CARGO_TARGET_DIR": str(root / "target/verify"), "CARGO_TERM_COLOR": "never"}
        for suite in here:
            hosts, steps = hosts_in(suite, environment), suites[suite.name]["steps"]
            if share is None or share[0] == 1:
                printed = run_steps(scratch, steps, environment, hosts, variables)
                clean = outcomes(printed, suite.name, prefixes)
                report["tests"][suite.name] = clean
                report["ends"][suite.name] = end_of(printed)
                logging.info("%s: exit %s", suite.name, end_of(printed))
                if measured := MEASURED.findall(printed):
                    report["measurements"][suite.name] = measured
                if FILTERED.search(printed) or end_of(printed) != "0" or any("ok" != o for t in clean.values() for o in t.values()):
                    report["notes"].append(f"{suite.name}:\n{excerpt(printed, 6000)}")
                if FILTERED.search(printed):
                    report["tests"][suite.name]["(filtered out)"] = {"native": "ignored"}
                keep_bundles(scratch, root, report)
            for patch in faults_for(faults, task, suite, environment, share):
                fault = faults[patch]
                applicable = fault.hosts(environment, hosts)
                applied = subprocess.run(["git", "apply", str(root / PATCHES / patch)], cwd=scratch, capture_output=True, text=True)
                if applied.returncode:
                    report["faults"].setdefault(suite.name, {})[patch] = {"(all)": "does not apply"}
                    report["notes"].append(f"{patch}: {applied.stderr[-2000:]}")
                    continue
                printed = run_steps(scratch, steps, environment, hosts, variables, only=fault.test.name)
                seen = outcomes(printed, suite.name, prefixes).get(fault.test.name, {})
                result = {host: seen.get(host, "did not run") for host in applicable}
                report["faults"].setdefault(suite.name, {})[patch] = result
                logging.info("%s: %s", patch, ", ".join(f"{host} {outcome}" for host, outcome in result.items()))
                if any(outcome in ("ok", "did not run") for outcome in result.values()):
                    report["notes"].append(f"{patch}:\n{excerpt(printed, 3000)}")
                git(scratch, "checkout", "--quiet", "--force", commit)
                git(scratch, "clean", "--quiet", "-d", "--force")
    return report


def keep_bundles(scratch: Path, root: Path, report: Report) -> None:
    """Move the bundles of a clean run to the tree's own `dist/`, and give the digest of each one's listing in the report."""
    for listing in sorted((scratch / "dist").glob("*/bundle.json")):
        target = listing.parent.name
        report["bundles"][target] = hashlib.sha256(listing.read_bytes()).hexdigest()
        kept = root / "dist" / target
        shutil.rmtree(kept, ignore_errors=True)
        shutil.move(listing.parent, kept)


def run_own_command(root: Path, task: plan.Task, environment: str, commit: str, only: str | None) -> Report:
    """Run a task that names its own command, whose rejected cases take the place of patches."""
    suite = task.suites[0]
    printed = run_steps(root, plan.steps(suite.command), environment, ["native"], host_environment(environment))
    report: Report = {"task": task.id, "environment": environment, "suite": only, "commit": commit, "tests": {suite.name: outcomes(printed, suite.name, {suite.name})}, "ends": {suite.name: end_of(printed)}, "faults": {}, "notes": [], "bundles": {}}
    if end_of(printed) != "0":
        report["notes"].append(excerpt(printed, 6000))
    return report


def report_problems(root: Path, report: Report, task_id: str, environment: str, only: str | None = None, share: Share | None = None) -> list[str]:
    """What a report on a task, or on its suite `only`, leaves unproven, judged by the plan and the patches in the tree. A report on a `share` of a suite answers for that share alone."""
    commit = git(root, "rev-parse", "HEAD").strip()
    if (report.get("task"), report.get("environment"), report.get("suite"), report.get("commit")) != (task_id, environment, only, commit):
        named = "every suite" if report.get("suite") is None else f"the suite {report['suite']}"
        return [f"{environment}: the report is for {named} of {report.get('task')} in {report.get('environment')} at {str(report.get('commit'))[:12]}"]
    task, _, entries = load(root, task_id)
    faults = {} if task_id == "T-002" else faults_of(root, task, entries)
    problems = []
    for suite in suites_in(task, environment, only):
        for patch in faults_for(faults, task, suite, environment, share):
            fault = faults[patch]
            name, result = fault.test.name, report["faults"].get(suite.name, {}).get(patch, {})
            for host in fault.hosts(environment, hosts_in(suite, environment)):
                outcome = result.get(host, result.get("(all)", "was not run"))
                if outcome not in ("FAILED", "FAIL", "ERROR"):
                    problems.append(f"{environment}: {name} [{host}] under {patch}: {'passes' if outcome == 'ok' else outcome}")
        if share is not None and share[0] != 1:
            continue
        # A suite can fail in what no test line shows: a later step, a build, a crash.
        end = report.get("ends", {}).get(suite.name)
        if end is None:
            problems.append(f"{environment}: the suite {suite.name} did not state how it ended")
        elif end != "0":
            problems.append(f"{environment}: the suite {suite.name} ended {f'with exit {end}' if end.lstrip('-').isdigit() else end}")
        ran = report["tests"].get(suite.name, {})
        for name, hosts in ran.items():
            problems += [f"{environment}: {name} [{host}] {outcome}" for host, outcome in hosts.items() if outcome != "ok"]
        for test in task.tests:
            if suite not in task.suites_of(test):
                continue
            for host in hosts_in(suite, environment):
                if (environment, host) in task.places_of(test, suite) and host not in ran.get(test.name, {}):
                    problems.append(f"{environment}: {test.name} [{host}] is absent from the suite {suite.name}")
    return problems


# ---- Reports from other hosts


class Hosting(Protocol):
    """What the collector asks of the service that runs the hosted environments."""

    repository: str

    def runs(self, commit: str) -> list[Json]:
        """The workflow runs that the service attributes to a commit, newest first."""

    def artefact(self, run: Json, name: str, file: str) -> bytes | None:
        """The content of a file in a run's artefact, or None if the run has none of that name."""


class GitHub:
    """GitHub's API through its command-line client."""

    NEEDS = "Collecting reports needs the GitHub CLI `gh`, logged in with `gh auth login`, and a clone whose remote `origin` is this repository on GitHub."

    def __init__(self, root: Path) -> None:
        self.root = root
        try:
            self.repository: str = json.loads(self._api("repos/{owner}/{repo}"))["full_name"]
        except Refused as refusal:
            raise Refused(f"{refusal} {self.NEEDS}") from None

    def _api(self, path: str) -> bytes:
        try:
            result = subprocess.run(["gh", "api", path], cwd=self.root, capture_output=True)
        except FileNotFoundError:
            raise Refused("GitHub: the GitHub CLI `gh` is not installed.") from None
        if result.returncode:
            raise Refused(f"GitHub: {result.stderr.decode('utf-8', 'replace').strip().rstrip('.')}.")
        return result.stdout

    def runs(self, commit: str) -> list[Json]:
        found: list[Json] = json.loads(self._api(f"repos/{self.repository}/actions/runs?head_sha={commit}&per_page=100"))["workflow_runs"]
        return found

    def artefact(self, run: Json, name: str, file: str) -> bytes | None:
        listing = json.loads(self._api(f"repos/{self.repository}/actions/runs/{run['id']}/artifacts?name={name}&per_page=100"))["artifacts"]
        for item in listing:
            if not item["expired"]:
                with zipfile.ZipFile(io.BytesIO(self._api(f"repos/{self.repository}/actions/artifacts/{item['id']}/zip"))) as archive:
                    return archive.read(file) if file in archive.namelist() else None
        return None


def hosted_report(hosting: Hosting, commit: str, task_id: str, environment: str, suite: str, share: Share | None = None) -> Report:
    """The newest report on a suite, or a share of it, in a hosted environment that this repository's workflow made at this commit of its own."""
    for run in hosting.runs(commit):
        genuine = run["head_sha"] == commit and run["path"].split("@")[0] == WORKFLOW and run["repository"]["full_name"] == hosting.repository
        # GitHub attributes a fork's pull request to the repository that it asks to change, and to the fork only here. It names no head repository once the fork is deleted.
        genuine = genuine and (run["head_repository"] or {}).get("full_name") == hosting.repository
        content = hosting.artefact(run, f"reports-{environment}-{task_id}-{suite}{part(share)}", f"{task_id}-{environment}-{suite}{part(share)}.json") if genuine else None
        if content is not None:
            report: Report = json.loads(content)
            return report
    named = suite if share is None else f"{suite}, faults {share[0]}/{share[1]},"
    raise Refused(f"{environment}: no report on the suite {named} from a run of {WORKFLOW} in {hosting.repository} at {commit[:12]}")


def whole_report(hosting: Hosting, commit: str, task_id: str, environment: str, suite: str, shares: list[Share | None]) -> Report:
    """The reports on every share of a suite as one, or the first report that is not on this suite at this commit."""
    reports = [hosted_report(hosting, commit, task_id, environment, suite, share) for share in shares]
    whole = reports[0]
    for report in reports:
        if (report.get("task"), report.get("environment"), report.get("suite"), report.get("commit")) != (task_id, environment, suite, commit):
            return report
    for report in reports[1:]:
        for key in ("tests", "faults"):
            for name, found in report[key].items():
                whole[key].setdefault(name, {}).update(found)
        whole["ends"].update(report["ends"])
        whole["measurements"].update(report["measurements"])
        whole["bundles"].update(report["bundles"])
        whole["notes"] += report["notes"]
    return whole


def private_report(root: Path, signers: str, commit: str, task_id: str, environment: str) -> Report:
    """The report of a private host, once its own key is shown to have signed it."""
    git(root, "fetch", "--quiet", "origin", f"+refs/heads/{REPORTS_BRANCH}:refs/remotes/origin/{REPORTS_BRANCH}", check=False)
    path = f"{commit}/{task_id}-{environment}.json"
    text, signature = (at(root, f"origin/{REPORTS_BRANCH}", name) for name in (path, f"{path}.sig"))
    if text is None or signature is None:
        raise Refused(f"{environment}: no signed report for {commit[:12]} on {REPORTS_BRANCH}")
    with tempfile.TemporaryDirectory() as folder:
        allowed, signed = Path(folder, "signers"), Path(folder, "signature")
        allowed.write_text(signers, encoding="utf-8")
        signed.write_text(signature, encoding="utf-8")
        command = ["ssh-keygen", "-Y", "verify", "-f", str(allowed), "-I", environment, "-n", "report", "-s", str(signed)]
        if subprocess.run(command, input=text.encode("utf-8"), capture_output=True).returncode:
            raise Refused(f"{environment}: the report is not signed by that host's key")
    report: Report = json.loads(text)
    return report


def write_report(root: Path, report: Report, share: Share | None = None) -> Path:
    """Store a report in the tree's untracked report folder."""
    names = (report["task"], report["environment"], report["suite"])
    path = root / "reports/verify" / f"{'-'.join(name for name in names if name is not None)}{part(share)}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(report, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    return path


def publish(root: Path, path: Path, commit: str, key: Path) -> None:
    """Sign a report with this host's key and push it to the reports branch."""
    subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", str(key), "-n", "report", str(path)], check=True, capture_output=True)
    signature = path.with_name(f"{path.name}.sig")
    remote = git(root, "remote", "get-url", "origin").strip()
    # Another host may push at the same moment, so a refused push starts again from the new tip.
    for _ in range(len(plan.PRIVATE) + 1):
        with tempfile.TemporaryDirectory() as folder:
            branch = Path(folder)
            git(branch, "init", "--quiet", "--initial-branch", REPORTS_BRANCH)
            git(branch, "remote", "add", "origin", remote)
            git(branch, "pull", "--quiet", "origin", REPORTS_BRANCH, check=False)
            target = branch / commit
            target.mkdir(exist_ok=True)
            for source in (path, signature):
                (target / source.name).write_bytes(source.read_bytes())
            git(branch, "add", commit)
            git(branch, "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", f"chore: report {path.stem} for {commit[:12]}")
            if subprocess.run(["git", "push", "--quiet", "origin", REPORTS_BRANCH], cwd=branch, capture_output=True).returncode == 0:
                signature.unlink()
                return
    raise Refused(f"the report could not be pushed to {REPORTS_BRANCH}")


def collect(root: Path, task_id: str, hosting: Hosting, per_job: int = FAULTS_PER_JOB) -> list[str]:
    """Everything that keeps a task from being verified at the current commit."""
    judged = judged_by_base(root)
    problems = approval_problems(root) if judged is None else judged
    signers = trusted_signers(root)
    commit = git(root, "rev-parse", "HEAD").strip()
    task, _, entries = load(root, task_id)
    faults = {} if task_id == "T-002" else faults_of(root, task, entries)
    environments = sorted({environment for suite in task.suites for environment in suite.environments})
    for environment in environments:
        if environment == plan.COLLECTED:
            continue
        # Each hosted job runs one suite, and a private host runs all of them.
        for suite in suites_in(task, environment) if environment in plan.HOSTED else [None]:
            only = None if suite is None else suite.name
            try:
                report = private_report(root, signers, commit, task_id, environment) if suite is None else whole_report(hosting, commit, task_id, environment, suite.name, shares_of(faults, task, suite, environment, per_job))
                problems += report_problems(root, report, task_id, environment, only)
            except Refused as refusal:
                problems.append(str(refusal))
    if plan.COLLECTED in environments and not problems:
        report = run_environment(root, task_id, plan.COLLECTED)
        problems += report_problems(root, report, task_id, plan.COLLECTED)
    return problems


def landed(root: Path) -> list[str]:
    """The tasks whose code is in the tree: those with fault patches, and T-002 once its own test module is there."""
    found = {path.name for path in (root / PATCHES).iterdir() if path.is_dir()}
    if (root / f"tests/{plan.LICENCE_MODULE}.py").is_file():
        found.add("T-002")
    return sorted(found)


def hosted_jobs(root: Path, per_job: int = FAULTS_PER_JOB) -> list[dict[str, str]]:
    """Each suite of each landed task with each hosted environment that it runs in, its image, and each share of its faults where it has more than one, which is the matrix of the workflow."""
    jobs: list[dict[str, str]] = []
    for name in landed(root):
        task, _, entries = load(root, name)
        faults = {} if name == "T-002" else faults_of(root, task, entries)
        for environment in plan.HOSTED:
            for suite in suites_in(task, environment):
                for share in shares_of(faults, task, suite, environment, per_job):
                    job = {"task": name, "environment": environment, "image": image_of(environment, hosts_in(suite, environment)), "suite": suite.name}
                    jobs.append(job if share is None else job | {"shard": f"{share[0]}/{share[1]}", "part": part(share)})
    return jobs


def run_here(root: Path, task_id: str, environment: str, only: str | None, key: Path | None, share: Share | None = None) -> list[str]:
    """Run one task, its suite `only`, or a `share` of that suite, in this environment, store the report, and return what is wrong with it."""
    report = run_environment(root, task_id, environment, only, share)
    path = write_report(root, report, share)
    if key is not None:
        publish(root, path, report["commit"], key)
    problems = report_problems(root, report, task_id, environment, only, share)
    if problems:
        print("\n".join(report["notes"]))
    faults = sum(len(patches) for patches in report["faults"].values())
    tests = sum(len(suite) for suite in report["tests"].values())
    print(f"{task_id} in {environment}: {tests} tests, {faults} runs under a fault, {len(problems)} problems")
    return problems


def share_of(text: str) -> Share:
    """A share such as `2/3`, as the command line names it."""
    index, _, count = text.partition("/")
    if not (index.isdecimal() and count.isdecimal() and 1 <= int(index) <= int(count)):
        raise argparse.ArgumentTypeError(f"{text} is no share such as 2/3")
    return int(index), int(count)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("task", nargs="?", help="a task of PLAN.md, such as T-001")
    parser.add_argument("--env", choices=(*plan.HOSTED, *plan.PRIVATE), help="run here what the plan asks of this environment")
    parser.add_argument("--suite", help="with --env: run this suite of the task alone")
    parser.add_argument("--shard", type=share_of, help="with --suite: run one share of the suite's faults, such as 2/3, as --jobs divides them")
    parser.add_argument("--jobs", action="store_true", help="list the hosted jobs of the tasks in the tree")
    parser.add_argument("--publish", action="store_true", help=f"with --env: sign the report with the key at {KEY_VARIABLE} and push it")
    parser.add_argument("--approvals", action="store_true", help="only judge the change's edits to checks")
    parser.add_argument("--self-test", action="store_true", help="prove what this script rejects")
    parser.add_argument("--root", type=Path, help="with --approvals: judge the repository at this path by this copy of the script")
    arguments = parser.parse_args()
    key = None
    if arguments.suite is not None and (arguments.env is None or arguments.publish):
        parser.error("--suite needs --env, and a private host publishes a report on all suites of a task")
    if arguments.shard is not None and arguments.suite is None:
        parser.error("--shard needs --suite")
    if arguments.publish:
        if arguments.env is None:
            parser.error("--publish needs --env")
        key = Path(os.environ.get(KEY_VARIABLE, "")).expanduser()
        if not key.is_file():
            parser.error(f"set {KEY_VARIABLE} to the path of this host's report key")
    if arguments.self_test:
        import verify_self_test

        return verify_self_test.main()
    if arguments.jobs:
        print(json.dumps(hosted_jobs(ROOT)))
        return 0
    # A job that is ended before its report still says how far it came.
    logging.basicConfig(level=logging.INFO, format="%(message)s", stream=sys.stdout)
    try:
        if arguments.approvals:
            judged = None if arguments.root else judged_by_base(ROOT)
            problems = approval_problems(arguments.root or ROOT) if judged is None else judged
        elif arguments.task is None:
            parser.error("name a task")
        elif arguments.env is None:
            problems = collect(ROOT, arguments.task, GitHub(ROOT))
        else:
            problems = run_here(ROOT, arguments.task, arguments.env, arguments.suite, key, arguments.shard)
    except Refused as refusal:
        problems = [str(refusal)]
    for problem in problems:
        print(problem)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
