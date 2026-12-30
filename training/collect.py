"""Gather what is published of the finished runs: `collect.py RUNS CHECKPOINTS [NAME...]`.

RUNS holds a folder for each run, and CHECKPOINTS gets every checkpoint of `results.py` in the project's weight format, with the log of each run beside them as `RUN.log.json`. A checkpoint whose run is not finished is an error, unless others are named.
"""

from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
from pathlib import Path

import results

HERE = Path(__file__).resolve().parent


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runs", type=Path, help="the folder of the runs")
    parser.add_argument("checkpoints", type=Path, help="the folder to fill")
    parser.add_argument("names", nargs="*", help="the checkpoints, which are all unless some are named")
    given = parser.parse_args()
    given.checkpoints.mkdir(parents=True, exist_ok=True)
    for name in given.names or results.CHECKPOINTS:
        own = results.CHECKPOINTS[name]
        for run in (own.taught, own.rewarded):
            if run:
                shutil.copyfile(given.runs / run / "log.json", given.checkpoints / f"{run}.log.json")
        if all(path.exists() for path in results.files(name, given.checkpoints)):
            continue
        script = "export_field.py" if own.phase == "2" else "export_decoder.py"
        stem = name.removesuffix(f"-{own.precision}")
        subprocess.run([sys.executable, str(HERE / script), str(given.runs / (own.rewarded or own.taught) / "final.pt"), stem, str(given.checkpoints), *(["--int4"] if own.precision == "int4" else [])], check=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
