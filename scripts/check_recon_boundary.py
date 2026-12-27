#!/usr/bin/env python3
"""Check that no JavaScript stage of upstream WebSfM is present in the workspace (A-025, A-150).

`check_recon_boundary.py` checks the workspace. `--self-test` proves instead that every tree in `tests/fixtures/recon-boundary/bad/` is refused and every one in `good/` passes. `--upstream FOLDER` checks that the stored fingerprints are those of the pinned upstream source in that folder, and with `--write` as well it stores them. The check prints one line for its test in the form that `scripts/verify_task.py` reads. The self-test prints that line only if it fails, because the check follows it in the same suite.

A stage is known by its tokens, so layout, comments, quotes, and the name of the file do not matter, nor does the code around a copied part. What the crates hold in Rust is no JavaScript stage.
"""

from __future__ import annotations

import hashlib
import json
import re
import sys
from collections.abc import Iterator
from pathlib import Path

from check_purity import files, without_comments

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/fixtures/recon-boundary"
STORED = "tests/fixtures/measured/upstream_stages.json"
# The folders and the file of upstream that hold the stages which the evidence of A-150 lists.
STAGES = ("src/core/sfm", "src/core/dense", "src/core/products/exporters.js")
CODE = (".js", ".mjs", ".cjs", ".jsx", ".ts", ".mts", ".cts", ".tsx", ".vue", ".svelte", ".html")
TOKEN = re.compile(r"[A-Za-z_$][\w$]*|\d[\w.]*|\"(?:\\.|[^\"\\])*\"|'(?:\\.|[^'\\])*'|[^\s\w]")
# A run of this many tokens is one fingerprint, and one in KEPT of them is stored.
RUN = 16
KEPT = 16
# Two programs share a run by chance now and then, but not this many of one stage.
SHARED_MAX = 5

Prints = dict[str, set[str]]


def prints(code: str) -> set[str]:
    """The fingerprints of some JavaScript."""
    tokens = [token.replace("'", '"') if token[0] == "'" else token for token in TOKEN.findall(without_comments(code, strings=False))]
    runs = (hashlib.sha256(" ".join(tokens[at : at + RUN]).encode()).hexdigest()[:8] for at in range(len(tokens) - RUN + 1))
    return {run for run in runs if int(run, 16) % KEPT == 0}


def stages(upstream: Path) -> Prints:
    """The fingerprints of each stage in a copy of upstream. Its tests are no stages, and neither are files too short to know, which hold a few constants."""
    found = {}
    for name in STAGES:
        place = upstream / name
        for path in sorted(place.rglob("*.js")) if place.is_dir() else [place]:
            runs = prints(path.read_text(encoding="utf-8"))
            if not path.name.endswith((".test.js", ".testutil.js")) and len(runs) >= SHARED_MAX:
                found[path.relative_to(upstream).as_posix()] = runs
    return found


def stored(path: Path) -> Prints:
    """The fingerprints that a file holds."""
    known: dict[str, list[str]] = json.loads(path.read_text(encoding="utf-8"))
    return {name: set(runs) for name, runs in known.items()}


def problems(root: Path, known: Prints) -> Iterator[str]:
    """The files of a tree that hold a stage, and what loads upstream as a package."""
    for name, path in files(root):
        if name.startswith("tests/fixtures/recon-boundary/"):
            continue
        if path.name in ("package.json", "package-lock.json"):
            document = json.loads(path.read_text(encoding="utf-8"))
            kinds = ("dependencies", "devDependencies", "optionalDependencies", "peerDependencies")
            asked = {package: str(wanted) for kind in kinds for package, wanted in document.get(kind, {}).items()}
            asked |= {package: str(entry.get("resolved", "")) for package, entry in document.get("packages", {}).items()}
            for package, wanted in asked.items():
                if "websfm" in f"{package} {wanted}".lower():
                    yield f"{name}: depends on upstream as {package}"
        elif path.suffix in CODE:
            own = prints(path.read_text(encoding="utf-8"))
            for stage, runs in known.items():
                if len(own & runs) >= SHARED_MAX:
                    yield f"{name}: holds {len(own & runs)} runs of upstream's {stage}"


def self_test() -> list[str]:
    """The fixture trees that the rule judges wrongly. Their stage is made up. `expected` in a refused tree holds what must be said of it."""
    known = {"stage.js": prints((FIXTURES / "stage.js").read_text(encoding="utf-8"))}
    wrong = []
    for verdict in ("good", "bad"):
        for case in sorted((FIXTURES / verdict).iterdir()):
            found = list(problems(case, known))
            wanted = (case / "expected").read_text(encoding="utf-8").strip() if verdict == "bad" else ""
            if verdict == "good" and found:
                wrong.append(f"good/{case.name}: {found}")
            if verdict == "bad" and (not wanted or not any(wanted in problem for problem in found)):
                wrong.append(f"bad/{case.name}: not refused for '{wanted}': {found}")
    return wrong


def report(found: list[str], quiet: bool) -> int:
    """Print the outcome."""
    for problem in found:
        print(f"  no_script_geometry: {problem}")
    if found or not quiet:
        print(f"test boundary::no_script_geometry ... {'FAILED' if found else 'ok'}")
    return 1 if found else 0


def main(arguments: list[str]) -> int:
    match arguments:
        case ["--self-test"]:
            return report(self_test(), quiet=True)
        case ["--upstream", folder]:
            same = stages(Path(folder)) == stored(ROOT / STORED)
            if not same:
                print(f"{STORED} differs from the upstream source in {folder}", file=sys.stderr)
            return 0 if same else 1
        case ["--upstream", folder, "--write"]:
            runs = {name: sorted(own) for name, own in stages(Path(folder)).items()}
            (ROOT / STORED).write_text(json.dumps(runs, indent=0) + "\n", encoding="utf-8")
            return 0
        case []:
            known = stored(ROOT / STORED)
            # Without fingerprints of every part that A-150 lists, a stage could be present unseen.
            blind = [f"{STORED}: holds nothing of {part}" for part in STAGES if not any(name.startswith(part) for name in known)]
            return report([*blind, *problems(ROOT, known)], quiet=False)
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
