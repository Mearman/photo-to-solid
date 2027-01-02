#!/usr/bin/env python3
"""Check the sources of the parametric compiler and of the browser's exact worker: that nothing in them runs text as code (A-010), that the worker holds only `replicad`, its loader, and the bridge glue (A-029), and that contours are traced in one place (A-060).

`check_brep_sources.py` checks the workspace. `--self-test` proves instead that each spoiled copy of it, made by the edits in `tests/fixtures/sinks.json`, is refused by the test that the edit names. The check prints one line for each test in the form that `scripts/verify_task.py` reads. The self-test prints a line only for a test that misses an edit, because the check follows it in the same suite.

Two exceptions are allowed. The pinned loader of the exact kernel builds its bindings with `new Function`, and is accepted by its digest alone. The worker imports a loader whose bytes it has just compared with their pinned digest, or that the user picked, at the one place that LOADING names.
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

from check_purity import files, without_comments

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/fixtures/sinks.json"

COMPILER = "crates/cad-ir/"
WORKER = "packages/brep-worker/"
KERNEL = "replicad-opencascadejs"
LOADER = "dist/replicad_single.js"
# The one file of the worker that imports what is no literal, with the function that has compared its bytes.
LOADING = (f"{WORKER}src/loader.js", "imported")
# Everything that the worker may name in an import, beside its own files.
IMPORTS = {"replicad"}
# The files of the worker's package.
GLUE = {"README.md", "package.json", "package-lock.json", "src/loader.js", "src/solid.js", "src/index.js"}

# Each way in which text becomes code, a program is started, or a library is loaded, by the language that has it.
SCRIPT_SINKS = {
    "evaluates text": r"(?<![\w.$])eval\b|\.\s*eval\s*\(|\[\s*[\"']eval[\"']\s*\]",
    "makes a function from text": r"(?<![\w$])(?:Async|Generator|AsyncGenerator)?Function\s*(?:\(|\.\s*(?:apply|call|bind))|\bnew\s+Function\b|\.\s*constructor\s*\.\s*constructor\b|\.\s*constructor\s*\(\s*[\"'`]",
    "gives a timer text": r"\bset(?:Timeout|Interval)\s*\(\s*[\"'`]",
    "loads a script by name": r"\bimportScripts\b|\bdocument\s*\.\s*write\b|\bcreateElement\s*\(\s*[\"']script",
    "starts a program": r"\bchild_process\b|\bDeno\s*\.\s*(?:run|Command)\b|\bBun\s*\.\s*spawn\b|\bprocess\s*\.\s*binding\b",
}
RUST_SINKS = {
    "starts a program": r"\bprocess\s*::|\bCommand\s*::\s*new\b",
    "loads a library": r"\blibloading\b|\bdlopen\b|\bLoadLibrary\w*\b",
    "calls foreign code": r"\bextern\s+\"|\bunsafe\b",
    "evaluates text": r"\bjs_sys\s*::\s*eval\b|\brun_script\b",
}
IMPORT = re.compile(r"(?<![\w$.])import\s*\(\s*(?P<asked>[^)]*)\)|\b(?:import|export)\b[^;'\"()]*?\bfrom\s*[\"'](?P<named>[^\"']+)[\"']|(?<![\w$.])import\s*[\"'](?P<bare>[^\"']+)[\"']")
SCRIPTS = (".js", ".mjs", ".cjs", ".ts", ".mts", ".tsx", ".jsx")
# Names that only a tracer has, in any language.
TRACER = re.compile(r"marching[\s_-]*squares|moore[\s_-]*neighbou?r|find_?contours?\b|trace_?(?:contour|outline|bitmap)|\bpotrace\b|\bimagetracer", re.IGNORECASE)
TRACING = "crates/cad-ir/src/contour/"
# Documents, tests, checks, and manifests may speak of a tracer. The browser of a vendored library may not hold one either.
SPEAKING = ("tests/", "scripts/", "configs/", "manifests/", "reports/", ".github/")

Rule = Callable[[Path], Iterator[str]]


def sources(root: Path) -> list[tuple[str, Path]]:
    """The files of the compiler and of the worker, their tests aside."""
    named = [(name, path) for name, path in files(root) if name.startswith((COMPILER, WORKER))]
    return [(name, path) for name, path in named if "/tests/" not in name and "/node_modules/" not in name]


def matches(name: str, code: str, sinks: dict[str, str]) -> Iterator[str]:
    """Every sink that the code has."""
    for what, pattern in sinks.items():
        for found in re.finditer(pattern, code):
            line = code.count("\n", 0, found.start()) + 1
            yield f"{name}:{line}: {what}"


def no_dynamic_execution(root: Path) -> Iterator[str]:
    """Places where the compiler or the worker could run what a part says."""
    checked = 0
    for name, path in sources(root):
        text = path.read_text(encoding="utf-8", errors="replace")
        if path.suffix == ".rs":
            checked += 1
            yield from matches(name, without_comments(text), RUST_SINKS)
        if path.suffix in SCRIPTS:
            checked += 1
            code = without_comments(text, strings=False)
            yield from matches(name, code, SCRIPT_SINKS)
            for found in IMPORT.finditer(code):
                asked = found["asked"]
                if asked is None or re.fullmatch(r"\s*[\"'][^\"'$]+[\"']\s*", asked):
                    continue
                within = re.findall(r"\bfunction\s+(\w+)", code[: found.start()])
                if (name, within[-1] if within else "") != LOADING:
                    yield f"{name}: imports {asked.strip()}, which is no fixed name"
    if not checked:
        yield "the workspace has neither a compiler nor a worker"
    yield from pinned_loader(root)


def pinned_loader(root: Path) -> Iterator[str]:
    """What is wrong with the pin of the one file that may make functions from text."""
    entries = json.loads((root / "manifests/deps.json").read_text(encoding="utf-8"))["entries"]
    pins = {item["path"]: item for entry in entries if entry["name"] == KERNEL for item in entry.get("files", [])}
    if LOADER not in pins:
        yield f"manifests/deps.json: {KERNEL} pins no digest for {LOADER}"
        return
    if extra := sorted(set(pins) - {LOADER, "dist/replicad_single.wasm"}):
        yield f"manifests/deps.json: {KERNEL} ships {', '.join(extra)}"
    installed = root / WORKER / "node_modules" / KERNEL / LOADER
    if installed.is_file() and hashlib.sha256(installed.read_bytes()).hexdigest() != pins[LOADER]["sha256"]:
        yield f"{installed.relative_to(root).as_posix()}: has not the pinned digest"


def worker_glue_only(root: Path) -> Iterator[str]:
    """Whatever is in the worker beside `replicad`, the loader, and the glue."""
    package = root / WORKER
    if not (package / "package.json").is_file():
        yield f"{WORKER}package.json: missing"
        return
    manifest = json.loads((package / "package.json").read_text(encoding="utf-8"))
    asked = {name for kind in ("dependencies", "optionalDependencies", "peerDependencies") for name in manifest.get(kind, {})}
    if asked != {"replicad", KERNEL}:
        yield f"{WORKER}package.json: depends on {', '.join(sorted(asked)) or 'nothing'}"
    for name, path in files(package):
        if name not in GLUE:
            yield f"{WORKER}{name}: is neither the loader nor the glue"
        if path.suffix in SCRIPTS:
            code = without_comments(path.read_text(encoding="utf-8"), strings=False)
            for found in IMPORT.finditer(code):
                named = found["named"] or found["bare"]
                if named and not named.startswith("./") and named not in IMPORTS:
                    yield f"{WORKER}{name}: loads {named}"


def tracer_is_rust(root: Path) -> Iterator[str]:
    """Contour tracing outside the crate that owns it."""
    owner = root / TRACING / "mod.rs"
    if not owner.is_file() or not re.search(r"\bpub fn trace\b", owner.read_text(encoding="utf-8")):
        yield f"{TRACING}mod.rs: has no tracer"
    for name, path in files(root):
        if name.startswith((TRACING, *SPEAKING)) or path.suffix not in (".rs", *SCRIPTS, ".c", ".cc", ".cpp", ".h", ".hpp", ".swift", ".kt", ".java"):
            continue
        if found := TRACER.search(without_comments(path.read_text(encoding="utf-8", errors="replace"))):
            yield f"{name}: has a contour tracer of its own ({found[0]})"


TESTS: dict[str, Rule] = {
    "sinks::no_dynamic_execution": no_dynamic_execution,
    "sinks::worker_glue_only": worker_glue_only,
    "sinks::tracer_is_rust": tracer_is_rust,
}


def spoil(edit: dict[str, str], tree: Path) -> Callable[[], None]:
    """Makes one edit in the copy, and gives what undoes it."""
    path = tree / edit["file"]
    before = path.read_text(encoding="utf-8") if path.is_file() else None
    if edit.get("replace", "") not in (before or ""):
        raise SystemExit(f"{edit['file']} does not hold what the edit {edit['name']} replaces")
    after = (before or "").replace(edit["replace"], edit["with"], 1) if "replace" in edit else (before or "") + edit["with"]
    path.write_text(after, encoding="utf-8")
    return path.unlink if before is None else lambda: path.write_text(before, encoding="utf-8") and None


def self_test() -> int:
    """Whether every spoiled copy is refused by the test that its edit names, and by a reason that the unspoiled copy does not give."""
    missed: set[str] = set()
    with tempfile.TemporaryDirectory() as folder:
        tree = Path(folder)
        for part in ("crates", "packages", "manifests"):
            shutil.copytree(ROOT / part, tree / part, ignore=shutil.ignore_patterns("node_modules", "target"))
        # The rules ask Git for the files.
        subprocess.run(["git", "init", "--quiet"], cwd=tree, check=True)
        sound = {test: set(rule(tree)) for test, rule in TESTS.items()}
        for edit in json.loads(FIXTURES.read_text(encoding="utf-8")):
            undo = spoil(edit, tree)
            if not set(TESTS[edit["test"]](tree)) - sound[edit["test"]]:
                missed.add(edit["test"])
                print(f"the edit {edit['name']} is not refused", file=sys.stderr)
            undo()
    for test in sorted(missed):
        print(f"test {test} ... FAILED")
    return 1 if missed else 0


def main() -> int:
    """Run the check, or the self-test."""
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    if sys.argv[1:]:
        # A mistyped option must not pass for a check that found nothing.
        print(__doc__, file=sys.stderr)
        return 0 if sys.argv[1:] in (["--help"], ["-h"]) else 2
    only = os.environ.get("PHOTO_TO_SOLID_ONLY")
    if only and only not in TESTS:
        print(f"PHOTO_TO_SOLID_ONLY names {only}, and the tests are {', '.join(TESTS)}", file=sys.stderr)
        return 2
    failed = False
    for test, rule in TESTS.items():
        if only not in (None, "", test):
            continue
        found = list(rule(ROOT))
        for reason in found:
            print(reason, file=sys.stderr)
        print(f"test {test} ... {'FAILED' if found else 'ok'}")
        failed |= bool(found)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
