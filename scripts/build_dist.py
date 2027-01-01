#!/usr/bin/env python3
"""Build everything that a manifest ships for one target into `dist/<target>/`, in the layout that `scripts/check_licences.py` judges.

`build_dist.py TARGET [--manifest FILE] [--profile PROFILE]` reads `name`, `source`, `targets`, and `status` of each entry in the manifest's `entries`. A source is a path in the workspace: a crate or a folder of crates, which are built as libraries, or any other file or folder, which is copied. An entry that names an npm package and pins `files` is taken from the package that the lockfile of its owner in `configs/kernel_adapters.json` installs, if every file has its pinned digest. Of a folder of crates, one whose `Cargo.toml` has `[package.metadata.dist]` is built only for the `targets` listed there, and a crate for tests lists none.

An entry that owns files below `vendor/` is compiled into the crate that binds it, so only its licence text and copyright notices are written, to `licences/`. An npm module of such a library gets them too. An entry whose code a crate of the workspace ports is compiled into that crate, so its licence text is written there as well.

For iOS and Android the bundle also holds the application beneath the project's entry, and the kit with which a user relinks it with a kernel of their own, in `relink/` of the kernel's folder (A-016). `build_dist.py relink-kit` makes such a kit for another program, which the tests of the kernel do.

`dist/<target>/bundle.json` lists each shipped file with its digest and entry. Beside the fields that the gate reads, it holds the `commit`, the build `digest` of `scripts/build_digest.py`, the entries that are `absent` because the workspace has no source for them, and the digest of each file under `evidence/`. That folder is not shipped. It holds what Cargo resolved for the target and, for each library, the source files that the compiler opened and, where a linker made the library, the linker's map. Each component that a map shows inside a library gets its licence texts and notices in `licences/` too.
"""

from __future__ import annotations

import argparse
import copy
import fnmatch
import hashlib
import html
import io
import json
import os
import posixpath
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

import build_android
import build_ios
import build_pwa
import slot_status
from build_digest import digest as build_digest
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
# The browser worker of exact exports, the package that it wraps the kernel with, and its place in the bundle.
WORKER = "packages/brep-worker"
WRAPPER = "replicad"
WEB, WEB_CRATE = "photo-to-solid/web", "photo-to-solid/application-web/application_web.wasm"
# The shell of A-032 on the desktop, which is a workspace of its own.
DESKTOP, DESKTOP_PROGRAM, DESKTOPS = "apps/desktop", "photo-to-solid", ("linux", "windows", "macos")
WORKER_OUTPUT = "photo-to-solid/brep-worker"
# Each target whose application loads the native exact kernel, by the name that scripts/native_occt.sh has for it.
KERNEL_ADAPTER, KERNEL_SLOT = "occt-adapter", "exact-slot"
KERNEL_PLACES = {"linux": "host", "windows": "host", "macos": "host", "android": "android-arm64-v8a", "ios": "ios"}
EVIDENCE = "evidence"
# The crate and the name of the program that runs the heavy stages of the Android application.
HELPER = ("crates/application-native", "application-native")
# The name of that program in the packaged application.
PROGRAM = "program"
SHELL = "photo-to-solid/shell"
# The bindings through which the Android application calls the core, which are a workspace of their own like the desktop shell.
BINDINGS = "apps/android/bindings"
# The workspace of each shell whose crates go into the bundle of its target.
SHELL_WORKSPACES = {**dict.fromkeys(DESKTOPS, DESKTOP), "android": BINDINGS, "ios": "apps/ios/bridge"}
APPLICATION_MANIFESTS = {"ios": "apps/ios/Info.plist", "android": "apps/android/AndroidManifest.xml"}
# The script of the relink kit for each platform, and what else of the repository the kit needs to build the kernel.
RELINK_SCRIPTS = {"ios": "crates/occt-adapter/kit/relink-ios.sh", "android": "crates/occt-adapter/kit/relink-android.sh"}
KIT_SOURCES = ("scripts/native_occt.sh", "scripts/ios_simulator.sh", "scripts/android_emulator.sh", "crates/occt-adapter/shim")

# What the application reads to fill its neural slots, and the digests by which it trusts a weight.
# The licence texts of the bundle in one file, which the application shows its user (A-044).
LICENCE_LIST = "photo-to-solid/licences.json"
SLOTS, ANCHOR = "photo-to-solid/weights/slots.json", "photo-to-solid/weights/anchor.json"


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
    return {**os.environ, f"CXX_{name}": str(found[-1]), f"AR_{name}": str(found[-1].parent / "llvm-ar"), f"CARGO_TARGET_{name.upper()}_LINKER": str(found[-1])}


def target_directory() -> Path:
    """The folder in which Cargo builds."""
    command = ["cargo", "metadata", "--quiet", "--locked", "--no-deps", "--format-version", "1"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, check=True)
    return Path(json.loads(result.stdout)["target_directory"])


def name_members(content: str, packages: dict[str, Path], crate: Path, program: str) -> str:
    """The map of Microsoft's linker with the path of each library and object of the build. That linker names a library without its folder and ending, before the object that it took from it, and an object of the program without its folder, the icon and manifest that Tauri compiles for it (`resource.lib`) included."""
    libraries = {Path(name).stem: folder / Path(name).name for name, folder in packages.items() if name.endswith((".rlib", ".lib"))}
    toolchain = Path(subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.strip(), "lib/rustlib")
    libraries |= {path.stem: path for path in toolchain.glob("*/lib/*.rlib")}
    own = program.replace("-", "_") + "."

    def named(match: re.Match[str]) -> str:
        library, colon, item = match[2].rpartition(":")
        path = libraries.get(library) if colon else crate / item if item.startswith(own) or item in ("symbols.o", "resource.lib") else None
        if path is None:
            return match[0]
        return match[1] + (path.relative_to(ROOT) if path.is_relative_to(ROOT) else path).as_posix()

    return re.sub(r"^(\s*[0-9a-fA-F]{4}:[0-9a-fA-F]{8} .*\s)(\S+)[ \t]*$", named, content, flags=re.M)


def keep_map(written: Path, crate: Path, program: str, packages: dict[str, Path], kept: Path) -> dict[str, Path]:
    """Copy a linker's map to `kept`, and return the folder of each package or toolchain that an object in it comes from, by the object's new name.

    Cargo puts the libraries of all packages into one folder, under names that do not tell the package. `packages` gives the folder of the package that each library was built from, and the copy names the library as if it lay there, relative to the workspace where that is in it, as `keep_opened` names sources. Apple's linker writes the strings of a program as they are, in any encoding, so bytes that are no UTF-8 go through unchanged. The objects of the linked `crate` itself, which Cargo keeps no library of, are named in the same way. Any other name stays as the linker wrote it, for the gate to judge.
    """
    content = written.read_text(encoding="utf-8", errors="surrogateescape")
    if "Publics by Value" in content:
        content = name_members(content, packages, crate, program)
    # A library is named after its crate, and the objects of a program after the program.
    library = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8")).get("lib", {}).get("name", crate.name)
    own = tuple(f"{(program or library).replace('-', '_')}{mark}" for mark in ".-")
    folders: dict[str, Path] = {}
    for name in sorted(linked_objects(content), key=len, reverse=True):
        path = Path(name)
        # rustc writes the list of the symbols that the program must keep into an object in a temporary folder of its own.
        made = path.name.startswith(own) or (path.name == "symbols.o" and path.parent.name.startswith("rustc"))
        folder = packages.get(name, crate if made else None)
        if folder is not None:
            renamed = folder / path.name
            new = (renamed.relative_to(ROOT) if renamed.is_relative_to(ROOT) else renamed).as_posix()
            content = content.replace(name, new)
            folders[new] = folder
        else:
            folders[name] = ROOT / path.parent
    kept.parent.mkdir(parents=True, exist_ok=True)
    kept.write_text(content, encoding="utf-8", errors="surrogateescape")
    return folders


def store_signed_slot() -> list[str]:
    """How Cargo builds the crate of the exact kernel for a distribution that a store signs: without OCCT, and with the kernel that configs/exact_kernel_slot.json names, if one has passed the conformance fixture (A-016)."""
    kernel = json.loads((ROOT / "configs/exact_kernel_slot.json").read_text(encoding="utf-8"))["store_signed"]
    return ["--no-default-features", *(["--features", kernel] if kernel else [])]


def link_words(told: str) -> list[str]:
    """The arguments that rustc gave its linker, from the line in which `--print link-args` states them."""
    for line in told.splitlines():
        if not line.startswith("{") and '"-o"' in line:
            words = shlex.split(line)
            for index, word in enumerate(words):
                if "=" not in word and re.search(r"(^|[/-])(cc|clang|clang\+\+)$", word):
                    return words[index + 1 :]
    raise RuntimeError("rustc did not say how it linked the program")


def build_crate(source: Path, triple: str, bundle: Path, folder: str, settings: list[str], program: str = "") -> tuple[dict[str, Path], str]:
    """Build the crate at `source` for `triple`, copy its libraries, or its binary named `program`, to `folder` of the bundle, and keep what the compiler opened for each and what the linker put into one that it made. Return what `keep_map` does, which is empty for a crate that is not linked, and what Cargo printed, which for a program says how it was linked."""
    crate = source.resolve()
    library = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8")).get("lib", {})
    linked = bool(program) or "cdylib" in library.get("crate-type", [])
    # Named by the workspace too, since several may share the folder, and Cargo links again only when something changed.
    map_file = target_directory() / triple / f"{crate.name}-{hashlib.sha256(str(crate).encode()).hexdigest()[:16]}.map"
    chosen = ["--bin", program] if program else ["--lib"]
    command = ["cargo", "rustc" if linked else "build", "--quiet", "--release", *chosen, "--target", triple, "--manifest-path", str(crate / "Cargo.toml"), "--message-format=json-render-diagnostics", *settings]
    environment = compilers(triple)
    if program:
        # The linker must run again, so that it says how, and must leave the objects that the relink kit takes.
        os.utime(crate / "src/main.rs")
        option = "/MAP:" if "msvc" in triple else "-Wl,-map," if "apple" in triple else "-Wl,-Map="
        command += ["--", "-Csave-temps=yes", "--print", "link-args", f"-Clink-arg={option}{map_file}"]
        if "apple" in triple:
            # The oldest system that the kernel is built for.
            environment["IPHONEOS_DEPLOYMENT_TARGET"] = "17.0"
            # Rust's standard library names libraries of which the program takes no symbol, and it would ask for them at its start all the same.
            command += ["-Clink-arg=-Wl,-dead_strip_dylibs"]
    elif linked:
        # An argument for this crate alone, so that its dependencies are the ones of every other build.
        command += ["--", f"-Clink-arg={'-Map=' if 'wasm32' in triple else '-Wl,-Map='}{map_file}"]
    result = subprocess.run(command, cwd=ROOT, env=environment, stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
    built: list[Path] = []
    packages: dict[str, Path] = {}
    for line in result.stdout.splitlines():
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact":
            package = Path(message["manifest_path"]).parent
            packages |= {name: package for name in message["filenames"]}
            # A crate with a build script is built in parts, of which only one is the program.
            if package == crate and (message["executable"] or not program):
                built = [Path(message["executable"])] if program else [Path(name) for name in message["filenames"] if not name.endswith(".rmeta")]
    if not built:
        raise RuntimeError(f"{source} gave nothing to ship")
    (bundle / folder).mkdir(parents=True)
    objects: dict[str, Path] = {}
    for path in built:
        shutil.copy(path, bundle / folder / path.name)
        # Cargo writes a dependency file beside each library, which also names the sources of the workspace crates inside it.
        keep_opened(path.with_suffix(".d"), bundle / EVIDENCE / "compiled" / folder / path.name)
        if linked:
            objects |= keep_map(map_file, crate, program, packages, bundle / EVIDENCE / "linked" / folder / f"{path.name}.map")
    return objects, result.stdout


def newest_in_sdk(pattern: str) -> str:
    """The file that `pattern` matches in the newest of its folders in the Android SDK."""
    home = Path(os.environ.get("ANDROID_HOME", ""))
    found = sorted(home.glob(pattern), key=lambda path: [int(part) for part in re.findall(r"\d+", path.parent.name)])
    if not found:
        raise RuntimeError(f"there is no {pattern} in {home}: set ANDROID_HOME")
    return str(found[-1])


def nobodys(item: tarfile.TarInfo) -> tarfile.TarInfo:
    """An archive's item without the time and the user of the build that packed it."""
    item.mtime, item.uid, item.gid, item.uname, item.gname = 0, 0, 0, "", ""
    return item


def relink_kit(place: str, words: list[str], program: Path, kernel: Path, archive: Path, manifest: Path, out: Path, package: Path | None = None, further: dict[str, Path] | None = None) -> None:
    """Write to `out` the kit with which a user relinks an application with a kernel of their own (A-016): the application without a signature, the script that rebuilds, relinks, and signs it, and in `objects.tar.gz` the objects with the linker's arguments and the source of the kernel.

    `place` is what scripts/native_occt.sh calls the host, `words` are the arguments of the linker, `kernel` holds the built libraries, and `archive` is OCCT's own source. No source of the application is taken. An Android application is packed into `package`, which holds its manifest and resources, with the `further` files by their names in it.
    """
    platform = "android" if place.startswith("android-") else "ios"
    release = re.search(r"^release=(\w+)$", (ROOT / "scripts/native_occt.sh").read_text(encoding="utf-8"), re.M)
    if release is None:
        raise RuntimeError("scripts/native_occt.sh pins no release of OCCT")
    out.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / RELINK_SCRIPTS[platform], out / "relink.sh")
    (out / "relink.sh").chmod(0o755)
    libraries = sorted(path for path in kernel.iterdir() if path.suffix in (".so", ".dylib"))
    with tempfile.TemporaryDirectory(prefix="kit-") as name:
        stage = Path(name)
        kit, application = stage / "kit", stage / "application"
        (kit / "objects").mkdir(parents=True)
        arguments: list[str] = []
        taken = 0
        rest = iter(words)
        for word in rest:
            # The user has another SDK and names another output, and the folders of this build are not theirs.
            if word in ("-o", "-isysroot", "-L"):
                next(rest)
            elif word.startswith("-L") or re.match(r"-Wl,-(map,|Map=)", word):
                continue
            elif Path(word).is_file():
                arguments.append(f"{taken}-{Path(word).name}")
                shutil.copy(word, kit / "objects" / arguments[-1])
                taken += 1
            else:
                arguments.append(word)
        (kit / "objects/arguments").write_text("".join(shlex.quote(word) + "\n" for word in arguments), encoding="utf-8")
        (kit / "kernel").mkdir()
        shutil.copy(archive, kit / "kernel" / f"occt-{release[1]}.tar.gz")
        for source in KIT_SOURCES:
            (kit / source).parent.mkdir(parents=True, exist_ok=True)
            if (ROOT / source).is_file():
                shutil.copy(ROOT / source, kit / source)
            else:
                shutil.copytree(ROOT / source, kit / source)
            if source.endswith(".sh"):
                (kit / source).chmod(0o755)
        shutil.copytree(ROOT / "manifests/licences/occt", kit, dirs_exist_ok=True)
        if platform == "android":
            abi = place.removeprefix("android-")
            (kit / "abi").write_text(f"{abi}\n", encoding="utf-8")
            (kit / "machine").write_text({"arm64-v8a": "aarch64", "x86_64": "x86_64"}[abi] + "\n", encoding="utf-8")
            unsigned = out / "unsigned.apk"
            if package is None:
                subprocess.run([newest_in_sdk("build-tools/*/aapt2*"), "link", "--manifest", str(manifest), "-I", newest_in_sdk("platforms/*/android.jar"), "-o", str(unsigned)], check=True)
            else:
                shutil.copy(package, unsigned)
            with zipfile.ZipFile(unsigned, "a", zipfile.ZIP_DEFLATED) as packed:
                packed.write(program, f"lib/{abi}/libprogram.so")
                for library in libraries:
                    packed.write(library, f"lib/{abi}/{library.name}")
                for name, file in (further or {}).items():
                    packed.write(file, name)
        else:
            (kit / "place").write_text(f"{place}\n", encoding="utf-8")
            (kit / "sdk").write_text({"ios": "iphoneos", "ios-simulator": "iphonesimulator"}[place] + "\n", encoding="utf-8")
            folder = application / "PhotoToSolid.app"
            (folder / "Frameworks").mkdir(parents=True)
            shutil.copy(manifest, folder / "Info.plist")
            shutil.copy(program, folder / PROGRAM)
            (folder / PROGRAM).chmod(0o755)
            for library in libraries:
                shutil.copy(library, folder / "Frameworks" / library.name)
            with zipfile.ZipFile(out / "unsigned.zip", "w", zipfile.ZIP_DEFLATED) as packed:
                for path in sorted(application.rglob("*")):
                    packed.write(path, path.relative_to(application).as_posix())
        with tarfile.open(out / "objects.tar.gz", "w:gz") as packed:
            for path in sorted(kit.iterdir()):
                packed.add(path, path.name, filter=nobodys)


def build_android_parts(entries: list[dict[str, object]], output: Path, scratch: Path) -> tuple[dict[str, Path], Path, dict[str, Path]]:
    """Build what the Android application packs beside its program: the bindings, the bytecode, and the libraries of others. Return what `keep_map` does, the package of its resources, and the other files by their names in the application."""
    by_name = {str(entry["name"]): entry for entry in entries}
    objects = build_crate(ROOT / BINDINGS, TRIPLES["android"], output, f"{SHELL}/bindings", [])[0]
    libraries = {name: (build_android.unpack_library(by_name[name], pinned, scratch / name), scratch / name) for name in build_android.LIBRARIES}
    dex, package = build_android.bytecode(libraries, newest_in_sdk, scratch, scratch / "evidence")
    shutil.copy(dex, output / SHELL / "classes.dex")
    keep_opened(scratch / "classes.d", output / EVIDENCE / "compiled" / SHELL / "classes.dex")
    (output / EVIDENCE / "dexed" / SHELL).mkdir(parents=True)
    shutil.move(scratch / "evidence/dexed", output / EVIDENCE / "dexed" / SHELL / "classes.dex")
    compiler = Path(compilers(TRIPLES["android"])[f"CXX_{TRIPLES['android'].replace('-', '_')}"].removesuffix("++"))
    made, told, opened = build_android.bridge(by_name["jna"], by_name["libffi"], compiler, pinned, scratch)
    (output / "jna").mkdir()
    shutil.copy(made, output / "jna")
    for depfile in opened:
        keep_opened(depfile, output / EVIDENCE / "compiled/jna" / made.name)
    (output / EVIDENCE / "linked/jna").mkdir(parents=True)
    shutil.copy(told, output / EVIDENCE / "linked/jna" / f"{made.name}.map")
    (output / "arcore").mkdir()
    bridges = [shutil.copy(scratch / "arcore" / build_android.JNI_FOLDER / name, output / "arcore" / name) for name in ("libarcore_sdk_c.so", "libarcore_sdk_jni.so")]
    statement = by_name["arcore"]["statement"]
    assert isinstance(statement, dict)
    (output / EVIDENCE / "statements").mkdir()
    (output / EVIDENCE / "statements/arcore.txt").write_bytes(pinned(statement["url"], statement["sha256"]))
    native = [output / SHELL / "bindings/libphoto_to_solid.so", output / "jna" / made.name, *bridges]
    return objects, package, {"classes.dex": output / SHELL / "classes.dex", **{f"lib/{build_android.ABI}/{library.name}": library for library in native}}


def build_ios_application(kernel: dict[str, object], output: Path) -> dict[str, Path]:
    """Build the iOS application into the bundle, with the kit that relinks it. Return the folder of the package behind each object that the linker put into it."""
    module = kernel["module"]
    assert isinstance(module, dict)
    own = output / str(kernel["name"])
    with tempfile.TemporaryDirectory(prefix="ios-") as name:
        program, words, packages, library = build_ios.application("device", Path(name))
        (output / SHELL).mkdir(parents=True)
        shutil.copy(program, output / SHELL)
        keep_opened(program.with_suffix(".d"), output / EVIDENCE / "compiled" / SHELL / PROGRAM)
        content = program.with_suffix(".map").read_text(encoding="utf-8", errors="surrogateescape")
        content = build_ios.named_members(content, library, packages).replace(words[0], "apps/ios/application.o")
        linked = output / EVIDENCE / "linked" / SHELL / f"{PROGRAM}.map"
        linked.parent.mkdir(parents=True)
        linked.write_text(content, encoding="utf-8", errors="surrogateescape")
        relink_kit(KERNEL_PLACES["ios"], words, output / SHELL / PROGRAM, own, output / module["source"]["archive"], ROOT / APPLICATION_MANIFESTS["ios"], own / "relink")
    return {item: ROOT / Path(item).parent for item in linked_objects(content)}


def build_application(target: str, kernel: dict[str, object], entries: list[dict[str, object]], output: Path) -> dict[str, Path]:
    """Build the mobile application for `target` into the project's folder of the bundle, and beside the exact kernel the kit that relinks it. Return what `keep_map` does for the application."""
    if target == "ios":
        return build_ios_application(kernel, output)
    objects, told = build_crate(ROOT / HELPER[0], TRIPLES[target], output, SHELL, [], program=HELPER[1])
    module = kernel["module"]
    assert isinstance(module, dict)
    own = output / str(kernel["name"])
    settled = (KERNEL_PLACES[target], link_words(told), output / SHELL / HELPER[1], own, output / module["source"]["archive"], ROOT / APPLICATION_MANIFESTS[target], own / "relink")
    with build_android.workspace() as scratch:
        further, package, files = build_android_parts(entries, output, Path(scratch))
        relink_kit(*settled, package, files)
    return objects | further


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


def linked_crates(target: str, workspaces: dict[Path, list[str]]) -> set[tuple[str, str]]:
    """The names and versions of the crates that Cargo links for `target` from each workspace of `workspaces`, without the members that it names there, macros left out.

    `cargo metadata` gives each package the features of every use of it, build-time uses among them, so only `cargo tree` tells which dependencies reach the target's binaries.
    """
    linked: set[tuple[str, str]] = set()
    for manifest, excluded in workspaces.items():
        command = ["cargo", "tree", "--locked", "--workspace", *(word for name in excluded for word in ("--exclude", name)), "--manifest-path", str(manifest), "--target", TRIPLES[target], "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}"]
        result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
        for line in filter(None, result.stdout.splitlines()):
            name, version = line.split()[:2]
            linked.add((name, version.removeprefix("v")))
    return linked


def mark_build_only(graph: dict[str, list], linked: set[tuple[str, str]]) -> None:
    """Make each normal dependency of `graph` on a crate that is not `linked` a build dependency."""
    built_only = {package["id"] for package in graph["packages"] if (package["name"], package["version"]) not in linked}
    for node in graph["resolve"]["nodes"]:
        for edge in node["deps"]:
            if edge["pkg"] in built_only:
                for kind in edge["dep_kinds"]:
                    if kind["kind"] is None:
                        kind["kind"] = "build"


def merge_graphs(graph: dict[str, list], other: dict[str, list]) -> None:
    """Add to `graph` what `other` resolves. A package of both keeps the dependencies and the dependency kinds of each."""
    held = {package["id"] for package in graph["packages"]}
    graph["packages"] += [package for package in other["packages"] if package["id"] not in held]
    nodes = {node["id"]: node for node in graph["resolve"]["nodes"]}
    for node in other["resolve"]["nodes"]:
        if node["id"] not in nodes:
            graph["resolve"]["nodes"].append(node)
            continue
        edges = {edge["pkg"]: edge for edge in nodes[node["id"]]["deps"]}
        for edge in node["deps"]:
            if edge["pkg"] not in edges:
                nodes[node["id"]]["deps"].append(edge)
                continue
            kinds = edges[edge["pkg"]]["dep_kinds"]
            kinds += [kind for kind in edge["dep_kinds"] if kind not in kinds]
    graph["workspace_members"] += [member for member in other["workspace_members"] if member not in graph["workspace_members"]]


def reached(graph: dict[str, list]) -> set[tuple[str, str]]:
    """The names and versions of the packages of `graph` that its members reach through normal dependencies, not into macros."""
    packages = {package["id"]: package for package in graph["packages"]}
    edges = {node["id"]: [edge["pkg"] for edge in node["deps"] if any(kind["kind"] is None for kind in edge["dep_kinds"])] for node in graph["resolve"]["nodes"]}
    found, waiting = set(graph["workspace_members"]), list(graph["workspace_members"])
    while waiting:
        for identifier in edges[waiting.pop()]:
            macro = any("proc-macro" in target["kind"] for target in packages[identifier].get("targets", []))
            if identifier not in found and not macro:
                found.add(identifier)
                waiting.append(identifier)
    return {(packages[identifier]["name"], packages[identifier]["version"]) for identifier in found}


def keep_graph(target: str, evidence: Path) -> None:
    """Keep the workspace's lockfile and the dependency graph that Cargo resolves for `target`, without the crates of the workspace that do not ship there and what only they use."""
    evidence.mkdir(exist_ok=True)
    shutil.copy(ROOT / "Cargo.lock", evidence / "Cargo.lock")
    command = ["cargo", "metadata", "--quiet", "--locked", "--format-version", "1", "--filter-platform", TRIPLES[target]]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, check=True)
    graph = json.loads(result.stdout)
    workspaces = {ROOT / "Cargo.toml": set(graph["workspace_members"])}
    if target in SHELL_WORKSPACES:
        shell = ROOT / SHELL_WORKSPACES[target] / "Cargo.toml"
        other = json.loads(subprocess.run([*command, "--manifest-path", str(shell)], cwd=ROOT, stdout=subprocess.PIPE, check=True).stdout)
        workspaces[shell] = set(other["workspace_members"])
        merge_graphs(graph, other)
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
    graph_packages = graph["packages"]
    graph["packages"] = [package for package in graph_packages if package["id"] in kept]
    graph["workspace_members"] = [identifier for identifier in graph["workspace_members"] if identifier in kept]
    linked = linked_crates(target, {manifest: sorted(package["name"] for package in graph_packages if package["id"] in members_there & left_out) for manifest, members_there in workspaces.items()})
    mark_build_only(graph, linked)
    unaccounted = linked - reached(graph)
    if unaccounted:
        raise SystemExit(f"the dependency graph for {target} loses linked crates: {sorted(unaccounted)}")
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


def packed_source(entry: dict[str, object], folder: Path) -> None:
    """Pack the pinned sources of a weak-copyleft module into the one archive that its bundle holds, with the scripts that build it, as the module's own fields name them (A-044)."""
    module, prebuilt = entry["module"], entry["prebuilt"]
    assert isinstance(module, dict) and isinstance(prebuilt, dict)
    archive = folder / module["source"]["archive"]
    archive.parent.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, "w:gz", compresslevel=1) as packed:
        for source in (prebuilt, *prebuilt.get("with", [])):
            content = pinned(source["archive"], source["sha256"])
            name = f"{source['sha256'][:16]}-{source['archive'].rsplit('/', 1)[1]}"
            # The same sources give the same archive at any time and for any user.
            item = tarfile.TarInfo(name)
            item.size = len(content)
            packed.addfile(item, io.BytesIO(content))
    for script in module["source"]["build_scripts"]:
        shutil.copy(ROOT / "scripts" / Path(script).name, folder / script)


def build_exact_kernel(entry: dict[str, object], target: str, output: Path) -> None:
    """Build the native exact kernel for a target with its complete compliance bundle, and keep what the compiler opened for it."""
    module = entry["module"]
    assert isinstance(module, dict)
    name, script = str(entry["name"]), ROOT / "scripts/native_occt.sh"
    folder = output / name
    subprocess.run([shutil.which("bash") or "bash", str(script), "--build", KERNEL_PLACES[target], str(folder)], cwd=ROOT, stdout=subprocess.DEVNULL, check=True)
    pins = dict(re.findall(r"^(release|sha256)=(\w+)$", script.read_text(encoding="utf-8"), re.M))
    archive = output / module["source"]["archive"]
    archive.parent.mkdir(parents=True)
    archive.write_bytes(pinned(f"https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/V{pins['release']}.tar.gz", pins["sha256"]))
    for path in module["source"]["build_scripts"]:
        source = next(source for source in (script, *(ROOT / "crates/occt-adapter/shim").iterdir()) if source.name == Path(path).name)
        shutil.copy(source, output / path)
    listed = Path(f"{folder}.opened")
    opened = output / EVIDENCE / "compiled" / name
    opened.mkdir(parents=True)
    names = [line.split("\t", 1)[1] for line in listed.read_text(encoding="utf-8").splitlines() if line.startswith("opened\t")]
    listed.unlink()
    depfile = opened / f"{name}.d"
    depfile.write_text(f"{name}: " + " ".join(re.sub(r"([ #])", r"\\\1", path) for path in names) + "\n", encoding="utf-8")
    keep_opened(depfile, opened)
    linked = output / EVIDENCE / "linked" / f"{name}.map"
    linked.parent.mkdir(parents=True, exist_ok=True)
    shutil.move(f"{folder}.map", linked)


def pinned(address: str, digest: str) -> bytes:
    """What an address gives, from the cache of earlier builds or from there, if it has its pinned digest."""
    kept = Path(os.environ.get("PHOTO_TO_SOLID_ARCHIVES") or Path.home() / ".cache/photo-to-solid/archives") / digest
    if not kept.is_file():
        with urllib.request.urlopen(address, timeout=300) as answer:
            content: bytes = answer.read()
        kept.parent.mkdir(parents=True, exist_ok=True)
        kept.write_bytes(content)
    content = kept.read_bytes()
    if hashlib.sha256(content).hexdigest() != digest:
        kept.unlink()
        raise RuntimeError(f"{address} has not its pinned digest")
    return content


def build_worker(output: Path, entries: list[dict[str, object]]) -> None:
    """Bundle the glue of the exact worker with the package that wraps its kernel. The kernel's own files stay apart, since a user may replace them (A-016)."""
    source, folder = ROOT / WORKER, output / WORKER_OUTPUT
    bundler = shutil.which("esbuild")
    if bundler is None:
        raise RuntimeError("esbuild is not installed, and the exact worker cannot be bundled without it")
    with tempfile.TemporaryDirectory(prefix="worker-") as name:
        # Built apart, so that nothing of a developer's own installation gets in.
        scratch = Path(name, WORKER)
        shutil.copytree(source, scratch, ignore=shutil.ignore_patterns("node_modules"))
        subprocess.run([shutil.which("npm") or "npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund", "--loglevel=error"], cwd=scratch, stdout=subprocess.DEVNULL, check=True)
        made = Path(name, "made")
        options = ["--bundle", "--format=esm", "--target=es2022", "--log-level=warning", "--sourcemap=external", f"--outfile={made / 'bridge.js'}"]
        subprocess.run([bundler, f"{WORKER}/src/index.js", *options], cwd=name, check=True)
        folder.mkdir(parents=True)
        shutil.copy(made / "bridge.js", folder)
        kept = output / EVIDENCE / "maps" / WORKER_OUTPUT / "bridge.js.map"
        kept.parent.mkdir(parents=True)
        written = json.loads((made / "bridge.js.map").read_text(encoding="utf-8"))
        # The map names its sources from its own folder. The gate knows the glue by its place in the workspace, and a package by that in `node_modules`, so that none passes for the project's own code.
        written["sources"] = [re.sub(r"^.*?(?=node_modules/)", "", item.removeprefix("../")) for item in written["sources"]]
        kept.write_text(json.dumps(written), encoding="utf-8")
        for entry in entries:
            package = scratch / "node_modules" / str(entry["name"])
            # A package can hold another inside its own file, whose texts manifests/licences/ then has.
            if package.is_dir() and any(f"node_modules/{entry['name']}/" in item for item in written["sources"]):
                own = output / "licences" / str(entry["name"])
                own.mkdir(parents=True, exist_ok=True)
                for file, text in package_notices(package).items():
                    (own / file).write_text(text, encoding="utf-8")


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


def library_notices(crate: str, version: str, third_party: bool) -> dict[str, str] | None:
    """The licence texts and notices of one crate inside Rust's standard library, from the file that the toolchain holds for all of them, by the names that they get in `licences/`.

    That file also has the terms of packages for other platforms, so only the crate's own section is taken. A crate of Rust's own repository has no section and gets the toolchain's licence texts with the section on that repository. A `third_party` crate that has no section either gives None, since Rust's notices are not its own. A version that the toolchain does not hold raises an error, since the manifest's terms are then those of another one.
    """
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
    folder = Path(sysroot, "share/doc/rust")
    page = (folder / "COPYRIGHT-library.html").read_text(encoding="utf-8")
    own, _, others = page.partition('<h2 id="out-of-tree-dependencies">')
    # A crate's name can have a dash where its library has an underscore.
    sections = {found[2]: section for section in others.split("<h3>")[1:] if (found := re.match(r"\W*([\w-]+?)-(\d[^<]*)</h3>", section)) and found[1].replace("-", "_") == crate}
    if version in sections:
        return {name: html.unescape(text) for name, text in re.findall(r"<code>([^<]+)</code></summary>\s*<pre>(.*?)</pre>", sections[version], re.S)}
    if third_party and not sections:
        return None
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


def archived_notices(entry: dict[str, object]) -> dict[str, str]:
    """The licence texts and notices of a crate, from the archive that the entry's terms pin."""
    clearance = entry["clearance"]
    assert isinstance(clearance, dict)
    term = next(term for term in clearance["terms"] if term["url"].endswith(".crate"))
    with tempfile.TemporaryDirectory(prefix="crate-") as name, tarfile.open(fileobj=io.BytesIO(pinned(term["url"], term["sha256"])), mode="r:gz") as packed:
        packed.extractall(name, filter="data")
        return package_notices(next(Path(name).iterdir()))


def pinned_licence(entry: dict[str, object]) -> dict[str, str]:
    """The licence text of a crate whose package holds none, from the text that the entry's terms pin. Empty where they pin none, as for the project's own entries, which have no terms, and the gate then names the component."""
    clearance = entry.get("clearance", {})
    assert isinstance(clearance, dict)
    return {Path(term["url"]).name: pinned(term["url"], term["sha256"]).decode("utf-8") for term in clearance.get("terms", []) if Path(term["url"]).name.startswith("LICENSE")}


def keep_linked_notices(entries: list[dict[str, object]], target: str, objects: dict[str, Path], output: Path) -> None:
    """Write the texts of each entry that ships for `target` and that a build compiled a library of to `licences/`. The gate names every component whose texts are missing, and reports a linked crate that does not ship there."""
    for entry in entries:
        targets = entry["targets"]
        assert isinstance(targets, list)
        if entry["status"] != "shipped" or target not in targets:
            continue
        for name, folder in objects.items():
            if folder.is_relative_to(ROOT / "crates") or not any(fnmatch.fnmatchcase(name, pattern) for pattern in owned_patterns(entry)):
                continue
            inside = re.fullmatch(r"lib(\w+)-[0-9a-f]+\.rlib", Path(name).name) if "rustlib" in folder.parts else None
            own = output / "licences" / str(entry["name"])
            texts = library_notices(inside[1], str(entry["version"]), bool(entry.get("packages"))) if inside else package_notices(folder)
            texts = archived_notices(entry) if texts is None else texts
            if not any(file.upper().startswith("LICENSE") for file in texts):
                texts = {**texts, **pinned_licence(entry)}
            for file, text in texts.items():
                own.mkdir(parents=True, exist_ok=True)
                (own / file).write_text(text, encoding="utf-8")


def keep_pinned_notices(entries: list[dict[str, object]], target: str, output: Path) -> None:
    """Copy the texts that `manifests/licences/` holds of an entry that ships for the target. They are those of what went into a prebuilt module, whose package leaves them out."""
    for entry in entries:
        texts = ROOT / "manifests/licences" / str(entry["name"])
        targets = entry["targets"]
        assert isinstance(targets, list)
        if entry["status"] == "shipped" and target in targets and texts.is_dir():
            shutil.copytree(texts, output / "licences" / str(entry["name"]), dirs_exist_ok=True)


def list_licences(entries: list[dict[str, object]], output: Path) -> None:
    """Write every text under `licences/` into the one list that the application shows, with the licence that the manifest states of each component, and put the list and the tables of the weights into a mobile application, whose user has no other file of the bundle."""
    stated = {str(entry["name"]): entry.get("licence") for entry in entries}
    components = sorted(path for path in (output / "licences").iterdir() if path.is_dir())
    listed = [{"name": own.name, "licence": stated[own.name], "texts": {path.relative_to(own).as_posix(): path.read_text(encoding="utf-8", errors="replace") for path in sorted(own.rglob("*")) if path.is_file()}} for own in components]
    place = output / LICENCE_LIST
    place.write_text(json.dumps(listed, ensure_ascii=False) + "\n", encoding="utf-8")
    for archive, folder in (("unsigned.apk", "assets"), ("unsigned.zip", "PhotoToSolid.app")):
        for package in output.glob(f"*/relink/{archive}"):
            with zipfile.ZipFile(package, "a", zipfile.ZIP_DEFLATED) as packed:
                packed.write(place, f"{folder}/{place.name}")
                for table in (SLOTS, ANCHOR):
                    packed.write(output / table, f"{folder}/weights/{Path(table).name}")


def vendored_library(entry: dict[str, object]) -> str | None:
    """The folder below `vendor/` whose files an entry owns."""
    owned = entry.get("owns", [])
    assert isinstance(owned, list)
    return next((str(pattern).split("/")[1] for pattern in owned if str(pattern).startswith("vendor/")), None)


def evidence_of(path: str, output: Path) -> dict[str, str]:
    """Where the evidence of a file lies if it is not named after the file: the libraries of a native kernel are built together and share it, and the bound web application is what the compiler built."""
    if path == f"{WEB}/application_web_bg.wasm":
        return {"evidence": WEB_CRATE}
    kernel = path.partition("/")[0]
    return {"evidence": kernel} if (output / EVIDENCE / "linked" / f"{kernel}.map").is_file() else {}


def ported_licence(entry: dict[str, object]) -> Path | None:
    """The licence text of an entry whose code a crate of the workspace ports. That crate keeps the text whose digest the entry's terms record."""
    owned, clearance = entry.get("owns", []), entry.get("clearance", {})
    assert isinstance(owned, list) and isinstance(clearance, dict)
    terms = {term["sha256"] for term in clearance.get("terms", [])}
    crates = sorted({ROOT / "crates" / str(pattern).split("/")[1] for pattern in owned if str(pattern).startswith("crates/")})
    return next((text for crate in crates for text in sorted(crate.glob("LICENSE*")) if hashlib.sha256(text.read_bytes()).hexdigest() in terms), None)


def digests(folder: Path) -> dict[str, str]:
    """The digest of every file beneath `folder`, by its path there."""
    return {path.relative_to(folder).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest() for path in sorted(folder.rglob("*")) if path.is_file()}


def weight_fetches(entries: list[dict[str, object]], target: str, output: Path) -> list[dict[str, str]]:
    """What the application fetches of each weight that ships for the target, at the registry that `configs/registry.json` names, and keep the model card by which the gate judges it."""
    registry = json.loads((ROOT / "configs/registry.json").read_text(encoding="utf-8"))["address"]
    fetches = []
    for entry in entries:
        targets, clearance, forms = entry["targets"], entry.get("clearance", {}), entry.get("converted", [])
        assert isinstance(targets, list) and isinstance(clearance, dict) and isinstance(forms, list)
        if registry is None or entry["kind"] != "weight" or entry["status"] != "shipped" or target not in targets:
            continue
        card = next(term for term in clearance["terms"] if term["url"].endswith("/README.md"))
        kept = output / EVIDENCE / "cards" / f"{entry['name']}.md"
        kept.parent.mkdir(parents=True, exist_ok=True)
        kept.write_bytes(pinned(card["url"], card["sha256"]))
        # The address that `orchestrator::registry::address` makes of an identifier.
        fetches += [{"url": f"{registry}/{urllib.parse.quote(file['identifier'], safe='/~')}", "sha256": file["sha256"], "entry": str(entry["name"])} for form in forms for file in form["files"]]
    return fetches


def found_in(entries: list[dict[str, object]], output: Path) -> set[str]:
    """The names of the entries that the bundle holds something of: a file, an archive of classes that its bytecode was made from, or what a compiler opened or a linker took for one of its binaries. A path belongs to the entry with the longest pattern that matches it, as for the gate."""
    patterns = [(len(pattern), re.compile(fnmatch.translate(pattern)), str(entry["name"])) for entry in entries for pattern in owned_patterns(entry)]
    evidence = output / EVIDENCE
    named: set[str] = set()
    for file in evidence.glob("compiled/**/*.d"):
        if "sources" not in file.relative_to(evidence).parts:
            named.update(depfile_paths(file.read_text(encoding="utf-8")))
    for file in evidence.glob("linked/**/*.map"):
        named.update(linked_objects(file.read_text(encoding="utf-8", errors="surrogateescape")))
    found = {path.name for path in output.iterdir()} | {path.stem for path in evidence.glob("dexed/**/*.jar")}
    for path in named:
        slashed = path.replace("\\", "/")
        found.add(max(((length, name) for length, pattern, name in patterns if pattern.match(slashed)), default=(0, ""))[1])
    return found


def write_slots(entries: list[dict[str, object]], report: dict[str, object], output: Path) -> None:
    """Write which weights fill which slot, and the chunk digests of each of their files. Both are there without a weight too, so that the application never guesses."""
    # A copy, since the entries keep the lists of files that the table leaves out.
    table = copy.deepcopy(slot_status.table(entries, report))
    shipped = table["shipped"]
    anchor = {}
    forms = [form for weight in shipped for form in weight["forms"]] if isinstance(shipped, list) else []
    for form in forms:
        for file in form.pop("files"):
            anchor[file["identifier"]] = file["chunks"]
        if sorted(form["weights"]) != sorted(set(form["weights"]) & set(anchor)):
            raise SystemExit(f"a form names a weight without pinned chunks: {form['weights']}")
    for path, content in ((SLOTS, table), (ANCHOR, {"weights": anchor})):
        place = output / path
        place.parent.mkdir(parents=True, exist_ok=True)
        place.write_text(json.dumps(content, indent=1, sort_keys=True) + "\n", encoding="utf-8")


def build(target: str, manifest: Path, profile: str, store_signed: bool, baseline: Path = slot_status.REPORT) -> list[str]:
    """Build the bundle with its listing, and return the names of the entries without a source. One that a store signs has no weak-copyleft kernel."""
    output = ROOT / "dist" / target
    if output.exists():
        shutil.rmtree(output)
    output.mkdir(parents=True)
    absent = []
    objects: dict[str, Path] = {}
    entries = json.loads(manifest.read_text(encoding="utf-8"))["entries"]
    report = slot_status.read_report(baseline)
    if profile == "shipped" and (lines := slot_status.faults(entries, report)):
        raise SystemExit("\n".join(["the manifest ships other weights than its clearances and the baseline report allow:", *lines, "run scripts/slot_status.py --write"]))
    for entry in entries:
        if entry["status"] != "shipped" or target not in entry["targets"] or (store_signed and "module" in entry):
            continue
        source = ROOT / entry["source"]
        if owner := owning_package(entry):
            copy_package(entry, owner, output / entry["name"])
            # The adapter that owns a module names the vendored library that the module is a build of.
            library = json.loads((ROOT / "configs/kernel_adapters.json").read_text(encoding="utf-8"))[owner.relative_to(ROOT).as_posix()]["native_library"]
            if library is not None:
                keep_licence(entry, library.lower(), ROOT / "vendor" / library.lower() / "LICENSE", output)
            if "module" in entry:
                packed_source(entry, output)
        elif "module" in entry and target in KERNEL_PLACES:
            build_exact_kernel(entry, target, output)
        # The texts of a crate come with its library, wherever its source lies.
        elif entry["kind"] != "rust-crate" and (library := vendored_library(entry)):
            keep_licence(entry, library, ROOT / "vendor" / library / "LICENSE", output)
        elif text := ported_licence(entry):
            # The text of such an entry holds the copyright notice too.
            own = output / "licences" / str(entry["name"])
            own.mkdir(parents=True)
            shutil.copy(text, own / "LICENSE")
        elif not source.exists():
            absent.append(entry["name"])
        elif (source / "Cargo.toml").is_file():
            objects |= build_crate(source, TRIPLES[target], output, entry["name"], [])[0]
        elif any(source.glob("*/Cargo.toml")):
            for crate in crates_for(target, source):
                if store_signed and crate.name == KERNEL_ADAPTER:
                    continue
                settings = store_signed_slot() if store_signed and crate.name == KERNEL_SLOT else []
                objects |= build_crate(crate, TRIPLES[target], output, f"{entry['name']}/{crate.name}", settings)[0]
        elif source.is_dir():
            shutil.copytree(source, output / entry["name"])
        else:
            (output / entry["name"]).mkdir()
            shutil.copy(source, output / entry["name"] / source.name)
    if any(entry["name"] == WRAPPER and entry["status"] == "shipped" and target in entry["targets"] for entry in entries):
        build_worker(output, entries)
    # The application and its relink kit go with the exact kernel, which a distribution that a store signs does not have.
    for entry in entries:
        if target in APPLICATION_MANIFESTS and "module" in entry and entry["status"] == "shipped" and target in entry["targets"] and not store_signed:
            objects |= build_application(target, entry, entries, output)
    if any(entry["name"] == "photo-to-solid" and entry["status"] == "shipped" and target in entry["targets"] for entry in entries):
        write_slots(entries, report, output)
    if target in DESKTOPS and any(entry["name"] == "photo-to-solid" and entry["status"] == "shipped" and target in entry["targets"] for entry in entries):
        objects |= build_crate(ROOT / DESKTOP, TRIPLES[target], output, "photo-to-solid/desktop", [], program=DESKTOP_PROGRAM)[0]
    keep_linked_notices(entries, target, objects, output)
    keep_pinned_notices(entries, target, output)
    if any(entry["name"] == "photo-to-solid" and entry["status"] == "shipped" and target in entry["targets"] for entry in entries):
        list_licences(entries, output)
    if target == "pwa":
        if any(entry["name"] == "photo-to-solid" and entry["status"] == "shipped" and target in entry["targets"] for entry in entries):
            build_web(output)
        keep_chunk_graph(output)
    files = [{"path": path, "sha256": digest, "entry": path.split("/")[1 if path.startswith("licences/") else 0], **evidence_of(path, output)} for path, digest in digests(output).items() if not path.startswith(f"{EVIDENCE}/")]
    keep_graph(target, output / EVIDENCE)
    # A copy that holds only what the digest covers is no repository, and its files have no commit.
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip() if (ROOT / ".git").exists() else None
    # The application fills the slots itself, by what `slots.json` says.
    fetches = weight_fetches(entries, target, output)
    held = found_in(entries, output) | {fetch["entry"] for fetch in fetches}
    absent = [name for name in absent if name not in held]
    listing = {"target": target, "profile": profile, "commit": commit, "digest": build_digest(), "slots": {}, "files": files, "fetches": fetches, "absent": absent, "evidence": digests(output / EVIDENCE)}
    (output / LISTING).write_text(json.dumps(listing, indent=1) + "\n", encoding="utf-8")
    return absent


def build_web(output: Path) -> None:
    """Put the web application into the project's folder of the bundle. The modules of its stages stay with their own entries, and it loads them from there."""
    folder = output / WEB
    folder.mkdir(parents=True)
    build_pwa.bind(output / WEB_CRATE, folder)
    for declared in folder.glob("*.d.ts"):
        declared.unlink()
    kernel = "../../replicad-opencascadejs/dist"
    manifold, bridge = "../../manifold-3d/manifold.js", "../brep-worker/bridge.js"
    licences = f"../{Path(LICENCE_LIST).name}"
    tables = [f"../{Path(table).relative_to(Path(WEB).parent).as_posix()}" for table in (SLOTS, ANCHOR)]
    build_pwa.shell(folder, manifold, bridge, kernel, licences, tables)
    build_pwa.keep_offline(folder, [bridge, licences, *tables, manifold, manifold.replace(".js", ".wasm")], [part["url"] for part in build_pwa.pins(kernel).values()])
    # Each script is its own source, copied or written by this build from the project's files.
    for script in sorted(folder.glob("*.js")):
        named = f"crates/application-web/dist/{script.name}"
        kept = output / EVIDENCE / "maps" / WEB / f"{script.name}.map"
        kept.parent.mkdir(parents=True, exist_ok=True)
        kept.write_text(json.dumps({"version": 3, "sources": [named], "sourcesContent": [script.read_text(encoding="utf-8")], "mappings": ""}), encoding="utf-8")


def keep_chunk_graph(output: Path) -> None:
    """Keep which scripts of the bundle load which, at once or on demand, as the bundler reads them, in the form of Vite's build manifest (A-097)."""
    scripts = sorted(path.relative_to(output).as_posix() for path in output.rglob("*") if path.suffix in (".js", ".mjs", ".cjs") and path.is_file() and not path.is_relative_to(output / EVIDENCE))
    if not scripts:
        return
    bundler = shutil.which("esbuild")
    if bundler is None:
        raise RuntimeError("esbuild is not installed, and what the scripts of the bundle load cannot be read without it")
    with tempfile.TemporaryDirectory(prefix="chunks-") as name:
        told = Path(name, "meta.json")
        # Every import is left outside, so that the bundler names it and pulls nothing in.
        options = ["--bundle", "--format=esm", "--external:*", "--log-level=error", "--outbase=.", f"--outdir={Path(name, 'made')}", f"--metafile={told}"]
        subprocess.run([bundler, *scripts, *options], cwd=output, check=True)
        inputs = json.loads(told.read_text(encoding="utf-8"))["inputs"]
    graph: dict[str, dict[str, object]] = {}
    for script in scripts:
        loads: dict[str, list[str]] = {"imports": [], "dynamicImports": []}
        for item in inputs[script]["imports"]:
            found = posixpath.normpath(posixpath.join(posixpath.dirname(script), item["path"]))
            if found in scripts:
                loads["dynamicImports" if item["kind"] == "dynamic-import" else "imports"].append(found)
        # The page and each new worker start at one of these. Any other script is loaded only by what another imports or fetches.
        graph[script] = {"file": script, "isEntry": script in {f"{WEB}/{name}" for name in build_pwa.STARTED}, **loads}
    (output / EVIDENCE).mkdir(exist_ok=True)
    (output / EVIDENCE / "chunks.json").write_text(json.dumps(graph, indent=1) + "\n", encoding="utf-8")


def kit_command(words: list[str]) -> int:
    """`build_dist.py relink-kit PLACE`: the kit of another program than the shipped one, from what `cargo rustc -- -C save-temps=yes --print link-args` printed for it."""
    parser = argparse.ArgumentParser(prog="build_dist.py relink-kit")
    parser.add_argument("place")
    for name in ("told", "program", "kernel", "archive", "manifest", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    arguments = parser.parse_args(words)
    relink_kit(arguments.place, link_words(arguments.told.read_text(encoding="utf-8")), arguments.program, arguments.kernel, arguments.archive, arguments.manifest, arguments.out)
    return 0


def main() -> int:
    if sys.argv[1:2] == ["relink-kit"]:
        return kit_command(sys.argv[2:])
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TRIPLES)
    parser.add_argument("--manifest", type=Path, default=ROOT / "manifests/deps.json")
    parser.add_argument("--profile", choices=("shipped", "research"), default="shipped", help="what the manifest describes; a research build takes the effective manifest that check_licences.py writes")
    parser.add_argument("--baseline", type=Path, default=slot_status.REPORT, help="the baseline report that decides which cleared weights ship")
    parser.add_argument("--store-signed", action="store_true", help="for a distribution that a store signs, whose exact kernel configs/exact_kernel_slot.json names")
    parser.add_argument("--print-slot", action="store_true", help="with --store-signed: only print how Cargo builds the crate of the exact kernel")
    arguments = parser.parse_args()
    if arguments.print_slot:
        print("\n".join(store_signed_slot() if arguments.store_signed else []))
        return 0
    if not arguments.manifest.is_file():
        parser.error(f"there is no manifest at {arguments.manifest}: name one with --manifest")
    for name in build(arguments.target, arguments.manifest, arguments.profile, arguments.store_signed, arguments.baseline):
        print(f"{arguments.target}: {name} is absent")
    return 0


if __name__ == "__main__":
    sys.exit(main())
