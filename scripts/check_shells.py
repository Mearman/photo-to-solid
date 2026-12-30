#!/usr/bin/env python3
"""Check that the shells under `apps/` hold no core logic (A-025, A-163), depend only on allowed crates, and hand-write no JNI function but those that `apps/android/jni.json` lists with a reason.

`check_shells.py [--self-test]` checks the workspace. `--self-test` first proves that each file in `tests/fixtures/shells/bad/` is refused and each in `tests/fixtures/shells/good/` passes. It prints one line for each test in the form that `scripts/verify_task.py` reads.

The source rules name what gives core logic away: the arithmetic of geometry, the decoders of images that the platforms offer, the formats of the exports, and the commit of a job's manifest. They cannot prove that no logic is there, which review still has to judge.
"""

from __future__ import annotations

import json
import re
import sys
import tomllib
from collections.abc import Iterator
from pathlib import Path

from check_purity import LANGUAGE_OF, files, line_of, without_comments

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/fixtures/shells"
JNI_LIST = "apps/android/jni.json"
# What a shell may depend on: the slot of the exact kernel, what drives a future, and the bindings and frameworks of A-032.
ALLOWED_CRATES = frozenset({"application", "application-native", "core-contracts", "serde", "exact-slot", "pollster", "tauri", "tauri-build", "swift-bridge", "swift-bridge-build", "diplomat", "diplomat-runtime", "jni", "dirs-sys"})
RULES = {
    "geometry": re.compile(r"\b(?:sqrt|cbrt|hypot|atan2?|acos|asin|cos|sin|cross_product|dot_product)\s*\(|\.(?:sqrt|cbrt|hypot|atan2?|acos|asin|cos|sin)\b"),
    "platform image decoder": re.compile(r"\b(?:createImageBitmap|ImageDecoder|BitmapFactory|CGImageSource\w*|UIImage\s*\(\s*(?:data|contentsOfFile)|AVAssetImageGenerator|image::(?:open|load))\b"),
    "export format": re.compile(r"ISO-10303|\bendfacet\b|3dmanufacturing|\b3dmodel\.model\b"),
    "orchestration": re.compile(r"\bcommit_manifest\b"),
}
JNI = re.compile(r"\bfn\s+(Java_\w+)|\bexternal\s+fun\s+(\w+)|\bnative\s+[\w<>\[\]]+\s+(\w+)\s*\(")


def shell_sources(root: Path) -> Iterator[tuple[str, str]]:
    """Every source file of a shell with its text, comments blanked. The text keeps its strings, in which the formats of exports would stand."""
    for name, path in files(root):
        if name.startswith("apps/") and (path.suffix in LANGUAGE_OF or path.suffix == ".rs"):
            yield name, without_comments(path.read_text(encoding="utf-8"), strings=False)


def listed_jni(root: Path) -> set[str]:
    """The names of the JNI functions that the list allows, each of which has a reason."""
    listed = json.loads((root / JNI_LIST).read_text(encoding="utf-8"))["functions"]
    return {item["name"] for item in listed if item.get("reason", "").strip()}


def problems(root: Path) -> list[str]:
    """Every breach of the shells' rules beneath `root`."""
    found = []
    allowed = listed_jni(root)
    for name, text in shell_sources(root):
        for rule, pattern in RULES.items():
            found += [f"{name}:{line_of(text, match.start())}: {rule}: {match[0].strip()}" for match in pattern.finditer(text)]
        for match in JNI.finditer(text):
            function = next(group for group in match.groups() if group)
            if function not in allowed:
                found.append(f"{name}:{line_of(text, match.start())}: JNI function {function} is not listed with a reason in {JNI_LIST}")
    for name, path in files(root):
        if name.startswith("apps/") and name.endswith("Cargo.toml"):
            manifest = tomllib.loads(path.read_text(encoding="utf-8"))
            tables = [manifest, *manifest.get("target", {}).values()]
            asked = {stated.get("package", crate) if isinstance(stated, dict) else crate for table in tables for kind in ("dependencies", "build-dependencies") for crate, stated in table.get(kind, {}).items()}
            found += [f"{name}: {crate} is not an allowed dependency of a shell" for crate in sorted(asked - ALLOWED_CRATES)]
    return found


def self_test() -> list[str]:
    """Each bad fixture is refused and each good one passes."""
    wrong = []
    for kind in ("bad", "good"):
        for tree in sorted((FIXTURES / kind).iterdir()):
            found = problems(tree)
            if (kind == "bad") != bool(found):
                wrong.append(f"{tree.name}: {'passed' if not found else found}")
    return wrong


def main() -> int:
    wrong = self_test() if "--self-test" in sys.argv[1:] else []
    wrong += problems(ROOT)
    for line in wrong:
        print(f"  {line}")
    print(f"test shells::no_core_logic ... {'FAILED' if wrong else 'ok'}")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
