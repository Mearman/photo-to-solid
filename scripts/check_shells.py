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
    # User decision D5 accepts ARCore without these two, which send sensor data to Google.
    "Cloud Anchors or Geospatial": re.compile(r"\b\w*(?:CloudAnchor|Geospatial|TerrainAnchor|RooftopAnchor)\w*"),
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


# The versions of A-032, each with the lockfile of the shell that uses it.
PINNED = (("apps/desktop/Cargo.lock", "tauri", "2.13.1"), ("apps/ios/bridge/Cargo.lock", "swift-bridge", "0.1.59"), ("apps/android/bindings/Cargo.lock", "diplomat", "0.18.1"))
# How a shell would hand-write what a generator of bindings writes: a C interface from Rust, or its declaration in Swift.
HAND_BOUND = re.compile(r'#\[(?:unsafe\()?no_mangle|\bextern\s+"(?:C|system)"|@_(?:cdecl|silgen_name)\b')


def pinned_versions(root: Path) -> list[str]:
    """Where a shell's lockfile resolves a framework or binding generator to another version than A-032 states, or `dirs-sys` to another source than the patched one."""
    found = []
    for lock, crate, version in PINNED:
        packages = tomllib.loads((root / lock).read_text(encoding="utf-8"))["package"]
        resolved = sorted(item["version"] for item in packages if item["name"] == crate)
        if resolved != [version]:
            found.append(f"{lock}: {crate} resolves to {resolved or 'nothing'}, and A-032 pins {version}")
        # The patched source has no registry, and no dependency on option-ext.
        for item in packages:
            if item["name"] == "option-ext" or (item["name"] == "dirs-sys" and "source" in item):
                found.append(f"{lock}: {item['name']} comes from the registry, and dirs-sys has to be the patched source")
    return found


def responsibilities(root: Path) -> list[str]:
    """Bindings that a shell writes by hand, apart from the JNI functions that the list allows."""
    found = []
    allowed = listed_jni(root)
    for name, text in shell_sources(root):
        for match in HAND_BOUND.finditer(text):
            # A listed JNI function is written by hand with the reason that the list gives.
            if not any(function in text[match.end() : match.end() + 200] for function in allowed):
                found.append(f"{name}:{line_of(text, match.start())}: hand-written binding {match[0]}")
    return found


def self_test() -> list[str]:
    """Each bad fixture is refused and each good one passes."""
    wrong = []
    for kind in ("bad", "good"):
        for tree in sorted((FIXTURES / kind).iterdir()):
            checks = problems(tree) + responsibilities(tree)
            if any((tree / lock).is_file() for lock, _, _ in PINNED):
                checks += pinned_versions(tree)
            if (kind == "bad") != bool(checks):
                wrong.append(f"{tree.name}: {'passed' if not checks else checks}")
    return wrong


def main() -> int:
    wrong = self_test() if "--self-test" in sys.argv[1:] else []
    results = {"shells::no_core_logic": wrong + problems(ROOT), "shells::pinned_versions": pinned_versions(ROOT), "shells::responsibilities": responsibilities(ROOT)}
    for test, lines in results.items():
        for line in lines:
            print(f"  {line}")
        print(f"test {test} ... {'FAILED' if lines else 'ok'}")
    return 1 if any(results.values()) else 0


if __name__ == "__main__":
    sys.exit(main())
