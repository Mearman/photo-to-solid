#!/usr/bin/env python3
"""Runs the benchmark job and writes `reports/benchmark/<environment>.json` (`A-039`, `A-059`).

`benchmark_job.py CONFIGURATION [--environment NAME] [--photographs FOLDER]` runs the benchmark multi-view job on the photographs in the folder, or on ones that it renders of the stated number and size, and records the digest of the workload and the two shares that `bench::serialisation_share` and `bench::digest_share` judge.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHARES = {"serialise_share": ("serialise_share_max", "bench::serialisation_share"), "hash_share": ("hash_share_max", "bench::digest_share")}


def workload_digest(configuration: Path) -> str:
    stated = json.loads(configuration.read_text(encoding="utf-8"))
    return hashlib.sha256(json.dumps(stated["benchmark_multi_view"], sort_keys=True).encode()).hexdigest()


def pixels(photograph: Path) -> int:
    """The size of a PNG file's image, from its header."""
    header = photograph.read_bytes()[:24]
    if header[:8] != b"\x89PNG\r\n\x1a\n":
        raise SystemExit(f"{photograph} is no PNG file")
    width, height = struct.unpack(">II", header[16:24])
    return width * height


def measured(stated: dict[str, object], folder: Path) -> dict[str, float]:
    """The shares of the job's time, from one run of the application on the photographs in `folder`. Hashing is part of the exchange (`A-039`), so it counts in both."""
    photographs = sorted(folder.glob("*.png"))
    if len(photographs) != stated["photos"]:
        raise SystemExit(f"{folder} holds {len(photographs)} photographs, and the job has {stated['photos']}")
    if small := [path.name for path in photographs if round(pixels(path) / 1e6) != stated["megapixels"]]:
        raise SystemExit(f"these photographs do not have {stated['megapixels']} megapixels: {', '.join(small)}")
    subprocess.run(["cargo", "build", "--quiet", "--release", "--locked", "-p", "application-native", "--no-default-features"], cwd=ROOT, check=True)
    metadata = json.loads(subprocess.run(["cargo", "metadata", "--quiet", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT, stdout=subprocess.PIPE, check=True).stdout)
    program = Path(metadata["target_directory"], "release/application-native")
    with tempfile.TemporaryDirectory(prefix="benchmark-") as scratch:
        done = subprocess.run([program, "--benchmark", str(stated["mode"]), Path(scratch, "data"), Path(scratch, "libraries"), *photographs], stdout=subprocess.PIPE, text=True, encoding="utf-8", check=False)
    told = json.loads(done.stdout) if done.stdout else {"state": "not run"}
    if told["state"] != "completed":
        raise SystemExit(f"the benchmark job is {told['state']}")
    return {"serialise_share": (told["digests"] + told["storage"]) / told["elapsed"], "hash_share": told["digests"] / told["elapsed"]}


def judged(shares: dict[str, float], limits: dict[str, object]) -> dict[str, list[str]]:
    """What fails each test: a share above its threshold."""
    failures: dict[str, list[str]] = {}
    for name, (threshold, test) in SHARES.items():
        value, most = shares[name], limits[threshold]["value"]
        failures[test] = [] if value <= most else [f"{name} is {value}, above {most}: a reason to reopen"]
    return failures


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("configuration", type=Path)
    parser.add_argument("--environment", default=os.environ.get("PHOTO_TO_SOLID_ENVIRONMENT", "mac-local"))
    parser.add_argument("--photographs", type=Path)
    chosen = parser.parse_args(arguments)
    stated = json.loads(chosen.configuration.read_text(encoding="utf-8"))["benchmark_multi_view"]
    with tempfile.TemporaryDirectory(prefix="photographs-") as folder:
        if chosen.photographs is None:
            subprocess.run(["cargo", "run", "--quiet", "--release", "--locked", "-p", "recon-testkit", "--bin", "benchmark_photographs", "--", folder, str(stated["photos"]), str(stated["megapixels"])], cwd=ROOT, check=True)
        shares = measured(stated, chosen.photographs or Path(folder))
    path = ROOT / "reports/benchmark" / f"{chosen.environment}.json"
    committed = json.loads(path.read_text(encoding="utf-8")) if path.is_file() else {}
    current = workload_digest(chosen.configuration)
    limits = json.loads((ROOT / "configs/limits.json").read_text(encoding="utf-8"))
    failures = judged(shares, limits)
    failures["bench::report_current"] = [] if committed.get("workload") == current else ["the committed report names another workload, or there is none"]
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps({"workload": current, **shares}, indent=2) + "\n", encoding="utf-8", newline="\n")
    for test, lines in failures.items():
        for line in lines:
            print(f"  {line}")
        print(f"test {test} ... {'FAILED' if lines else 'ok'}")
    return 1 if any(failures.values()) else 0


if __name__ == "__main__":
    sys.exit(main())
