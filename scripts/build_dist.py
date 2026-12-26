#!/usr/bin/env python3
"""Build everything that a manifest ships for one target into `dist/<target>/`, in the layout that `scripts/check_licences.py` judges.

`build_dist.py TARGET [--manifest FILE] [--profile PROFILE]` reads `name`, `source`, `targets`, and `status` of each entry in the manifest's `entries`. A source is a path in the workspace: a crate or a folder of crates, which are built as libraries, or any other file or folder, which is copied. An entry that names an npm package and pins `files` is taken from the package that the lockfile of its owner in `configs/kernel_adapters.json` installs, if every file has its pinned digest. Of a folder of crates, one whose `Cargo.toml` has `[package.metadata.dist]` is built only for the `targets` listed there, and a crate for tests lists none.

An entry that owns files below `vendor/` is compiled into the crate that binds it, so only its licence text and copyright notices are written, to `licences/`. An npm module of such a library gets them too.

`dist/<target>/bundle.json` lists each shipped file with its digest and entry. Beside the fields that the gate reads, it holds the `commit`, the entries that are `absent` because the workspace has no source for them, and the digest of each file under `evidence/`. That folder is not shipped. It holds what Cargo resolved for the target and, for each library, the source files that the compiler opened and, where a linker made the library, the linker's map. Each component that a map shows inside a library gets its licence texts and notices in `licences/` too.
"""

from __future__ import annotations

import argparse
import fnmatch
import hashlib
import html
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

from check_licences import depfile_paths, linked_objects, owned_patterns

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
    opened = {Path(name).resolve() for name in depfile_paths(depfile.read_text(encoding="utf-8"))}
    # A build script that compiles vendored sources names their folder, which stands for every file in it.
    opened |= {file for folder in opened if folder.is_dir() for file in folder.rglob("*") if file.is_file()}
    for path in sorted(path for path in opened if not path.is_dir()):
        name = (path.relative_to(ROOT) if path.is_relative_to(ROOT) else path).as_posix()
        # The gate looks for a file outside the workspace by its path without the drive and the leading slash.
        copy = kept / "sources" / re.sub(r"^[A-Za-z]:", "", name).lstrip("/")
        copy.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(path, copy)
        names.append(re.sub(r"([ #])", r"\\\1", name.replace("$", "$$")))
    (kept / depfile.name).write_text(f"{depfile.stem}: {' '.join(names)}\n", encoding="utf-8")


def compilers(triple: str) -> dict[str, str]:
    """The variables that name the C++ compiler of a target that this machine's own compiler cannot build for."""
    if triple != TRIPLES["android"]:
        return dict(os.environ)
    kit = Path(os.environ.get("ANDROID_HOME", "")) / "ndk"
    found = sorted(kit.glob(f"*/toolchains/llvm/prebuilt/*/bin/{triple}35-clang++"))
    if not found:
        raise RuntimeError(f"the kernels are C++, and there is no Android NDK in {kit}: set ANDROID_HOME")
    name = triple.replace("-", "_")
    return {**os.environ, f"CXX_{name}": str(found[-1]), f"AR_{name}": str(found[-1].parent / "llvm-ar")}


def target_directory() -> Path:
    """The folder in which Cargo builds."""
    command = ["cargo", "metadata", "--quiet", "--locked", "--no-deps", "--format-version", "1"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, check=True)
    return Path(json.loads(result.stdout)["target_directory"])


def keep_map(written: Path, crate: Path, packages: dict[str, Path], kept: Path) -> dict[str, Path]:
    """Copy a linker's map to `kept`, and return the folder of each package or toolchain that an object in it comes from, by the object's new name.

    Cargo puts the libraries of all packages into one folder, under names that do not tell the package. `packages` gives the folder of the package that each library was built from, and the copy names the library as if it lay there, relative to the workspace where that is in it, as `keep_opened` names sources. The objects of the linked `crate` itself, which Cargo keeps no library of, are named in the same way. Any other name stays as the linker wrote it, for the gate to judge.
    """
    content = written.read_text(encoding="utf-8")
    own = crate.name.replace("-", "_")
    folders: dict[str, Path] = {}
    for name in sorted(linked_objects(content), key=len, reverse=True):
        path = Path(name)
        folder = packages.get(name, crate if path.name.startswith(f"{own}.") else None)
        if folder is not None:
            renamed = folder / path.name
            new = (renamed.relative_to(ROOT) if renamed.is_relative_to(ROOT) else renamed).as_posix()
            content = content.replace(name, new)
            folders[new] = folder
        else:
            folders[name] = path.parent
    kept.parent.mkdir(parents=True, exist_ok=True)
    kept.write_text(content, encoding="utf-8")
    return folders


def build_crate(source: Path, triple: str, bundle: Path, folder: str) -> dict[str, Path]:
    """Build the crate at `source` for `triple`, copy its libraries to `folder` of the bundle, and keep what the compiler opened for each and what the linker put into one that it made. Return what `keep_map` does, which is empty for a crate that is not linked."""
    crate = source.resolve()
    library = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8")).get("lib", {})
    linked = "cdylib" in library.get("crate-type", [])
    # Named by the workspace too, since several may share the folder, and Cargo links again only when something changed.
    map_file = target_directory() / triple / f"{crate.name}-{hashlib.sha256(str(crate).encode()).hexdigest()[:16]}.map"
    command = ["cargo", "rustc" if linked else "build", "--quiet", "--release", "--lib", "--target", triple, "--manifest-path", str(crate / "Cargo.toml"), "--message-format=json"]
    if linked:
        # An argument for this crate alone, so that its dependencies are the ones of every other build.
        command += ["--", f"-Clink-arg=-Map={map_file}"]
    result = subprocess.run(command, cwd=ROOT, env=compilers(triple), stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
    built: list[Path] = []
    packages: dict[str, Path] = {}
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact":
            package = Path(message["manifest_path"]).parent
            packages |= {name: package for name in message["filenames"]}
            if package == crate:
                built = [Path(name) for name in message["filenames"] if not name.endswith(".rmeta")]
    if not built:
        raise RuntimeError(f"{source} gave no library")
    (bundle / folder).mkdir(parents=True)
    objects: dict[str, Path] = {}
    for path in built:
        shutil.copy(path, bundle / folder / path.name)
        # Cargo writes a dependency file beside each library, which also names the sources of the workspace crates inside it.
        keep_opened(path.with_suffix(".d"), bundle / EVIDENCE / "compiled" / folder / path.name)
        if linked:
            objects |= keep_map(map_file, crate, packages, bundle / EVIDENCE / "linked" / folder / f"{path.name}.map")
    return objects


def ships(package: dict[str, object], target: str) -> bool:
    """Whether a crate of the workspace is part of the distribution for `target`, by its own `[package.metadata.dist]`."""
    metadata = package["metadata"] or {}
    assert isinstance(metadata, dict)
    rules = metadata.get("dist", {"targets": list(TRIPLES)})
    if unknown := set(rules["targets"]) - set(TRIPLES):
        raise ValueError(f"{package['name']} names unknown targets: {sorted(unknown)}")
    return target in rules["targets"]


def ships(package: dict[str, object], target: str) -> bool:
    """Whether a crate of the workspace is part of the distribution for `target`, by its own `[package.metadata.dist]`."""
    metadata = package["metadata"] or {}
    assert isinstance(metadata, dict)
    rules = metadata.get("dist", {"targets": list(TRIPLES)})
    if unknown := set(rules["targets"]) - set(TRIPLES):
        raise ValueError(f"{package['name']} names unknown targets: {sorted(unknown)}")
    return target in rules["targets"]


def crates_for(target: str, folder: Path) -> list[Path]:
    """The crates in `folder` that ship for `target`."""
    command = ["cargo", "metadata", "--quiet", "--locked", "--no-deps", "--format-version", "1"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
    crates = []
    for package in json.loads(result.stdout)["packages"]:
        crate = Path(package["manifest_path"]).parent
        if ships(package, target) and crate.parent == folder.resolve():
            crates.append(crate)
    return sorted(crates)


def keep_graph(target: str, evidence: Path) -> None:
    """Keep the workspace's lockfile and the dependency graph that Cargo resolves for `target`, without the crates of the workspace that do not ship there and what only they use."""
    evidence.mkdir(exist_ok=True)
    shutil.copy(ROOT / "Cargo.lock", evidence / "Cargo.lock")
    command = ["cargo", "metadata", "--quiet", "--locked", "--format-version", "1", "--filter-platform", TRIPLES[target]]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, check=True)
    graph = json.loads(result.stdout)
    members = set(graph["workspace_members"])
    left_out = {package["id"] for package in graph["packages"] if package["id"] in members and not ships(package, target)}
    nodes = {node["id"]: node for node in graph["resolve"]["nodes"]}
    kept: set[str] = set()
    waiting = list(members - left_out)
    while waiting:
        identifier = waiting.pop()
        if identifier not in kept | left_out:
            kept.add(identifier)
            waiting += [edge["pkg"] for edge in nodes[identifier]["deps"]]
    for node in nodes.values():
        node["deps"] = [edge for edge in node["deps"] if edge["pkg"] in kept]
    graph["resolve"]["nodes"] = [node for identifier, node in nodes.items() if identifier in kept]
    graph["packages"] = [package for package in graph["packages"] if package["id"] in kept]
    graph["workspace_members"] = [identifier for identifier in graph["workspace_members"] if identifier in kept]
    (evidence / "cargo-metadata.json").write_text(json.dumps(graph), encoding="utf-8")


def owning_package(entry: dict[str, object]) -> Path | None:
    """The folder whose `package.json` asks for an entry's npm package, if the entry pins files of one."""
    packages = entry.get("packages", [])
    assert isinstance(packages, list)
    if not entry.get("files") or not any(str(package).startswith("pkg:npm/") for package in packages):
        return None
    adapters = json.loads((ROOT / "configs/kernel_adapters.json").read_text(encoding="utf-8"))
    owners = [ROOT / owner for owner, listed in adapters.items() if listed["browser_module"] == entry["name"]]
    return next((owner for owner in owners if (owner / "package-lock.json").is_file()), None)


def copy_package(entry: dict[str, object], owner: Path, folder: Path) -> None:
    """Install an entry's npm package from its owner's lockfile and copy the pinned files to `folder`."""
    files = entry["files"]
    assert isinstance(files, list)
    with tempfile.TemporaryDirectory(prefix="npm-") as name:
        scratch = Path(name)
        for part in ("package.json", "package-lock.json"):
            shutil.copy(owner / part, scratch)
        subprocess.run([shutil.which("npm") or "npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund", "--loglevel=error"], cwd=scratch, stdout=subprocess.DEVNULL, check=True)
        for file in files:
            source = scratch / "node_modules" / str(entry["name"]) / file["path"]
            if hashlib.sha256(source.read_bytes()).hexdigest() != file["sha256"]:
                raise RuntimeError(f"{entry['name']}: {file['path']} differs from its pinned digest")
            copy = folder / file["path"]
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(source, copy)


def notices(folder: Path) -> str:
    """Every comment in the C++ files beneath `folder` that states a copyright, once each. Some come with the terms of code that a library took over."""
    found: dict[str, None] = {}
    for path in sorted(folder.rglob("*")):
        if path.suffix in (".h", ".cpp"):
            for comment in re.findall(r"/\*.*?\*/|(?:^[ \t]*//[^\n]*\n)+", path.read_text(encoding="utf-8"), re.S | re.M):
                if re.search(r"copyright", comment, re.I):
                    found["\n".join(line.rstrip() for line in comment.strip().splitlines())] = None
    return "\n\n".join(found) + "\n"


def keep_licence(entry: dict[str, object], vendored: str, text: Path, output: Path) -> None:
    """Write an entry's licence text, and the copyright notices of the vendored library that it is or was built from, to `licences/`."""
    own = output / "licences" / str(entry["name"])
    own.mkdir(parents=True)
    shutil.copy(text, own / "LICENSE")
    (own / "COPYRIGHT").write_text(notices(ROOT / "vendor" / vendored), encoding="utf-8")


def library_notices(crate: str, version: str) -> dict[str, str]:
    """The licence texts and notices of one crate inside Rust's standard library, from the file that the toolchain holds for all of them, by the names that they get in `licences/`.

    That file also has the terms of packages for other platforms, so only the crate's own section is taken. A crate of Rust's own repository has no section and gets the toolchain's licence texts with the section on that repository. A version that the toolchain does not hold raises an error, since the manifest's terms are then those of another one.
    """
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
    folder = Path(sysroot, "share/doc/rust")
    page = (folder / "COPYRIGHT-library.html").read_text(encoding="utf-8")
    own, _, others = page.partition('<h2 id="out-of-tree-dependencies">')
    # A crate's name can have a dash where its library has an underscore.
    sections = {found[2]: section for section in others.split("<h3>")[1:] if (found := re.match(r"\W*([\w-]+?)-(\d[^<]*)</h3>", section)) and found[1].replace("-", "_") == crate}
    if version in sections:
        return {name: html.unescape(text) for name, text in re.findall(r"<code>([^<]+)</code></summary>\s*<pre>(.*?)</pre>", sections[version], re.S)}
    held = subprocess.run(["rustc", "--version"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.split()[1]
    if sections or (crate == "std" and version != held):
        raise RuntimeError(f"the manifest gives {crate} {version}, but Rust's standard library holds {', '.join(sections) or held}")
    texts = {f"LICENSE-{name}": (folder / "licenses" / f"{name}.txt").read_text(encoding="utf-8") for name in ("MIT", "Apache-2.0", "LLVM-exception", "Unicode-3.0")}
    stated = html.unescape(re.sub(r"<[^>]+>", "", own.partition('<h2 id="longer-version">')[2]))
    return {**texts, "COPYRIGHT": re.sub(r"\s*\n\s*", "\n", stated)}


def package_notices(folder: Path) -> dict[str, str]:
    """The licence texts and notices at the top of a package, by the names that they get in `licences/`."""
    names = re.compile(r"(UN)?LICEN[CS]E|COPYRIGHT|COPYING|NOTICE", re.I)
    return {path.name: path.read_text(encoding="utf-8") for path in sorted(folder.iterdir()) if path.is_file() and names.match(path.name)}


def keep_linked_notices(entries: list[dict[str, object]], objects: dict[str, Path], output: Path) -> None:
    """Write the texts of each entry that a linker put into a library of the bundle to `licences/`. The gate names every component whose texts are missing."""
    for entry in entries:
        for name, folder in objects.items():
            if folder.is_relative_to(ROOT / "crates") or not any(fnmatch.fnmatchcase(name, pattern) for pattern in owned_patterns(entry)):
                continue
            inside = re.fullmatch(r"lib(\w+)-[0-9a-f]+\.rlib", Path(name).name) if "rustlib" in folder.parts else None
            own = output / "licences" / str(entry["name"])
            for file, text in (library_notices(inside[1], str(entry["version"])) if inside else package_notices(folder)).items():
                own.mkdir(parents=True, exist_ok=True)
                (own / file).write_text(text, encoding="utf-8")


def keep_pinned_notices(entries: list[dict[str, object]], target: str, output: Path) -> None:
    """Copy the texts that `manifests/licences/` holds of an entry that ships for the target. They are those of what went into a prebuilt module, whose package leaves them out."""
    for entry in entries:
        texts = ROOT / "manifests/licences" / str(entry["name"])
        targets = entry["targets"]
        assert isinstance(targets, list)
        if entry["status"] == "shipped" and target in targets and texts.is_dir():
            shutil.copytree(texts, output / "licences" / str(entry["name"]))


def vendored_library(entry: dict[str, object]) -> str | None:
    """The folder below `vendor/` whose files an entry owns."""
    owned = entry.get("owns", [])
    assert isinstance(owned, list)
    return next((str(pattern).split("/")[1] for pattern in owned if str(pattern).startswith("vendor/")), None)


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
    objects: dict[str, Path] = {}
    entries = json.loads(manifest.read_text(encoding="utf-8"))["entries"]
    for entry in entries:
        if entry["status"] != "shipped" or target not in entry["targets"]:
            continue
        source = ROOT / entry["source"]
        if owner := owning_package(entry):
            copy_package(entry, owner, output / entry["name"])
            # The adapter that owns a module names the vendored library that the module is a build of.
            library = json.loads((ROOT / "configs/kernel_adapters.json").read_text(encoding="utf-8"))[owner.relative_to(ROOT).as_posix()]["native_library"].lower()
            text = ROOT / "vendor" / library / "LICENSE"
            keep_licence(entry, library, text, output)
        elif library := vendored_library(entry):
            keep_licence(entry, library, ROOT / "vendor" / library / "LICENSE", output)
        elif not source.exists():
            absent.append(entry["name"])
        elif (source / "Cargo.toml").is_file():
            objects |= build_crate(source, TRIPLES[target], output, entry["name"])
        elif any(source.glob("*/Cargo.toml")):
            for crate in crates_for(target, source):
                objects |= build_crate(crate, TRIPLES[target], output, f"{entry['name']}/{crate.name}")
        elif source.is_dir():
            shutil.copytree(source, output / entry["name"])
        else:
            (output / entry["name"]).mkdir()
            shutil.copy(source, output / entry["name"] / source.name)
    keep_linked_notices(entries, objects, output)
    keep_pinned_notices(entries, target, output)
    files = [{"path": path, "sha256": digest, "entry": path.split("/")[1 if path.startswith("licences/") else 0]} for path, digest in digests(output).items() if not path.startswith(f"{EVIDENCE}/")]
    keep_graph(target, output / EVIDENCE)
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
