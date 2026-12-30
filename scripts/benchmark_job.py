#!/usr/bin/env python3
"""Runs the benchmark job and writes `reports/benchmark/<environment>.json` (`A-039`, `A-059`).

`benchmark_job.py CONFIGURATION [--environment NAME]` records the digest of the workload, and for each share that `bench::serialisation_share` and `bench::digest_share` judge, its value or that nothing measures it yet. A share that is not measured fails its test.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHARES = {"serialise_share": ("serialise_share_max", "bench::serialisation_share"), "hash_share": ("hash_share_max", "bench::digest_share")}


def workload_digest(configuration: Path) -> str:
    stated = json.loads(configuration.read_text(encoding="utf-8"))
    return hashlib.sha256(json.dumps(stated["benchmark_multi_view"], sort_keys=True).encode()).hexdigest()


def judged(shares: dict[str, float | None], limits: dict[str, object]) -> dict[str, list[str]]:
    """What fails each test: a share that nothing measured, or one above its threshold."""
    failures: dict[str, list[str]] = {}
    for name, (threshold, test) in SHARES.items():
        value, most = shares.get(name), limits[threshold]["value"]
        failures[test] = [f"{name} is not measured: the application has no instrumentation for it"] if value is None else [] if value <= most else [f"{name} is {value}, above {most}: a reason to reopen"]
    return failures


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("configuration", type=Path)
    parser.add_argument("--environment", default=os.environ.get("PHOTO_TO_SOLID_ENVIRONMENT", "mac-local"))
    chosen = parser.parse_args(arguments)
    shares: dict[str, float | None] = dict.fromkeys(SHARES)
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
