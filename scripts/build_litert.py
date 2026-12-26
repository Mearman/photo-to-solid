#!/usr/bin/env python3
"""Build LiteRT for Android from its pinned source without its CPU kernels, which compile in Eigen (`A-129`).

`build_litert.py FOLDER MACHINE` reads `crates/compute-backend/litert.json`, compiles exactly the sources that it lists with the NDK in ANDROID_HOME for MACHINE (`x86_64` or `aarch64`), and writes `liblitert.so` and `litert_files.txt` into FOLDER. The second file names every file that the compiler opened, as the compiler itself states them. A folder whose library was built from the same list by the same script is left as it is.
"""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIST = ROOT / "crates/compute-backend/litert.json"
# The oldest Android version that ships the project's applications, as the other native code has it.
PLATFORM = 35


def fetch(folder: Path, url: str, commit: str, wanted: list[str]) -> None:
    """Check out the wanted folders of one commit. Git proves that the content is that commit's."""
    if (folder / ".git").is_dir():
        have = subprocess.run(["git", "-C", str(folder), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
        if have == commit:
            return
        shutil.rmtree(folder)
    folder.mkdir(parents=True)
    for arguments in (
        ["init", "--quiet"],
        ["remote", "add", "origin", url],
        ["sparse-checkout", "set", *wanted],
        ["fetch", "--quiet", "--depth", "1", "--filter=blob:none", "origin", commit],
        ["-c", "advice.detachedHead=false", "checkout", "--quiet", commit],
    ):
        subprocess.run(["git", "-C", str(folder), *arguments], check=True)


def opened(rule: str) -> set[str]:
    """The files of a Make rule that the compiler wrote."""
    _, _, files = rule.replace("\\\n", " ").partition(": ")
    return set(files.split())


def main(arguments: list[str]) -> int:
    if len(arguments) != 2 or arguments[1] not in ("x86_64", "aarch64"):
        print(__doc__, file=sys.stderr)
        return 2
    output, machine = Path(arguments[0]).resolve(), arguments[1]
    text = LIST.read_text(encoding="utf-8")
    compilers = sorted(Path(os.environ["ANDROID_HOME"], "ndk").glob(f"*/toolchains/llvm/prebuilt/*/bin/{machine}-linux-android{PLATFORM}-clang++"))
    if not compilers:
        print(f"the NDK has no compiler for {machine}", file=sys.stderr)
        return 1
    compiler = str(compilers[-1])
    state = hashlib.sha256("\n".join([text, Path(__file__).read_text(encoding="utf-8"), compiler]).encode()).hexdigest()
    stamp = output / "litert.stamp"
    if stamp.is_file() and stamp.read_text(encoding="utf-8") == state:
        return 0
    listed = json.loads(text)
    sources = output / "source"
    for name, repository in listed["repositories"].items():
        fetch(sources / name, repository["url"], repository["commit"], repository["folders"])
    includes = [f"-I{sources / name / repository['include']}" for name, repository in listed["repositories"].items()]
    objects = output / "objects"
    shutil.rmtree(objects, ignore_errors=True)
    objects.mkdir(parents=True)

    def compile_one(source: str) -> tuple[Path, set[str], str]:
        target = objects / (source.replace("/", "-") + ".o")
        rule = target.with_suffix(".d")
        command = [compiler, "-fPIC", *listed["flags"], *includes, "-MD", "-MF", str(rule), "-c", str(sources / source), "-o", str(target)]
        result = subprocess.run(command, capture_output=True, text=True)
        files = opened(rule.read_text(encoding="utf-8")) if result.returncode == 0 else set()
        return target, files, "" if result.returncode == 0 else f"{source}:\n{result.stderr}"

    # A job of a shared machine may use only some of its processors.
    allowed = len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count()
    with ThreadPoolExecutor(max_workers=allowed) as pool:
        compiled = list(pool.map(compile_one, listed["sources"]))
    failures = [failure for _, _, failure in compiled if failure]
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    library, exports = output / "liblitert.so", output / "exports.txt"
    # Not every function of the C interface is marked as one to export.
    exports.write_text("{ global: TfLite*; local: *; };\n", encoding="utf-8")
    link = [compiler, "-shared", "-static-libstdc++", "-Wl,--no-undefined", "-Wl,--gc-sections", "-Wl,-z,max-page-size=16384", "-Wl,-soname,liblitert.so", f"-Wl,--version-script={exports}", "-o", str(library)]
    subprocess.run([*link, *(str(target) for target, _, _ in compiled), "-llog"], check=True)
    files = {str(Path(file).resolve()) for _, own, _ in compiled for file in own}
    (output / "litert_files.txt").write_text("".join(f"{file}\n" for file in sorted(files)), encoding="utf-8")
    stamp.write_text(state, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
