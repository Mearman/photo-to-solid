"""Many small records in one file, so that a set takes few files on a shared disk. A pack is `NAME.bin` with the bytes and `NAME.json` with the place, length, and description of each record."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any, Iterator

Json = dict[str, Any]
# The places of a solid that its record holds: first those near its surface, and then those all around it.
NEAR, AROUND = 12288, 4096


class Writer:
    def __init__(self, path: Path) -> None:
        self.path = path
        self.bytes = path.with_suffix(".part").open("wb")
        self.rows: list[Json] = []

    def add(self, told: Json, contents: dict[str, bytes]) -> None:
        places = {}
        for name, content in contents.items():
            places[name] = [self.bytes.tell(), len(content)]
            self.bytes.write(content)
        self.rows.append({**told, "places": places})

    def close(self) -> None:
        self.bytes.close()
        self.path.with_suffix(".part").rename(self.path.with_suffix(".bin"))
        self.path.with_suffix(".json").write_text(json.dumps(self.rows), encoding="utf-8")


class Pack:
    def __init__(self, path: Path) -> None:
        self.path = path.with_suffix(".bin")
        self.rows: list[Json] = json.loads(path.with_suffix(".json").read_text(encoding="utf-8"))

    def read(self, at: int, name: str) -> bytes:
        place, length = self.rows[at]["places"][name]
        with self.path.open("rb") as source:
            source.seek(place)
            return source.read(length)


def names(row: Json) -> set[str]:
    """What a record tells its object by: the name in its data set and the digest of its shape, of which it has one or both."""
    return {str(row[key]) for key in ("uuid", "key") if key in row}


def allowed(rows: list[Json], barred: set[str]) -> list[Json]:
    """The records without those of the objects that are held out. Training takes its records through this, and the published list of what a run has seen is made with it."""
    return [row for row in rows if names(row).isdisjoint(barred)]


def packs(folder: Path, pattern: str, barred: set[str]) -> Iterator[Pack]:
    """The packs of a folder without the records of the objects that are held out."""
    for path in sorted(folder.glob(pattern + ".json")):
        pack = Pack(path)
        pack.rows = allowed(pack.rows, barred)
        yield pack
