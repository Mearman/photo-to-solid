#!/usr/bin/env python3
"""Build everything that a manifest ships for one target into `dist/<target>/`, in the layout that `scripts/check_licences.py` judges.

`build_dist.py TARGET [--manifest FILE] [--profile PROFILE]` reads `name`, `source`, `targets`, and `status` of each entry in the manifest's `entries`. A source is a path in the workspace: a crate or a folder of crates, which are built as libraries, or any other file or folder, which is copied. Of a folder of crates, one whose `Cargo.toml` has `[package.metadata.dist]` is built only for the `targets` listed there, and a crate for tests lists none.

`dist/<target>/bundle.json` lists each shipped file with its digest and entry. Beside the fields that the gate reads, it holds the `commit`, the entries that are `absent` because the workspace has no source for them, and the digest of each file under `evidence/`. That folder is not shipped. It holds what Cargo resolved for the target and, for each library, the source files that the compiler opened.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

from check_licences import depfile_paths

ROOT = Path(__file__).resolve().parent.parent
TRIPLES = {
    "pwa": "wasm32-unknown-unknown",
    "linux": "x86_64-unknown-linux-gnu",
    "android": "aarch64-linux-android",
    "windows": "x86_64-pc-windows-msvc",
    "macos": "aarch64-apple-darwin",
    "ios": "aarch64-apple-ios",
}
LISTING = "bundle.json"
EVIDENCE = "evidence"


def keep_opened(depfile: Path, kept: Path) -> None:
    """Copy the source files that a Cargo dependency file names to `kept/sources/`, and write that file to `kept` with each path relative to the workspace where it lies there."""
    names = []
    for opened in sorted(set(depfile_paths(depfile.read_text(encoding="utf-8")))):
        path = Path(opened).resolve()
        name = (path.relative_to(ROOT) if path.is_relative_to(ROOT) else path).as_posix()
        # The gate looks for a file outside the workspace by its path without the drive and the leading slash.
        copy = kept / "sources" / re.sub(r"^[A-Za-z]:", "", name).lstrip("/")
        copy.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(path, copy)
        names.append(re.sub(r"([ #])", r"\\\1", name.replace("$", "$$")))
    (kept / depfile.name).write_text(f"{depfile.stem}: {' '.join(names)}\n", encoding="utf-8")


def build_crate(source: Path, triple: str, bundle: Path, folder: str) -> None:
    """Build the crate at `source` for `triple`, copy its libraries to `folder` of the bundle, and keep what the compiler opened for each."""
    command = ["cargo", "build", "--quiet", "--release", "--lib", "--target", triple, "--manifest-path", str(source / "Cargo.toml"), "--message-format=json"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
    built: list[Path] = []
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and Path(message["manifest_path"]).parent == source.resolve():
            built = [Path(name) for name in message["filenames"] if not name.endswith(".rmeta")]
    if not built:
        raise RuntimeError(f"{source} gave no library")
    (bundle / folder).mkdir(parents=True)
    for path in built:
        shutil.copy(path, bundle / folder / path.name)
        # Cargo writes a dependency file beside each library, which also names the sources of the workspace crates inside it.
        keep_opened(path.with_suffix(".d"), bundle / EVIDENCE / "compiled" / folder / path.name)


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


def keep_graph(triple: str, evidence: Path) -> None:
    """Keep the workspace's lockfile and the dependency graph that Cargo resolves for `triple`."""
    evidence.mkdir(exist_ok=True)
    shutil.copy(ROOT / "Cargo.lock", evidence / "Cargo.lock")
    command = ["cargo", "metadata", "--quiet", "--locked", "--format-version", "1", "--filter-platform", triple]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, check=True)
    (evidence / "cargo-metadata.json").write_bytes(result.stdout)


def digests(folder: Path) -> dict[str, str]:
    """The digest of every file beneath `folder`, by its path there."""
    return {path.relative_to(folder).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest() for path in sorted(folder.rglob("*")) if path.is_file()}


def build(target: str, manifest: Path, profile: str) -> list[str]:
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
            build_crate(source, TRIPLES[target], output, entry["name"])
        elif any(source.glob("*/Cargo.toml")):
            for crate in crates_for(target, source):
                build_crate(crate, TRIPLES[target], output, f"{entry['name']}/{crate.name}")
        elif source.is_dir():
            shutil.copytree(source, output / entry["name"])
        else:
            (output / entry["name"]).mkdir()
            shutil.copy(source, output / entry["name"] / source.name)
    files = [{"path": path, "sha256": digest, "entry": path.split("/")[0]} for path, digest in digests(output).items() if not path.startswith(f"{EVIDENCE}/")]
    keep_graph(TRIPLES[target], output / EVIDENCE)
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    # Libraries and copied files fetch nothing and fill no slot. A built application does both.
    listing = {"target": target, "profile": profile, "commit": commit, "slots": {}, "files": files, "fetches": [], "absent": absent, "evidence": digests(output / EVIDENCE)}
    (output / LISTING).write_text(json.dumps(listing, indent=1) + "\n", encoding="utf-8")
    return absent


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TRIPLES)
    parser.add_argument("--manifest", type=Path, default=ROOT / "manifests/deps.json")
    parser.add_argument("--profile", choices=("shipped", "research"), default="shipped", help="what the manifest describes; a research build takes the effective manifest that check_licences.py writes")
    arguments = parser.parse_args()
    if not arguments.manifest.is_file():
        parser.error(f"there is no manifest at {arguments.manifest}: name one with --manifest")
    for name in build(arguments.target, arguments.manifest, arguments.profile):
        print(f"{arguments.target}: {name} is absent")
    return 0


if __name__ == "__main__":
    sys.exit(main())
