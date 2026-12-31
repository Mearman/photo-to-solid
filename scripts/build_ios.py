"""The iOS application: the Swift sources of `apps/ios`, compiled and linked with the bridge that swift-bridge generates. `scripts/build_dist.py` puts it into the bundle, and `build_ios.py simulator FOLDER [CARGO_FLAG...]` makes one that the simulator runs.

The Swift compiler makes one object, and Clang links it with the static library of the bridge. So the linker's arguments are known, which a user needs to put in a kernel of their own (A-016).
"""

from __future__ import annotations

import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
from collections.abc import Iterable
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HOME = ROOT / "apps/ios"
BRIDGE = HOME / "bridge"
GENERATED = BRIDGE / "generated"
OLDEST_SYSTEM = "17.0"
PROGRAM = "program"
# For each kind of device: Rust's name of the target, Apple's, and the SDK.
DEVICES = {"device": ("aarch64-apple-ios", f"arm64-apple-ios{OLDEST_SYSTEM}", "iphoneos"), "simulator": ("aarch64-apple-ios-sim", f"arm64-apple-ios{OLDEST_SYSTEM}-simulator", "iphonesimulator")}
FRAMEWORKS = ("Metal", "MetalPerformanceShaders")


def told(command: list[str | Path], **variables: str) -> str:
    """What a command that must succeed prints."""
    done = subprocess.run([str(word) for word in command], cwd=ROOT, env={**os.environ, **variables}, stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True)
    return done.stdout


def built_bridge(triple: str, flags: Iterable[str]) -> tuple[Path, dict[str, Path]]:
    """Build the bridge, and return its static library and the folder of the package that each library of the build was made from."""
    if GENERATED.exists():
        shutil.rmtree(GENERATED)
    # The build script writes the sources, and Cargo runs it again only when its own source changed.
    os.utime(BRIDGE / "src/lib.rs")
    lines = told(["cargo", "build", "--quiet", "--release", "--locked", "--lib", "--target", triple, "--manifest-path", BRIDGE / "Cargo.toml", "--message-format=json-render-diagnostics", *flags], IPHONEOS_DEPLOYMENT_TARGET=OLDEST_SYSTEM).splitlines()
    artefacts = [message for line in lines if line.startswith("{") and (message := json.loads(line)).get("reason") == "compiler-artifact"]
    packages = {name: Path(message["manifest_path"]).parent for message in artefacts for name in message["filenames"]}
    return next(Path(name) for name, folder in packages.items() if folder == BRIDGE and name.endswith(".a")), packages


def application(device: str, scratch: Path, flags: Iterable[str] = ()) -> tuple[Path, list[str], dict[str, Path], Path]:
    """Build the program of the application in `scratch`. Return it, the arguments that Clang linked it with, the folder of the package behind each library of the bridge, and that library. The compiler's list of the files that it opened and the linker's map are `program.d` and `program.map` beside it."""
    triple, target, sdk = DEVICES[device]
    library, packages = built_bridge(triple, flags)
    core, bridge = GENERATED / "SwiftBridgeCore", GENERATED / "ios-bridge/ios-bridge"
    header = scratch / "bridge.h"
    header.write_text("".join(part.with_suffix(".h").read_text(encoding="utf-8") for part in (core, bridge)), encoding="utf-8")
    sources = [core.with_suffix(".swift"), bridge.with_suffix(".swift"), *sorted((HOME / "Sources").glob("*.swift"))]
    system = told(["xcrun", "--sdk", sdk, "--show-sdk-path"]).strip()
    made = scratch / "application.o"
    told(["xcrun", "--sdk", sdk, "swiftc", "-O", "-whole-module-optimization", "-parse-as-library", "-module-name", "PhotoToSolid", "-target", target, "-runtime-compatibility-version", "none", "-import-objc-header", header, "-emit-dependencies", "-c", *sources, "-o", made])
    opened = [path.read_text(encoding="utf-8") for path in sorted(scratch.glob("*.d"))]
    if not opened:
        raise RuntimeError("the Swift compiler wrote no dependency file")
    program = scratch / PROGRAM
    (scratch / f"{PROGRAM}.d").write_text("".join(opened).replace(str(header), f"{core.with_suffix('.h')} {bridge.with_suffix('.h')}"), encoding="utf-8")
    words = [str(made), str(library), "-target", target, "-Wl,-dead_strip", "-Wl,-dead_strip_dylibs", "-Wl,-rpath,/usr/lib/swift", "-Wl,-rpath,@executable_path/Frameworks", "-lc++", "-lobjc", *(word for name in FRAMEWORKS for word in ("-framework", name))]
    told(["xcrun", "--sdk", sdk, "clang", *words, f"-L{system}/usr/lib/swift", f"-Wl,-map,{program}.map", "-o", program])
    return program, words, packages, library


def harness(scratch: Path, source: Path) -> Path:
    """Build a program for the simulator from `source` with the application's bridges, and return it."""
    triple, target, sdk = DEVICES["simulator"]
    library, _ = built_bridge(triple, ["--no-default-features"])
    core, bridge = GENERATED / "SwiftBridgeCore", GENERATED / "ios-bridge/ios-bridge"
    header, program = scratch / "bridge.h", scratch / "harness"
    header.write_text("".join(part.with_suffix(".h").read_text(encoding="utf-8") for part in (core, bridge)), encoding="utf-8")
    sources = [core.with_suffix(".swift"), bridge.with_suffix(".swift"), HOME / "Sources/SensorBridge.swift", source]
    told(["xcrun", "--sdk", sdk, "swiftc", "-target", target, "-import-objc-header", header, *sources, library, "-lc++", *(word for name in FRAMEWORKS for word in ("-framework", name)), "-o", program])
    return program


def named_members(content: str, library: Path, packages: dict[str, Path]) -> str:
    """The linker's map with each object of the bridge's static library under the library of the crate that it came from. The static library holds the objects of every crate, so its own name would tell of none."""
    toolchain = Path(told(["rustc", "--print", "sysroot"]).strip(), "lib/rustlib")
    crates = {Path(name): folder / Path(name).name for name, folder in packages.items() if name.endswith(".rlib")}
    crates |= {path: path for path in toolchain.glob("*/lib/*.rlib") if path.parent.parent.name == "aarch64-apple-ios"}
    origins: dict[str, Path] = {}
    for path, shown in crates.items():
        for member in told(["ar", "t", path]).splitlines():
            origins.setdefault(member, shown)

    def named(match: re.Match[str]) -> str:
        shown = origins.get(match[2])
        # The objects of the bridge itself are in no other library.
        shown = shown or (BRIDGE / library.name if match[2].startswith("ios_bridge") else None)
        return match[0] if shown is None else f"{match[1]}{shown.relative_to(ROOT) if shown.is_relative_to(ROOT) else shown}({match[2]})"

    return re.sub(rf"(?m)^(\[\s*\d+\] ){re.escape(str(library))}(?:\[\d+\])?\((.+)\)$", named, content)


def main() -> int:
    kind, folder, *flags = sys.argv[1:]
    out = Path(folder).resolve()
    (out / "PhotoToSolid.app").mkdir(parents=True, exist_ok=True)
    program = application(kind, out, flags)[0]
    shutil.copy(program, out / "PhotoToSolid.app")
    settings = plistlib.loads((HOME / "Info.plist").read_bytes())
    if kind == "simulator":
        settings["CFBundleSupportedPlatforms"] = ["iPhoneSimulator"]
    (out / "PhotoToSolid.app/Info.plist").write_bytes(plistlib.dumps(settings))
    told(["codesign", "--force", "--sign", "-", out / "PhotoToSolid.app"])
    return 0


if __name__ == "__main__":
    sys.exit(main())
