#!/usr/bin/env python3
"""The test build of an application, whose faults a file or a script names (T-010): `build_faulty.py TARGET` takes the bundle that `scripts/build_dist.py TARGET` has made, puts a program with the feature `fault-injection` into a copy of it, and prints where that copy lies. It never lies in `dist/`, so it is no bundle that anything ships or judges.

For `android` the copy holds only the package without a signature. `scripts/build_ios.py simulator FOLDER --features fault-injection` makes the one for iOS.
"""

from __future__ import annotations

import argparse
import shutil
import tempfile
import zipfile
from pathlib import Path

import build_android
import build_pwa
from build_dist import BINDINGS, DESKTOP, DESKTOP_PROGRAM, DESKTOPS, EVIDENCE, HELPER, ROOT, TRIPLES, WEB, build_crate, target_directory

FEATURE = ["--features", "fault-injection"]


def built(source: str, target: str, scratch: Path, program: str = "") -> Path:
    """The folder with what Cargo makes of a crate that has the faults in it."""
    build_crate(ROOT / source, TRIPLES[target], scratch, Path(source).name, FEATURE, program=program)
    return scratch / Path(source).name


def replaced(package: Path, out: Path, files: dict[str, Path]) -> None:
    """Write `package` to `out` with other content for these names, each of which it must hold."""
    with zipfile.ZipFile(package) as whole, zipfile.ZipFile(out, "w") as packed:
        if missing := files.keys() - set(whole.namelist()):
            raise RuntimeError(f"the package has no {', '.join(sorted(missing))}")
        for item in whole.infolist():
            packed.writestr(item, files[item.filename].read_bytes() if item.filename in files else whole.read(item))


def build(target: str) -> Path:
    bundle = ROOT / "dist" / target
    if not bundle.is_dir():
        raise SystemExit(f"there is no bundle: run scripts/build_dist.py {target} first")
    output = target_directory() / "faulty" / target
    shutil.rmtree(output, ignore_errors=True)
    with tempfile.TemporaryDirectory(prefix="faulty-") as name:
        scratch = Path(name)
        if target == "android":
            output.mkdir(parents=True)
            files = {
                f"lib/{build_android.ABI}/libprogram.so": built(HELPER[0], target, scratch, HELPER[1]) / HELPER[1],
                f"lib/{build_android.ABI}/libphoto_to_solid.so": built(BINDINGS, target, scratch) / "libphoto_to_solid.so",
            }
            replaced(bundle / "occt/relink/unsigned.apk", output / "unsigned.apk", files)
            return output
        shutil.copytree(bundle, output, ignore=lambda folder, _: [EVIDENCE] if Path(folder) == bundle else [])
        if target == "pwa":
            build_pwa.bind(built("crates/application-web", target, scratch) / "application_web.wasm", output / WEB)
        else:
            shutil.copytree(built(DESKTOP, target, scratch, DESKTOP_PROGRAM), output / "photo-to-solid/desktop", dirs_exist_ok=True)
    return output


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=("pwa", "android", *DESKTOPS))
    print(build(parser.parse_args().target))


if __name__ == "__main__":
    main()
