"""Convert CadQuery programs into the representation of `A-010`: `convert_programs.py OUT FILE.parquet...`.

Each line of OUT holds one program's identifier and either its features and tokens or the reason why it was dropped. A program is `unsupported` when it uses an operation that the representation lacks, `unread` when it holds a construct that the reader does not know, `unsuited` when only the tokens cannot express it, and `broken` when it fails by itself.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import itertools
import json
import multiprocessing
import os
import signal
import sys
from concurrent.futures.process import BrokenProcessPool
from pathlib import Path
from typing import Any, Iterator

import pyarrow.parquet as parquet

import parts
import programs

# The seconds of processor time after which a program counts as broken: a stuck Boolean would hold up all others.
SECONDS = 20
# The seconds after which the system ends a process whose program is stuck inside the CAD kernel, where no handler of Python runs.
LAST = 3 * SECONDS
# How many programs are handed out at once.
BATCH = 256
# A process that is forked while other threads run may inherit a lock that nobody opens again.
FRESH = multiprocessing.get_context("spawn")


def converted(name: str, text: str) -> dict[str, Any]:
    """What became of one program."""

    def stop(*_: Any) -> None:
        raise TimeoutError

    signal.signal(signal.SIGVTALRM, stop)
    signal.setitimer(signal.ITIMER_VIRTUAL, SECONDS)
    signal.signal(signal.SIGPROF, signal.SIG_DFL)
    signal.setitimer(signal.ITIMER_PROF, LAST)
    try:
        found = programs.read(text)
        box = found.real.combine().val().BoundingBox() if found.real.size() > 1 else found.real.val().BoundingBox()
        volume = sum(solid.Volume() for solid in found.real.solids().vals()) or found.real.val().Volume()
        low, high = (box.xmin, box.ymin, box.zmin), (box.xmax, box.ymax, box.zmax)
        size = max(two - one for one, two in zip(low, high)) / 2
        features = parts.fitted(found.features, low, high)
        own: dict[str, Any] = {"uuid": name, "volume": volume / size**3, "extent": [(two - one) / size for one, two in zip(low, high)], "part": parts.representation(features)}
        try:
            own["tokens"] = [parts.feature_tokens(feature) for feature in features]
        except parts.Unsuited as reason:
            own["unsuited"] = str(reason)
        return own
    except programs.Unread as reason:
        return {"uuid": name, "unread": str(reason)}
    except programs.Unsupported as reason:
        return {"uuid": name, "unsupported": str(reason)}
    except Exception as error:  # CadQuery and its kernel raise errors of many kinds, and each is the program's own failure.
        return {"uuid": name, "broken": f"{type(error).__name__}: {error}"[:200]}
    finally:
        signal.setitimer(signal.ITIMER_VIRTUAL, 0)
        signal.setitimer(signal.ITIMER_PROF, 0)


def listed(files: list[str]) -> Iterator[tuple[str, str]]:
    """Every program with its identifier, file by file."""
    for path in files:
        source = parquet.ParquetFile(path)
        for index in range(source.num_row_groups):
            for row in source.read_row_group(index, columns=["uuid", "cadquery_file"]).to_pylist():
                yield str(row["uuid"]), bytes(row["cadquery_file"]).decode()


def outcomes(rows: Iterator[tuple[str, str]]) -> Iterator[dict[str, Any]]:
    """What became of each program. One that brings the CAD kernel down ends its process, so the others beside it are converted again, each in a process of its own."""
    count = len(os.sched_getaffinity(0))
    pool = concurrent.futures.ProcessPoolExecutor(count, mp_context=FRESH)
    while batch := list(itertools.islice(rows, BATCH)):
        try:
            yield from list(pool.map(converted, *zip(*batch), chunksize=4))
        except BrokenProcessPool:
            pool = concurrent.futures.ProcessPoolExecutor(count, mp_context=FRESH)
            with concurrent.futures.ThreadPoolExecutor(count) as threads:
                yield from threads.map(alone, batch)
    pool.shutdown()


def alone(row: tuple[str, str]) -> dict[str, Any]:
    with concurrent.futures.ProcessPoolExecutor(1, mp_context=FRESH) as pool:
        try:
            return pool.submit(converted, *row).result()
        except BrokenProcessPool:
            return {"uuid": row[0], "broken": "it ended its process"}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="the converted programs, one JSON object on each line")
    parser.add_argument("files", nargs="+", metavar="file", help="a Parquet file of the published set")
    given = parser.parse_args()
    out, files = given.out, given.files
    count: collections.Counter[str] = collections.Counter()
    with out.open("w", encoding="utf-8") as target:
        for one in outcomes(listed(files)):
            count[next((kind for kind in ("unsupported", "unread", "broken", "unsuited") if kind in one), "kept")] += 1
            target.write(json.dumps(one) + "\n")
    print(json.dumps(count))
    return 0


if __name__ == "__main__":
    sys.exit(main())
