"""Prepare everything that the runs and the evaluation read, from the published sets: `prepare.py DATA COMPILER [--jobs N] [--no-fetch]`.

DATA is filled by `fetch.py`, then by the conversion of the programs and sequences into `parts`, the cameras of the photographed parts, and the packs of both phases in `renders` and `fields`. Each file has its name only once it is whole, and one that is there is not made again, so that a preparation that was stopped goes on.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import subprocess
import sys
import tarfile
import tempfile
from collections.abc import Callable, Iterable
from pathlib import Path

HERE = Path(__file__).resolve().parent
# The sequences that one job converts, and the names of the converted ones.
CHUNK, SEQUENCES = 600, "deepcad-"


def run(script: str, *arguments: str | Path) -> None:
    subprocess.run([sys.executable, str(HERE / script), *map(str, arguments)], check=True, stdout=subprocess.DEVNULL)


def each(jobs: int, work: Iterable[Callable[[], None]]) -> None:
    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        for one in [pool.submit(own) for own in work]:
            one.result()


def checked(compiler: str, converted: Path, target: Path) -> None:
    """Keeps the converted parts that compile, with the report beside them, which comes last and marks the pair as whole."""
    kept, report = target.with_suffix(".kept"), target.with_suffix(".report")
    parts = [path.with_name(f".{path.name}") for path in (kept, report)]
    run("check_programs.py", compiler, converted, *parts)
    parts[0].rename(kept)
    parts[1].rename(report)


def programs(data: Path, compiler: str, source: Path) -> None:
    target = data / "parts" / f"{source.parent.name}-{source.stem}"
    if target.with_suffix(".report").exists():
        return
    with tempfile.TemporaryDirectory() as folder:
        converted = Path(folder, "converted.jsonl")
        run("convert_programs.py", converted, source)
        checked(compiler, converted, target)


def sequences(data: Path, compiler: str, jobs: int) -> None:
    whole = data / "sequences.jsonl"
    if not whole.exists():
        with tempfile.TemporaryDirectory() as folder:
            with tarfile.open(data / "deepcad.tar") as archive:
                archive.extract("data/cad_json.tar.gz", folder, filter="data")
            part = data / ".sequences.jsonl"
            run("convert_sequences.py", part, Path(folder, "data/cad_json.tar.gz"))
            part.rename(whole)
    lines = whole.read_text(encoding="utf-8").splitlines(keepends=True)

    def one(at: int) -> None:
        target = data / "parts" / f"{SEQUENCES}{at // CHUNK:03}"
        if target.with_suffix(".report").exists():
            return
        with tempfile.TemporaryDirectory() as folder:
            chunk = Path(folder, "chunk.jsonl")
            chunk.write_text("".join(lines[at : at + CHUNK]), encoding="utf-8")
            checked(compiler, chunk, target)

    each(jobs, [lambda at=at: one(at) for at in range(0, len(lines), CHUNK)])


def photographed(data: Path, compiler: str) -> None:
    """The cameras of the photographed parts, and the pack of those that training sees."""
    listed, target = data / "photographed.kept", data / "photos.tar"
    if not target.exists():
        with tarfile.open(data / "openrealcad.tar") as archive:
            names = {Path(member.name).parent.name for member in archive if member.name.endswith(".jpg")}
        rows = [line for path in sorted((data / "parts").glob(f"{SEQUENCES}*.kept")) for line in path.read_text(encoding="utf-8").splitlines(keepends=True) if json.loads(line)["uuid"] in names]
        listed.write_text("".join(rows), encoding="utf-8")
        with tempfile.TemporaryDirectory() as folder:
            given = "".join(json.dumps({"given": {"tokens": json.loads(line)["tokens"]}}) + "\n" for line in rows)
            subprocess.run([compiler, folder], input=given, text=True, check=True, stdout=subprocess.DEVNULL)
            part = data / ".photos.tar"
            run("photographs.py", listed, folder, data / "openrealcad.tar", part)
        part.rename(target)
    if not (data / "renders/photographs.json").exists():
        run("pack_photographs.py", target, listed, data / "renders/photographs")


def packed(script: str, target: Path, *arguments: str | Path) -> None:
    # A pack's description is written after its bytes.
    if not target.with_suffix(".json").exists():
        run(script, *arguments)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path, help="the folder of the data sets")
    parser.add_argument("compiler", help="the built example compile_parts")
    parser.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 1) // 4), help="how many files are worked on at once (default: %(default)s)")
    parser.add_argument("--no-fetch", action="store_true", help="work with the published files that are there")
    given = parser.parse_args()
    data, compiler, jobs = given.data, given.compiler, given.jobs
    for folder in ("parts", "renders", "fields"):
        (data / folder).mkdir(parents=True, exist_ok=True)
    if not given.no_fetch:
        run("fetch.py", data)
    each(jobs, [lambda source=source: programs(data, compiler, source) for source in sorted((data / "z2c/data").rglob("*.parquet"))])
    if (data / "deepcad.tar").exists():
        sequences(data, compiler, jobs)
    if (data / "openrealcad.tar").exists():
        photographed(data, compiler)
    kept = [path for path in sorted((data / "parts").glob("*.kept")) if path.stat().st_size]
    renders = [lambda own=own: packed("render_parts.py", data / "renders" / own.stem, compiler, data / "renders" / own.stem, own) for own in kept]
    solids = [*sorted((data / "gso/data").glob("*.tar")), *(own for own in kept if not own.name.startswith(SEQUENCES))]
    fields = [lambda own=own: packed("render_fields.py", data / "fields" / own.stem, data / "fields" / own.stem, own, "--compiler", compiler) for own in solids]
    each(jobs, [*renders, *fields])
    print(json.dumps({folder: len(list((data / folder).glob("*.json"))) for folder in ("renders", "fields")}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
