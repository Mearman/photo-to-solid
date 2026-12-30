#!/usr/bin/env python3
"""Writes the evidence record of the connected device or simulator (`A-120`).

`device_evidence.py android|ios FILE [--sensor-run FILE]` runs the parity suite of the device's target and writes the record. `passing_checks` names only what ran and passed: `parity`, and `A-089` where `--sensor-run` gives the accuracy of a live session. A record of an emulator or a simulator says so, and counts for nothing. The maintainer adds it to the support matrix and approves that change.
"""

from __future__ import annotations

import argparse
import datetime
import json
import subprocess
import sys
from pathlib import Path

import parity
from build_digest import digest

ROOT = Path(__file__).resolve().parent.parent


def told(*command: str) -> str:
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip()


def device(platform: str) -> dict[str, object]:
    """What the connected device is: its name, its processor architecture, whether it is emulated, and the parity target that stands for it."""
    if platform == "android":
        prop = lambda name: told("adb", "shell", "getprop", name)  # noqa: E731
        abi = prop("ro.product.cpu.abi")
        emulated = prop("ro.boot.qemu") == "1" or prop("ro.kernel.qemu") == "1"
        return {"host": f"{prop('ro.product.model')}, Android {prop('ro.build.version.release')}", "arch": {"arm64-v8a": "aarch64", "x86_64": "x86_64"}.get(abi, abi), "emulated": emulated, "target": "android-emulator@linux-ci"}
    booted = [(runtime, item) for runtime, items in json.loads(told("xcrun", "simctl", "list", "devices", "booted", "--json"))["devices"].items() for item in items]
    if not booted:
        raise SystemExit("no simulator is booted, and a physical iOS device is not yet driven by this script")
    runtime, item = booted[0]
    return {"host": f"{item['name']}, {runtime.rsplit('.', 1)[-1]}", "arch": "aarch64", "emulated": True, "target": "ios-simulator@macos-ci"}


def record(platform: str, sensor: Path | None) -> dict[str, object]:
    found = device(platform)
    target = str(found.pop("target"))
    passed = ["parity"] if parity.run(target, ROOT) == 0 else []
    accuracy = json.loads(sensor.read_text(encoding="utf-8")) if sensor else None
    if accuracy:
        passed.append("A-089")
    return {"class": f"depth-sensor {accuracy['sensor_model']}" if accuracy else f"target {target}", "build_digest": digest(ROOT), "date": datetime.date.today().isoformat(), "passing_checks": passed, "sensor": accuracy, **found}


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("platform", choices=("android", "ios"))
    parser.add_argument("file", type=Path)
    parser.add_argument("--sensor-run", type=Path)
    chosen = parser.parse_args(arguments)
    chosen.file.write_text(json.dumps(record(chosen.platform, chosen.sensor_run), indent=2) + "\n", encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
