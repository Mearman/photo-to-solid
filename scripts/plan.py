#!/usr/bin/env python3
"""Read the tasks, suites, tests, clauses, and written faults of PLAN.md, and write the lists that follow from them.

`python3 scripts/plan.py` checks that `configs/suites.json` and `tests/faults/index.json` say what PLAN.md says, and `--write` writes them with `configs/check_files.json`. "Verification Conventions" in PLAN.md gives the rules that this file implements.
"""

from __future__ import annotations

import json
import re
import sys
from collections.abc import Iterator
from dataclasses import dataclass, field
from pathlib import Path

HOSTED = ("linux-ci", "linux-arm-ci", "windows-ci", "macos-ci")
PRIVATE = ("mac-local", "slurm-gpu")
COLLECTED = "collected"
LICENCE_MODULE = "test_check_licences"

# The hosts, which are browsers or devices where a suite does not run on the machine itself, by environment.
Environments = dict[str, list[str]]

WEB: Environments = {"linux-ci": ["chromium", "firefox", "webkit"]}
WEBMOBILE: Environments = {"linux-ci": ["android-chrome"], "macos-ci": ["mobile-safari"]}
LINUX: Environments = {"linux-ci": ["native"]}
# The environments that between them can build every target.
BUILDERS: Environments = {name: ["native"] for name in ("linux-ci", "windows-ci", "macos-ci")}
CONVENTIONAL: dict[str, Environments] = {
    "web": WEB,
    "webmobile": WEBMOBILE,
    "purity": LINUX,
    "boundary": LINUX,
    "licence": BUILDERS,
    "targets": BUILDERS,
}
PLACES: dict[str, Environments] = {
    **{name: {name: ["native"]} for name in (*HOSTED, *PRIVATE, COLLECTED)},
    "all hosts": {"linux-ci": ["native", "android-emulator"], "windows-ci": ["native"], "macos-ci": ["native", "ios-simulator"]},
    "all browsers": {"linux-ci": ["chromium", "firefox", "webkit", "android-chrome"], "macos-ci": ["mobile-safari"]},
    "real gpus": {"mac-local": ["native"], "slurm-gpu": ["native"]},
    "ios simulator": {"macos-ci": ["ios-simulator"]},
    "android emulator": {"linux-ci": ["android-emulator"]},
}
PROGRAMS = {
    "chromium": "chromium",
    "firefox": "firefox",
    "webkit": "webkit",
    "mobile safari": "mobile-safari",
    "chrome": "android-chrome",
    "tauri": "tauri",
}
CONVENTIONAL_COMMANDS = {
    "web": "playwright test tests/browser/{names}.spec.ts",
    "webmobile": "wdio tests/browser/{names}.mobile.conf.ts",
    "purity": "scripts/check_purity.sh --self-test {names}",
    "targets": "scripts/check_targets.sh {names}",
    "licence": "python3 -m unittest -v tests.licence.test_t{number}",
    "boundary": "python3 scripts/check_geometry_boundary.py --self-test && scripts/build_dist.sh pwa && python3 scripts/check_geometry_boundary.py",
}

TASK = re.compile(r"^### (T-\d{3}) ")
CLAIM = r"A-\d{3}"
NAME = r"`(?:[a-z0-9]+::[a-z0-9_]+|test_[a-z0-9_]+)`"
AND = r"(?:, and |, | and )"
# A sentence that opens with test names, after an optional heading and the claims that they establish, defines those tests.
DEFINITION = re.compile(rf"(?:Further tests: |A further test, )?(?:{CLAIM}{AND}?\s?)*(?P<names>{NAME}(?:{AND}(?:{CLAIM} )?{NAME})*)")
# What the conventions state for a test without text of its own.
STATED = {
    "purity": "proves that those crates pass every purity rule",
    "targets": "proves that they compile for every target",
}


@dataclass
class Suite:
    """One suite of one task."""

    name: str
    command: str
    environments: Environments


@dataclass
class Test:
    """One test with the clauses that it asserts and the faults written beside it."""

    name: str
    claims: list[str]
    clauses: list[str]
    faults: list[str]
    # Where the text beside the name limits the test to, or None where it is required wherever its suites run.
    only: Environments | None = None

    @property
    def prefix(self) -> str:
        """The suite, or the shared prefix of several."""
        return self.name.split("::")[0]


@dataclass
class Task:
    """One task section of PLAN.md."""

    id: str
    implements: list[str] = field(default_factory=list)
    suites: list[Suite] = field(default_factory=list)
    tests: list[Test] = field(default_factory=list)
    # Each prefix that stands for several suites.
    shared: dict[str, list[str]] = field(default_factory=dict)

    def suites_of(self, test: Test) -> list[Suite]:
        """The suites in which `test` must pass."""
        names = self.shared.get(test.prefix, [test.prefix])
        if test.prefix == "web":
            names = ["web", "webmobile"]
        found = [suite for suite in self.suites if suite.name in names]
        if not found:
            raise ValueError(f"{self.id}: {test.name} belongs to no suite")
        return found

    def places_of(self, test: Test, suite: Suite) -> set[tuple[str, str]]:
        """The environments and hosts of `suite` in which `test` is required."""
        every = {(environment, host) for environment, hosts in suite.environments.items() for host in hosts}
        if test.only is None:
            return every
        return every & {(environment, host) for environment, hosts in test.only.items() for host in hosts}


def pieces(text: str, end: str) -> list[str]:
    """Split `text` after each `end` that a space or the end of the text follows, outside brackets and backticks."""
    found: list[str] = []
    start = depth = 0
    code = False
    for index, character in enumerate(text):
        if character == "`":
            code = not code
        elif code:
            continue
        elif character in "([":
            depth += 1
        elif character in ")]":
            depth -= 1
        elif character == end and depth == 0 and text[index + 1 : index + 2] in ("", " "):
            found.append(text[start : index + 1].strip())
            start = index + 1
    rest = text[start:].strip()
    return [*found, rest] if rest else found


def clauses_and_faults(sentences: list[str]) -> tuple[list[str], list[str]]:
    """Divide a test's sentences into the clauses that it asserts and its written faults."""
    clauses: list[str] = []
    faults: list[str] = []
    for sentence in sentences:
        written = sentence.startswith("Fault:")
        for part in pieces(sentence.removeprefix("Fault:"), ";"):
            (faults if written else clauses).append(part.rstrip(".;").strip())
    return clauses, faults


def item_tests(text: str) -> list[Test]:
    """Read the tests that one list item or paragraph defines."""
    tests: list[Test] = []
    claims: list[str] = []
    named: list[tuple[str, list[str]]] = []
    body: list[str] = []
    only: Environments | None = None
    last_only = False

    def finish() -> None:
        clauses, faults = clauses_and_faults(body)
        for name, own in named:
            places = only if (name, own) == named[-1] or not last_only else None
            tests.append(Test(name, own, clauses or [STATED[name.split("::")[0]]], faults, places))

    for sentence in pieces(text, "."):
        match = DEFINITION.match(sentence)
        if match is None:
            body.append(sentence)
            continue
        finish()
        claims = re.findall(CLAIM, sentence[: match.start("names")]) or claims
        own = claims
        named = []
        for token in re.findall(rf"{CLAIM}|{NAME}", match["names"]):
            if token.startswith("`"):
                name = token.strip("`")
                named.append((name if "::" in name else f"{LICENCE_MODULE}::{name}", own))
            else:
                own = [token]
        rest = sentence[match.end() :]
        limited = re.match(r"^, (the latter )?on ([^:]+) only: ", rest)
        only, last_only = (resolve(limited[2], ""), limited[1] is not None) if limited else (None, False)
        # Words between the names and the colon are no part of a clause.
        rest = re.sub(r"^(?:, (?:(?:the latter )?on|also for) [^:]+)?: ?", "", rest).strip()
        body = [rest] if rest.strip(".") else []
    finish()
    return tests


def resolve(cell: str, suite: str) -> Environments:
    """Turn an environment cell of a suite table into environments with their hosts."""
    if cell == "Conventions":
        return CONVENTIONAL[suite]
    result: Environments = {}
    for part in cell.split(";"):
        programs, on, places = part.strip().rpartition(" on ")
        hosts = [PROGRAMS[name.lower()] for name in re.split(AND, programs)] if on else []
        for place in re.split(AND, places):
            for environment, own in PLACES[place.strip().removeprefix("the ").strip("`").lower()].items():
                known = result.setdefault(environment, [])
                known.extend(host for host in hosts or own if host not in known)
    return result


def command(cell: str, suite: str, task: str) -> str:
    """Turn a command cell into the text of the command, which the conventions give where the cell only names files or crates."""
    named = re.fullmatch(r"(?:On )?(`[a-z-]+`(?:, `[a-z-]+`)*)(?:, against .+)?", cell)
    if suite in CONVENTIONAL_COMMANDS and (named or cell.startswith("Conventions")):
        names = " ".join(re.findall(r"`([^`]+)`", named[1] if named else ""))
        return CONVENTIONAL_COMMANDS[suite].format(names=names, number=task[2:])
    return cell


def steps(text: str) -> list[str]:
    """The shell commands that a command's text asks for: its first one and each that follows "then"."""
    if not text.startswith("`"):
        return [text]
    found = [match[1] for match in re.finditer(r"(?:^|, then )`([^`]+)`", text)]
    if ", then the same script on the workspace" in text:
        found.append(found[0].replace(" --self-test", ""))
    return found


def parse(text: str) -> dict[str, Task]:
    """Read every task of PLAN.md."""
    tasks: dict[str, Task] = {}
    current: Task | None = None
    for line in text.splitlines():
        heading = TASK.match(line)
        shared = re.match(r"`([a-z]+)::` tests run in the (.+) suites\.", line)
        if heading:
            current = tasks.setdefault(heading[1], Task(heading[1]))
        elif current is None or not line or line.startswith(("depends: ", "verify: ")):
            continue
        elif line.startswith("implements: "):
            current.implements = line.split()[1:]
        elif line.startswith("| `"):
            suites, cell, where = (part.strip() for part in line.strip("| ").split(" | "))
            for name in re.findall(r"`([^`]+)`", suites):
                current.suites.append(Suite(name, command(cell, name, current.id), resolve(where, name)))
        elif shared:
            current.shared[shared[1]] = re.findall(r"`([^`]+)`", shared[2])
        elif not line.startswith("|"):
            current.tests.extend(item_tests(line.removeprefix("- ")))
    if "T-002" in tasks:
        # This task names its own command in place of a suite table.
        tasks["T-002"].suites.append(Suite(LICENCE_MODULE, f"`python3 -m unittest -v tests.{LICENCE_MODULE}`", LINUX))
    return tasks


def named_paths(text: str) -> set[str]:
    """Every path under `configs/`, `scripts/`, or `tests/` that PLAN.md names without a placeholder."""
    found: set[str] = set()
    for quoted in re.findall(r"`([^`]+)`", text):
        for token in quoted.split():
            if re.search(r"[<>]|NNN|/X\.|tests\.x$|tests/x\.py$", token):
                continue
            module = re.fullmatch(r"tests((?:\.[a-z0-9_]+)+)", token)
            if module:
                found.add("tests" + module[1].replace(".", "/") + ".py")
            elif re.match(r"(?:configs|scripts|tests)/.", token):
                found.add(token)
    return found


def suites_list(tasks: dict[str, Task]) -> dict[str, object]:
    """The content of `configs/suites.json`."""
    return {
        task.id: {suite.name: {"command": suite.command, "steps": steps(suite.command), "environments": suite.environments} for suite in task.suites}
        for task in tasks.values()
    }


def patches(task: str, test: str, number: int) -> str:
    """The pattern, relative to `tests/faults/patches/`, of the patches for the clause or written fault with this number."""
    return f"{task}/{test.replace('::', '/')}/{number}[a-z].patch"


def faults_of(task: Task, test: Test) -> Iterator[dict[str, str]]:
    """The index entries of one test: its clauses from 1, and then its written faults."""
    for number, clause in enumerate(test.clauses, 1):
        if task.id == "T-002":
            yield {"clause": clause, "fault": "Each rejected case is an accepted one with one violation."}
        else:
            yield {
                "clause": clause,
                "fault": "Each patch removes one behaviour that the clause asserts, or one check that rejects.",
                "patches": patches(task.id, test.name, number),
            }
    for number, fault in enumerate(test.faults, len(test.clauses) + 1):
        yield {"written": fault, "patches": patches(task.id, test.name, number)}


def fault_index(tasks: dict[str, Task]) -> dict[str, object]:
    """The content of `tests/faults/index.json`."""
    return {
        task.id: {test.name: {"claims": test.claims, "faults": list(faults_of(task, test))} for test in task.tests}
        for task in tasks.values()
    }


# The folders that hold only checks, and the other files that are checks. Cargo takes from the root's own files which tools, lints, and settings every test runs with, down to the program that runs a test.
CHECK_FOLDERS = ("configs/", "scripts/", "tests/", ".github/workflows/", ".cargo/")
CHECK_FILES = ("PLAN.md", "apps/android/jni.json", "Cargo.toml", "clippy.toml", "rust-toolchain.toml")


def is_check(path: str) -> bool:
    """Whether a path is one of the project's checks."""
    return path in CHECK_FILES or path.startswith(CHECK_FOLDERS)


def check_paths(root: Path) -> set[str]:
    """Every check in a tree but the plan itself."""
    files = (path for folder in CHECK_FOLDERS for path in (root / folder).rglob("*"))
    found = {path.relative_to(root).as_posix() for path in files if path.is_file() and "__pycache__" not in path.parts}
    return found | {path for path in CHECK_FILES if path != "PLAN.md" and (root / path).is_file()}


def check_files(root: Path, text: str) -> dict[str, list[str]]:
    """The content of `configs/check_files.json` for a tree in which only T-001 has landed."""
    landed = check_paths(root) | {"configs/check_files.json"}
    return {"landed": sorted(landed), "listed": sorted((named_paths(text) - landed) | {"apps/android/jni.json"})}


def main(arguments: list[str]) -> int:
    root = Path(__file__).resolve().parent.parent
    text = (root / "PLAN.md").read_text(encoding="utf-8")
    tasks = parse(text)
    outputs = {"configs/suites.json": suites_list(tasks), "tests/faults/index.json": fault_index(tasks)}
    if arguments == ["--write"]:
        for path, content in outputs.items():
            (root / path).write_text(json.dumps(content, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
        listing = json.dumps(check_files(root, text), indent=1) + "\n"
        (root / "configs/check_files.json").write_text(listing, encoding="utf-8")
        return 0
    if arguments:
        print(__doc__, file=sys.stderr)
        return 2
    stale = [path for path, content in outputs.items() if json.loads((root / path).read_text(encoding="utf-8")) != content]
    for path in stale:
        print(f"{path} does not say what PLAN.md says")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
