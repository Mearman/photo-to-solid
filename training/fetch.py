"""Fetch the published data sets and weights that the runs and the evaluation read: `fetch.py DATA [NAME...]`.

Each comes from the revision that `manifests/deps.json` pins, and one that is complete is not fetched again. OpenRealCAD is published without revisions, so each of its files is held against the digest that its own index gives, and DeepCAD is one archive with the digest that is stated here.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import fnmatch
import hashlib
import json
import shutil
import sys
import tarfile
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import convert_weight  # noqa: E402

Json = dict[str, Any]
MANIFEST = ROOT / "manifests/deps.json"
# Each repository with its folder and the files that are read.
PUBLISHED = {
    "dino-vitb16": ("dino-vitb16", ("pytorch_model.bin",)),
    "dino-vits16": ("dino-vits16", ("pytorch_model.bin",)),
    "triposr-upstream": ("triposr", ("model.ckpt",)),
    "triposr": ("triposr-published", ("*.onnx", "*.onnx.data")),
    "google-scanned-objects": ("gso", ("*.tar",)),
    "zero-to-cad-100k": ("z2c", ("*.parquet",)),
}
DEEPCAD = ("http://www.cs.columbia.edu/cg/deepcad/data.tar", "ff57e7030f45d2d9ed76777ec369bd594221c5fcc178dacbc821923df66d66e1")
OPENREALCAD = "https://www.modelscope.cn/api/v1/datasets/yeguomao/RealCAD/repo"
TRIES, PAGE, AT_ONCE = 5, 100, 8


def opened(address: str) -> Any:
    for tried in range(TRIES):
        try:
            return urllib.request.urlopen(address, timeout=120)
        except OSError:
            if tried + 1 == TRIES:
                raise
    raise AssertionError("a loop without a turn")


def saved(address: str, target: Path, digest: str | None = None) -> None:
    """Fetches one file. It has its name only once it is whole."""
    if target.exists():
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    part, found = target.with_name(target.name + ".part"), hashlib.sha256()
    with opened(address) as source, part.open("wb") as file:
        while block := source.read(1 << 20):
            found.update(block)
            file.write(block)
    if digest is not None and found.hexdigest() != digest:
        raise SystemExit(f"{address} has another digest")
    part.rename(target)


def repository(name: str, data: Path) -> None:
    entries: list[Json] = json.loads(MANIFEST.read_text(encoding="utf-8"))["entries"]
    source = next(str(entry["source"]) for entry in entries if entry["name"] == name)
    folder, wanted = PUBLISHED[name]
    base, _, revision = source.partition("/tree/")
    host, _, path = base.partition("huggingface.co/")
    kind = path if path.startswith("datasets/") else f"models/{path}"
    with opened(f"{host}huggingface.co/api/{kind}/revision/{revision}") as answer:
        files = [own["rfilename"] for own in json.load(answer)["siblings"]]
    files = [own for own in files if any(fnmatch.fnmatch(own, pattern) for pattern in wanted)]
    with concurrent.futures.ThreadPoolExecutor(AT_ONCE) as pool:
        list(pool.map(lambda own: saved(f"{base}/resolve/{revision}/{urllib.parse.quote(own)}", data / folder / own), files))


def openrealcad(data: Path) -> None:
    target = data / "openrealcad.tar"
    if target.exists():
        return
    files: list[Json] = []
    page = 1
    while True:
        with opened(f"{OPENREALCAD}/tree?Revision=master&Root=&Recursive=true&PageNumber={page}&PageSize={PAGE}") as answer:
            listed = json.load(answer)["Data"]["Files"]
        files += [own for own in listed if own["Type"] == "blob"]
        page += 1
        if len(listed) < PAGE:
            break
    folder = data / "openrealcad"
    with concurrent.futures.ThreadPoolExecutor(AT_ONCE) as pool:
        list(pool.map(lambda own: saved(f"{OPENREALCAD}?Revision=master&FilePath={urllib.parse.quote(own['Path'])}", folder / own["Path"], own["Sha256"] or None), files))
    part = target.with_suffix(".part")
    with tarfile.open(part, "w") as archive:
        archive.add(folder, folder.name)
    part.rename(target)
    shutil.rmtree(folder)


def converted(data: Path) -> None:
    """The weights of the model that generates from one photograph, in the form that the runtime loads."""
    target, source = data / "triposr-runtime", data / PUBLISHED["triposr"][0]
    names = {name: target / f"triposr-{name}-int8.p2sw" for name in ("triplane", "decoder")}
    if all(path.exists() for path in names.values()):
        return
    repository("triposr", data)
    found = {path.relative_to(source).as_posix(): path for path in source.rglob("*") if path.is_file()}
    target.mkdir(exist_ok=True)
    for file in convert_weight.forms("triposr", found, convert_weight.SIZES)[0]["files"]:
        (target / file["path"]).write_bytes(file["content"])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path, help="the folder to fill")
    names = [*(name for name in PUBLISHED if name != "triposr"), "deepcad", "openrealcad", "triposr"]
    parser.add_argument("names", nargs="*", help=f"what to fetch, which is all unless some are named: {', '.join(names)}")
    given = parser.parse_args()
    if unknown := set(given.names) - set(names):
        parser.error(f"unknown: {', '.join(sorted(unknown))}")
    for name in given.names or names:
        if name == "deepcad":
            saved(DEEPCAD[0], given.data / "deepcad.tar", DEEPCAD[1])
        elif name == "openrealcad":
            openrealcad(given.data)
        elif name == "triposr":
            converted(given.data)
        else:
            repository(name, given.data)
        print(name, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
