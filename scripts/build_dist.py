#!/usr/bin/env python3
"""Build everything that a manifest ships for one target into `dist/<target>/`, and list each file with its digest.

`build_dist.py TARGET [--manifest FILE]` reads `name`, `source`, `targets`, and `status` of each entry in the manifest's `entries`. A source is a path in the workspace: a crate or a folder of crates, which are built as libraries, or any other file or folder, which is copied. Of a folder of crates, one whose `Cargo.toml` has `[package.metadata.dist]` is built only for the `targets` listed there, and a crate for tests lists none. The list is `dist/<target>/files.json`.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TRIPLES = {
    "pwa": "wasm32-unknown-unknown",
    "linux": "x86_64-unknown-linux-gnu",
    "android": "aarch64-linux-android",
    "windows": "x86_64-pc-windows-msvc",
    "macos": "aarch64-apple-darwin",
    "ios": "aarch64-apple-ios",
}
LISTING = "files.json"


def build_crate(source: Path, triple: str, output: Path) -> None:
    """Build the crate at `source` for `triple` and copy its libraries to `output`."""
    command = ["cargo", "build", "--quiet", "--release", "--lib", "--target", triple, "--manifest-path", str(source / "Cargo.toml"), "--message-format=json"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
    built: list[Path] = []
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and Path(message["manifest_path"]).parent == source.resolve():
            built = [Path(name) for name in message["filenames"] if not name.endswith(".rmeta")]
    if not built:
        raise RuntimeError(f"{source} gave no library")
    output.mkdir(parents=True)
    for path in built:
        shutil.copy(path, output / path.name)


def crates_for(target: str, folder: Path) -> list[Path]:
    """The crates in `folder` that ship for `target`."""
    command = ["cargo", "metadata", "--quiet", "--locked", "--no-deps", "--format-version", "1"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
    crates = []
    for package in json.loads(result.stdout)["packages"]:
        crate = Path(package["manifest_path"]).parent
        rules = (package["metadata"] or {}).get("dist", {"targets": list(TRIPLES)})
        if unknown := set(rules["targets"]) - set(TRIPLES):
            raise ValueError(f"{crate.name} names unknown targets: {sorted(unknown)}")
        if crate.parent == folder.resolve() and target in rules["targets"]:
            crates.append(crate)
    return sorted(crates)


def build(target: str, manifest: Path) -> list[str]:
    """Build the bundle with its listing, and return the names of the entries without a source."""
    output = ROOT / "dist" / target
    if output.exists():
        shutil.rmtree(output)
    output.mkdir(parents=True)
    absent = []
    for entry in json.loads(manifest.read_text(encoding="utf-8"))["entries"]:
        if entry["status"] != "shipped" or target not in entry["targets"]:
            continue
        source = ROOT / entry["source"]
        if not source.exists():
            absent.append(entry["name"])
        elif (source / "Cargo.toml").is_file():
            build_crate(source, TRIPLES[target], output / entry["name"])
        elif any(source.glob("*/Cargo.toml")):
            for crate in crates_for(target, source):
                build_crate(crate, TRIPLES[target], output / entry["name"] / crate.name)
        elif source.is_dir():
            shutil.copytree(source, output / entry["name"])
        else:
            (output / entry["name"]).mkdir()
            shutil.copy(source, output / entry["name"] / source.name)
    files = {path.relative_to(output).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest() for path in sorted(output.rglob("*")) if path.is_file()}
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    listing = {"target": target, "commit": commit, "files": files, "absent": absent}
    (output / LISTING).write_text(json.dumps(listing, indent=1) + "\n", encoding="utf-8")
    return absent


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TRIPLES)
    parser.add_argument("--manifest", type=Path, default=ROOT / "manifests/deps.json")
    arguments = parser.parse_args()
    if not arguments.manifest.is_file():
        parser.error(f"there is no manifest at {arguments.manifest}: name one with --manifest")
    for name in build(arguments.target, arguments.manifest):
        print(f"{arguments.target}: {name} is absent")
    return 0


if __name__ == "__main__":
    sys.exit(main())
