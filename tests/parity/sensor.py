#!/usr/bin/env python3
"""The parity test of the sensor bridges (`A-038`): `sensor.py android KEYSTORE` or `sensor.py ios SIMULATOR`.

It hands the rendered frames of `tests/fixtures/sensor/bowl.json` to the bridge of the application, whose own classes run on Android and whose own source on iOS, and compares what the core read with the truth that the renderer wrote. It prints one JSON object with `passed` and `why`.
"""

from __future__ import annotations

import json
import math
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import build_android  # noqa: E402
import build_dist  # noqa: E402
import build_ios  # noqa: E402

HERE = ROOT / "tests/parity/sensor"
PACKAGE = "org.photo_to_solid.app"
# Another name than the renderer's, which the core has to give back as well (`A-038`).
SUBSTITUTE = "another sensor"
# A reading of ARCore is a whole number of millimetres, of which half can be lost, and one of ARKit has 32 bits.
CLOSE = 1e-3


def run(*command: str | Path) -> str:
    done = subprocess.run([str(word) for word in command], stdout=subprocess.PIPE, text=True, encoding="utf-8", check=True, cwd=ROOT)
    return done.stdout


def numbers(value: object) -> list[float]:
    """Every number of a nested list, in order."""
    return [number for item in value for number in numbers(item)] if isinstance(value, list) else [float(value)]  # type: ignore[arg-type]


def differs(frame: dict[str, object], truth: dict[str, object], view: dict[str, object]) -> str | None:
    """Which part of a view is not what the renderer wrote."""
    if view["sensor_model"] != frame["sensor_model"]:
        return "sensor_model"
    for name, value in truth.items():
        own, wanted = numbers(view[name]), numbers(value)
        if len(own) != len(wanted) or not all(math.isclose(a, b, abs_tol=CLOSE) for a, b in zip(own, wanted)):
            return name
    return None


def android(frames: Path, views: Path, folder: Path, keystore: str) -> None:
    """Install the harness, which is signed with the application's key and runs in its process, and fetch what it wrote."""
    shell = lambda command: run("adb", "shell", command).strip()  # noqa: E731
    platform, tools = build_dist.newest_in_sdk("platforms/*/android.jar"), Path(build_dist.newest_in_sdk("build-tools/*/aapt2*")).parent
    jars = sorted((ROOT / "dist/android/evidence/dexed").rglob("*.jar"))
    compiler = Path(build_android.program("kotlinc")).resolve().parent.parent / "lib/kotlin-compiler.jar"
    classes, package = folder / "harness.jar", folder / "harness.apk"
    run(build_android.program("java"), "-cp", compiler, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler", "-no-stdlib", "-no-reflect", "-no-jdk", "-jvm-target", "17", "-classpath", os.pathsep.join(map(str, [platform, *jars])), "-d", classes, HERE / "Harness.kt")
    run(tools / "aapt2", "link", "--manifest", HERE / "AndroidManifest.xml", "-I", platform, "-o", package)
    run(build_android.program("java"), "-cp", tools / "lib/d8.jar", "com.android.tools.r8.D8", "--release", "--min-api", build_android.LOWEST_SYSTEM, "--lib", platform, *(word for jar in jars for word in ("--classpath", jar)), "--output", folder, classes)
    subprocess.run(["zip", "--quiet", "--junk-paths", package, folder / "classes.dex"], check=True)
    run(tools / "zipalign", "-f", "4", package, folder / "aligned.apk")
    run(tools / "apksigner", "sign", "--ks", keystore, "--ks-pass", "pass:android", "--out", folder / "signed.apk", folder / "aligned.apk")
    run("adb", "install", "-r", folder / "signed.apk")
    # The application's own folder, which it makes at its first start.
    shell(f"pm clear {PACKAGE}")
    own = f"/data/data/{PACKAGE}/files"
    owner = shell(f"stat -c %u /data/data/{PACKAGE}")
    shell(f"mkdir -p {own}")
    run("adb", "push", frames, f"{own}/frames.json")
    shell(f"chown -R {owner}:{owner} {own} && restorecon -R /data/data/{PACKAGE}")
    told = shell("am instrument -w org.photo_to_solid.harness/.Harness")
    if "INSTRUMENTATION_CODE: -1" not in told:
        raise RuntimeError(f"the harness failed: {told} {shell('logcat -d -b crash | tail -n 30')}")
    run("adb", "pull", f"{own}/views.json", views)


def ios(frames: Path, views: Path, folder: Path, simulator: str) -> None:
    """Build the harness with the application's bridge, and run it on the simulator."""
    program = build_ios.harness(folder, HERE / "main.swift")
    (folder / "data").mkdir()
    run("xcrun", "simctl", "spawn", simulator, program, frames, views, folder / "data")


def main(platform: str, given: str) -> int:
    interface = {"android": "arcore", "ios": "arkit"}[platform]
    listed = [item for item in json.loads((ROOT / "tests/fixtures/sensor/bowl.json").read_text(encoding="utf-8"))["frames"] if item["raw"]["interface"] == interface]
    listed.append({"raw": {**listed[0]["raw"], "sensor_model": SUBSTITUTE}, "truth": listed[0]["truth"]})
    with tempfile.TemporaryDirectory(prefix="sensor-") as name:
        folder = Path(name)
        frames, views = folder / "frames.json", folder / "views.json"
        frames.write_text(json.dumps([item["raw"] for item in listed]), encoding="utf-8")
        {"android": android, "ios": ios}[platform](frames, views, folder, given)
        read = json.loads(views.read_text(encoding="utf-8"))
    wrong = [f"frame {at} differs in {part}" for at, (item, view) in enumerate(zip(listed, read, strict=True)) if (part := differs(item["raw"], item["truth"], view))]
    print(json.dumps({"passed": not wrong, **({"why": "; ".join(wrong)} if wrong else {})}))
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
