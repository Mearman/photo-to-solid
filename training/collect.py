"""Gather what is published of the finished runs: `collect.py RUNS CHECKPOINTS [NAME...]`.

RUNS holds a folder for each run, and CHECKPOINTS gets every checkpoint of `results.py` in the project's weight format, with the log of each run beside them as `RUN.log.json` and what the checkpoint comes from as `NAME.lineage.json`. A checkpoint whose run is not finished is an error, unless others are named.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path
from typing import Any

import models
import results
from train_decoder import seeing

HERE = Path(__file__).resolve().parent


def without_places(value: Any) -> Any:
    """The same value with every absolute path cut to its folder's name and its own, since a log is published and the rest tells of the machine alone."""
    if isinstance(value, dict):
        return {key: without_places(own) for key, own in value.items()}
    if isinstance(value, list):
        return [without_places(own) for own in value]
    return "/".join(Path(value).parts[-2:]) if isinstance(value, str) and Path(value).is_absolute() else value


def converted(name: str, own: results.Checkpoint, runs: Path, checkpoints: Path) -> None:
    script = "export_field.py" if own.phase == "2" else "export_decoder.py"
    stem = name.removesuffix(f"-{own.precision}")
    subprocess.run([sys.executable, str(HERE / script), str(runs / (own.rewarded or own.taught) / "final.pt"), stem, str(checkpoints), *(["--int4"] if own.precision == "int4" else [])], check=True)


def encoder(own: results.Checkpoint, config: dict[str, Any]) -> int:
    """How many numbers the encoder of a checkpoint has by the definition of its network, which the count in its file must equal (`A-157`)."""
    network = models.FieldGenerator if own.phase == "2" else models.CadDecoder
    return seeing(network(models.Shape(**config["shape"])))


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
                told = without_places(json.loads((given.runs / run / "log.json").read_text(encoding="utf-8")))
                (given.checkpoints / f"{run}.log.json").write_text(json.dumps(told, indent=1) + "\n", encoding="utf-8")
        if not all(path.exists() for path in results.files(name, given.checkpoints)):
            converted(name, own, given.runs, given.checkpoints)
    # The lineage of a quantised checkpoint names the digest of its FP16 parent.
    for name in given.names or results.CHECKPOINTS:
        logs = results.logs_of(name, given.checkpoints)
        manifest, _ = results.lineage(name, logs, given.checkpoints)
        own = results.CHECKPOINTS[name]
        manifest["encoder"] = encoder(own, logs[own.taught]["config"])
        (given.checkpoints / f"{name}.lineage.json").write_text(json.dumps(manifest, indent=1) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
