#!/usr/bin/env python3
"""Check that core crates hold no platform-specific construct (A-123), that only the orchestrator commits manifests (A-162), and that shipped code outside the listed directories is Rust (A-025).

`check_purity.py [--self-test] CRATE...` checks the named crates and, in every run, the manifest and language rules on the whole workspace. `--self-test` first proves that each violation in `tests/fixtures/purity/` is found. It prints one line for each test in the form that `scripts/verify_task.py` reads.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Callable, Iterator
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/fixtures/purity"

SHIPPED_LANGUAGES = {
    "JavaScript": (".js", ".mjs", ".cjs", ".jsx"),
    "TypeScript": (".ts", ".mts", ".cts", ".tsx"),
    "Swift": (".swift",),
    "Objective-C": (".m", ".mm"),
    "Kotlin": (".kt", ".kts"),
    "Java": (".java",),
    "C": (".c", ".h"),
    "C++": (".cc", ".cpp", ".cxx", ".hh", ".hpp", ".hxx", ".inl", ".ipp"),
}
LANGUAGE_OF = {suffix: language for language, suffixes in SHIPPED_LANGUAGES.items() for suffix in suffixes}
UNSHIPPED = ("scripts/", "tests/", "target/", "dist/", ".git/", ".setup/", "node_modules/")

BANNED_MODULES = ("env", "fs", "net", "os", "process", "thread")
PLATFORM_GATE = re.compile(r"\b(?:target_os|target_arch|target_family|target_env|target_vendor|target_abi)\b|\b(?:unix|windows|wasm)\b(?=\s*[,)])")
MANIFEST_COMMIT = re.compile(r"\bcommit_manifest\b")
MANIFEST_OWNERS = ("crates/orchestrator/", "crates/artefact-store/src/store.rs", "crates/artefact-store/src/conformance.rs", "crates/artefact-store/tests/")
# The name of the test that covers several crates; one crate alone gives its own name.
CRATE_TESTS = {"core-contracts": "core_crates", "ingestion-calibration": "ingestion_crates"}


def files(root: Path) -> Iterator[tuple[str, Path]]:
    """Every file below `root` that Git holds or would take, with its path relative to `root`. So build output stays out, and no folder's name hides a source file."""
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=root, check=True, capture_output=True, text=True, encoding="utf-8")
    for name in sorted(set(listed.stdout.split("\0")) - {""}):
        path = root / name
        # The index still names a file that was deleted without a commit.
        if path.is_file():
            yield name, path


def without_comments(text: str, strings: bool = True) -> str:
    """Blank out the comments of Rust or C-like code, and its string and character literals too where `strings` is set, keeping every line where it was."""
    pattern = r"//[^\n]*|/\*.*?\*/"
    if strings:
        pattern += r"|r(#*)\".*?\"\1|\"(?:\\.|[^\"\\])*\"|'(?:\\.[^']*|[^'\\\n])'"
    return re.sub(pattern, lambda match: re.sub(r"[^\n]", " ", match[0]), text, flags=re.S)


def shipped(path: str) -> bool:
    """Whether a file can reach a user: all but scripts, tests, a crate's own tests, and Playwright's configuration, which has to lie in the root."""
    return path != "playwright.config.ts" and not path.startswith(UNSHIPPED) and not re.match(r"crates/[^/]+/(?:tests|benches|examples)/", path)


def line_of(text: str, position: int) -> int:
    """The number of the line that holds `position`."""
    return text.count("\n", 0, position) + 1


# `use std as x`, `extern crate std as x`, and `use std::{self as x}`, after which a banned module goes by a path that does not begin with `std`.
RENAMED_STD = re.compile(r"\bstd\s+as\b|\bstd\s*::\s*(?:\{[^;]*?)?\bself\s+as\b")


def used_std_paths(code: str) -> Iterator[tuple[int, str]]:
    """Every path below `std` that Rust code names, with grouped imports expanded."""
    for match in re.finditer(r"\bstd\s*::\s*(\{)?", code):
        if match[1] is None:
            name = re.match(r"\w+", code[match.end():])
            if name:
                yield match.start(), name[0]
            continue
        depth, start = 1, match.end()
        expected = True
        for token in re.finditer(r"[{},]|\w+", code[start:]):
            if token[0] == "{":
                depth += 1
            elif token[0] == "}":
                depth -= 1
                if depth == 0:
                    break
            elif token[0] == ",":
                expected = depth == 1
            elif expected and depth == 1:
                yield start + token.start(), token[0]
                expected = False


def source_rule(root: Path, crate: str) -> Iterator[str]:
    """Violations of the source rule in one core crate: platform gates, banned modules, and target-specific dependencies."""
    folder = root / "crates" / crate
    manifest = (folder / "Cargo.toml").read_text(encoding="utf-8")
    for match in re.finditer(r"^\s*\[target\.", manifest, re.M):
        yield f"crates/{crate}/Cargo.toml:{line_of(manifest, match.start())}: target-specific dependency table"
    for name, path in files(folder):
        if not name.endswith(".rs") or name.startswith("tests/"):
            continue
        code = without_comments(path.read_text(encoding="utf-8"))
        where = f"crates/{crate}/{name}"
        for match in re.finditer(r"\bcfg(?:_attr)?!?\s*\(", code):
            depth, end = 1, match.end()
            while depth and end < len(code):
                depth += {"(": 1, ")": -1}.get(code[end], 0)
                end += 1
            gate = PLATFORM_GATE.search(code, match.end(), end)
            if gate:
                yield f"{where}:{line_of(code, gate.start())}: platform gate {gate[0]}"
        for match in RENAMED_STD.finditer(code):
            yield f"{where}:{line_of(code, match.start())}: another name for std"
        for position, module in used_std_paths(code):
            if module in BANNED_MODULES:
                yield f"{where}:{line_of(code, position)}: banned module std::{module}"


def run(command: list[str], root: Path, **variables: str) -> subprocess.CompletedProcess[str]:
    """Run a tool in `root` and capture what it prints."""
    return subprocess.run(command, cwd=root, env={**os.environ, **variables}, text=True, capture_output=True, encoding="utf-8")


def clippy_rule(root: Path, crate: str) -> Iterator[str]:
    """Clippy's findings of a disallowed type, method, or macro."""
    lints = ["-D", "clippy::disallowed_types", "-D", "clippy::disallowed_methods", "-D", "clippy::disallowed_macros"]
    result = run(["cargo", "clippy", "--quiet", "--lib", "-p", crate, "--message-format=json", "--", *lints], root, CLIPPY_CONF_DIR=str(root / "configs/purity"))
    found = False
    for line in result.stdout.splitlines():
        message = json.loads(line).get("message") or {}
        code = (message.get("code") or {}).get("code", "")
        if code.startswith("clippy::disallowed_") and message.get("level") == "error":
            found = True
            span = message["spans"][0]
            yield f"{span['file_name']}:{span['line_start']}: {message['message']}"
    if result.returncode and not found:
        yield f"{crate}: clippy failed\n{result.stderr}"


def deny_rule(root: Path, crate: str) -> Iterator[str]:
    """`cargo-deny`'s findings of a banned dependency."""
    manifest = root / "crates" / crate / "Cargo.toml"
    result = run(["cargo", "deny", "--manifest-path", str(manifest), "--config", str(root / "configs/purity/deny.toml"), "check", "bans", "sources"], root)
    if result.returncode:
        errors = [line for line in result.stderr.splitlines() if line.startswith("error")]
        yield f"{crate}: cargo-deny: {'; '.join(errors) or result.stderr}"


def crate_rules(root: Path, crate: str) -> list[str]:
    """Every purity violation of one core crate."""
    return [*source_rule(root, crate), *clippy_rule(root, crate), *deny_rule(root, crate)]


def manifest_rule(root: Path) -> list[str]:
    """Calls of the manifest commit outside the orchestrator and the store's own suite."""
    found = []
    for name, path in files(root):
        if not name.endswith(".rs") or not name.startswith(("crates/", "apps/")) or name.startswith(MANIFEST_OWNERS):
            continue
        code = without_comments(path.read_text(encoding="utf-8"))
        found += [f"{name}:{line_of(code, match.start())}: manifest commit outside the orchestrator" for match in MANIFEST_COMMIT.finditer(code)]
    return found


def shim_rule(name: str, text: str) -> Iterator[str]:
    """Loops and arithmetic in a shim, which may only convert arguments, call the bound library, and copy results."""
    code = without_comments(re.sub(r"^[ \t]*#[^\n]*(?:\\\n[^\n]*)*", lambda match: re.sub(r"[^\n]", " ", match[0]), text, flags=re.M))
    # A pointer arrow holds signs that are no arithmetic. Two dots keep the columns.
    code = code.replace("->", "..")
    for match in re.finditer(r"\b(?:for|while|do|goto|repeat)\b", code):
        yield f"{name}:{line_of(code, match.start())}: loop"
    for match in re.finditer(r"\+\+|--|[\w)\]](?<!return)\s*(?:[-+/%^|]|<<|>>)=?\s*[\w(.*&+-]", code):
        yield f"{name}:{line_of(code, match.start())}: arithmetic"
    # A star between two values multiplies, unless the first is a type: a built-in one, one with a capital, or one that ends in `_t`.
    for match in re.finditer(r"(?:=|\breturn\b|[(,[?])\s*(?:const\s+)?([\w.:]+|\([^()]*\)|[\w.:]+\([^()]*\)|[\w.:]+\[[^\]]*\])\s*\*\s*[\w(.]", code):
        if not re.fullmatch(r"(?:\w+::)*(?:void|bool|char|short|int|long|float|double|auto|[A-Z]\w*|\w+_t)", match[1]):
            yield f"{name}:{line_of(code, match.start())}: multiplication"
    for match in re.finditer(r"[\w)\]]\s*[*&]=(?!=)", code):
        yield f"{name}:{line_of(code, match.start())}: arithmetic"


def language_rule(root: Path) -> list[str]:
    """Shipped files in another language than Rust outside the listed directories, and what breaks those directories' own rules."""
    listed = [entry["path"] for entry in json.loads((root / "configs/language_boundary.json").read_text(encoding="utf-8"))["directories"]]
    patterns = [re.compile(re.escape(path).replace(r"\*", "[^/]+")) for path in listed]
    digests: dict[str, str] = {}
    pins = root / "vendor/digests.json"
    if pins.is_file():
        digests = json.loads(pins.read_text(encoding="utf-8"))
    found = []
    seen = set()
    for name, path in files(root):
        if name.startswith("vendor/") and name != "vendor/digests.json":
            seen.add(name)
            if digests.get(name) != hashlib.sha256(path.read_bytes()).hexdigest():
                found.append(f"{name}: does not match its pinned digest")
            continue
        language = LANGUAGE_OF.get(path.suffix.lower())
        if language is None or not shipped(name):
            continue
        if re.match(r"crates/[^/]+/shim/", name):
            found += shim_rule(name, path.read_text(encoding="utf-8"))
        elif not any(pattern.match(name) for pattern in patterns):
            found.append(f"{name}: {language} outside the listed directories")
    return found + [f"{name}: pinned but missing" for name in digests if name not in seen]


def report(test: str, problems: list[str]) -> bool:
    """Print the outcome of one test and return whether it passed."""
    for problem in problems:
        print(f"  {test}: {problem}")
    print(f"test purity::{test} ... {'FAILED' if problems else 'ok'}", flush=True)
    return not problems


def make_repository(folder: Path) -> None:
    """Make a folder a Git repository, since `files` asks Git what a tree holds."""
    subprocess.run(["git", "init", "--quiet"], cwd=folder, check=True)


def scratch_workspace(folder: Path) -> None:
    """Copy what the rules read, with one small crate in place of the real ones."""
    shutil.copytree(ROOT / "configs", folder / "configs")
    shutil.copy(ROOT / "rust-toolchain.toml", folder)
    crate = folder / "crates/sample"
    (crate / "src").mkdir(parents=True)
    (folder / "Cargo.toml").write_text('[workspace]\nresolver = "3"\nmembers = ["crates/*"]\n', encoding="utf-8")
    (crate / "Cargo.toml").write_text('[package]\nname = "sample"\nversion = "0.1.0"\nedition = "2024"\npublish = false\n', encoding="utf-8")
    (crate / "src/lib.rs").write_text("//! A crate without a violation.\n", encoding="utf-8")
    make_repository(folder)


def crate_violations() -> list[str]:
    """The crate fixtures that a rule misses. Each is a source file whose first line names what must be found."""
    missed = []
    with tempfile.TemporaryDirectory() as name:
        folder = Path(name)
        scratch_workspace(folder)
        source, manifest = folder / "crates/sample/src/lib.rs", folder / "crates/sample/Cargo.toml"
        clean_source, clean_manifest = source.read_text(encoding="utf-8"), manifest.read_text(encoding="utf-8")
        if problems := crate_rules(folder, "sample"):
            missed.append(f"the clean sample is refused: {problems}")
        rules: dict[str, Callable[[Path, str], Iterator[str]]] = {"source": source_rule, "clippy": clippy_rule, "deny": deny_rule}
        for fixture in sorted((FIXTURES / "crate").iterdir()):
            text = fixture.read_text(encoding="utf-8")
            rule, wanted = text.splitlines()[0].split(" ", 1)[1].split(": ", 1)
            source.write_text(text if fixture.suffix == ".rs" else clean_source, encoding="utf-8")
            manifest.write_text(clean_manifest + ("" if fixture.suffix == ".rs" else text), encoding="utf-8")
            for sign in wanted.split(" & "):
                if not any(sign in problem for problem in rules[rule](folder, "sample")):
                    missed.append(f"{fixture.name}: the {rule} rule does not find {sign}")
    return missed


def tree_violations(rule: Callable[[Path], list[str]], fixtures: str) -> list[str]:
    """The tree fixtures that `rule` judges wrongly. In `bad/` each folder is one violation, and in `good/` each must pass."""
    wrong = []
    for verdict in ("good", "bad"):
        for case in sorted((FIXTURES / fixtures / verdict).iterdir()):
            with tempfile.TemporaryDirectory() as name:
                folder = Path(name)
                shutil.copytree(case, folder, dirs_exist_ok=True)
                shutil.copytree(ROOT / "configs", folder / "configs", dirs_exist_ok=True)
                make_repository(folder)
                problems = rule(folder)
            if (verdict == "bad") != bool(problems):
                wrong.append(f"{fixtures}/{verdict}/{case.name}: {problems or 'not found'}")
    return wrong


def main(arguments: list[str]) -> int:
    self_test = "--self-test" in arguments
    crates = [argument for argument in arguments if argument != "--self-test"]
    if not crates or any(argument.startswith("-") for argument in crates):
        print(__doc__, file=sys.stderr)
        return 2
    name = CRATE_TESTS.get(crates[0], crates[0].replace("-", "_"))
    outcomes = [
        report(name, [*(crate_violations() if self_test else []), *(problem for crate in crates for problem in crate_rules(ROOT, crate))]),
        report("single_manifest_writer", [*(tree_violations(manifest_rule, "manifest") if self_test else []), *manifest_rule(ROOT)]),
        report("language_boundary", [*(tree_violations(language_rule, "language") if self_test else []), *language_rule(ROOT)]),
    ]
    return 0 if all(outcomes) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
