#!/usr/bin/env python3
"""Lay out the folder of the model weight registry from which the application fetches what it ships on demand (`A-030`, `A-105`).

`weight_registry.py FOLDER` converts each weight that the manifest ships, from the published files that it pins, and writes each converted file under its identifier, which is its address below that of the registry. A file whose chunks differ from those that the manifest pins is refused, since no application would accept it. Beside each weight lie the licence texts of its publisher and of the models that it descends from, and a card states its source, its ancestry, and how it was changed. It uploads nothing.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
from pathlib import Path

import convert_weight
import weight_signatures

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "manifests/deps.json"
CARD = """---
license: mit
base_model: {base}
---
# Weights for photo-to-solid

These files are read by https://github.com/Mearman/photo-to-solid alone, which checks every chunk of them against its own manifest.

{rows}
"""


def model(entry: dict[str, object]) -> str:
    """The name of a published model on Hugging Face, from the address that its entry pins."""
    return "/".join(str(entry["source"]).removeprefix("https://huggingface.co/").split("/")[:2])


def ancestry(entry: dict[str, object], entries: dict[str, dict[str, object]]) -> list[str]:
    """A line for each model and dataset behind a weight, with its licence, as the manifest discloses them (`A-096`)."""
    found: list[str] = []
    waiting = [entry]
    while waiting:
        lineage = waiting.pop(0).get("lineage", {})
        for kind in ("bases", "teachers", "datasets"):
            named = lineage.get(kind, []) if isinstance(lineage, dict) else []
            # A weight without any gives the reason instead of a list.
            for name in named if isinstance(named, list) else []:
                line = f"- {'dataset' if kind == 'datasets' else 'model'} `{name}`, {entries[name]['source']}: {entries[name]['licence']}"
                if line not in found:
                    found.append(line)
                    waiting.append(entries[name])
    return ["It descends from:", "", *found]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    default = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "photo-to-solid/published"
    parser.add_argument("folder", type=Path)
    parser.add_argument("--cache", type=Path, default=default, help="where published files are kept between runs")
    arguments = parser.parse_args()
    entries = json.loads(MANIFEST.read_text(encoding="utf-8"))["entries"]
    shipped = [entry for entry in entries if entry["kind"] == "weight" and entry["status"] == "shipped"]
    if other := [entry["name"] for entry in shipped if entry["licence"] != "MIT"]:
        raise SystemExit(f"the card states the MIT licence, which these do not have: {', '.join(other)}")
    rows = []
    for entry in shipped:
        pinned = {file["identifier"]: file["chunks"] for form in entry["converted"] for file in form["files"]}
        files = weight_signatures.published(entry, arguments.cache)
        made = [file for form in convert_weight.forms(entry["name"], files, convert_weight.SIZES) for file in form["files"]]
        if wrong := sorted({file["identifier"] for file in made if pinned.get(file["identifier"]) != file["chunks"]} | pinned.keys() - {file["identifier"] for file in made}):
            raise SystemExit(f"these differ from what the manifest pins: {', '.join(wrong)}")
        rows += [f"`{entry['name']}` is {entry['source']} converted to the weight format of the project, at its published precision and in half precision, without training. Its licence is in `{entry['name']}/LICENSE`.", "", *ancestry(entry, {item["name"]: item for item in entries}), ""]
        rows += ["| File | Bytes | SHA-256 |", "| --- | --- | --- |"]
        for file in made:
            path = arguments.folder / file["identifier"]
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(file["content"])
            digest = hashlib.sha256(file["content"]).hexdigest()
            rows.append(f"| `{file['identifier']}` | {len(file['content'])} | `{digest}` |")
            print(f"{file['identifier']} {len(file['content'])} {digest}")
        shutil.copytree(ROOT / "manifests/licences" / entry["name"], arguments.folder / entry["name"], dirs_exist_ok=True)
    # Hugging Face gives a small file as text unless it is stored like a large one, and the application takes no text for a weight.
    (arguments.folder / ".gitattributes").write_text("".join(f"{entry['name']}/*@* filter=lfs diff=lfs merge=lfs -text\n" for entry in shipped), encoding="utf-8")
    (arguments.folder / "README.md").write_text(CARD.format(base=json.dumps([model(entry) for entry in shipped]), rows="\n".join(rows)), encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
