"""Set out the held-out objects for `make_solids`: `held_out.py PHASE DATA OUT [--compiler COMPILER]`.

OUT gets the photographs of every split, the reference solid of every object, and `NAME.jsonl` for each split of `configs/eval.json` with one job for each object, once as a custom model gets it and once with what the Phase 1 route gets besides (`baseline_inputs`). `objects.json` names the objects in the order of the jobs.
"""

from __future__ import annotations

import argparse
import collections
import io
import json
import subprocess
import sys
import tarfile
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image

import check_programs
import packs
import photographs
import shapes
import turning
from render_fields import read_painted

Array = np.ndarray[Any, Any]
Json = dict[str, Any]
EVAL = Path(__file__).resolve().parent.parent / "configs/eval.json"
# The least share of the surface that faces with one normal hold where they count as a flat face, and the largest angle at which one still faces the camera.
FLAT, FACING = 0.01, np.radians(60.0)
# The side of a scan's photograph, the rays along the side of a pixel, and the side to which a texture is reduced.
SIDE, FINE, TEXTURE = 256, 4, 2048
# The light on a scan: the share that comes from everywhere, and where the rest stands, on the camera's side and above.
AMBIENT, LIGHT = 0.35, np.array([0.0, -0.69, -0.724])


def write_stl(path: Path, places: Array, faces: Array) -> None:
    record = np.zeros(len(faces), np.dtype([("normal", "<f4", 3), ("corners", "<f4", (3, 3)), ("rest", "<u2")]))
    record["corners"] = places[faces]
    path.write_bytes(bytes(80) + np.uint32(len(faces)).tobytes() + record.tobytes())


def depth_axis(places: Array, faces: Array, turn: Array) -> Array:
    """The depth axis of `A-095`: the normal of the flat face turned most directly towards the camera, or on a part without one that faces it, the viewing direction. The third line of `turn` runs into the scene."""
    across = np.cross(places[faces[:, 1]] - places[faces[:, 0]], places[faces[:, 2]] - places[faces[:, 0]]).astype(float)
    twice = np.linalg.norm(across, axis=1)
    real = twice > 0
    normals, index = np.unique((across[real] / twice[real, None]).round(3), axis=0, return_inverse=True)
    share = np.bincount(index.reshape(-1), twice[real]) / twice.sum()
    towards = -normals @ turn[2]
    towards[share < FLAT] = -1
    at = int(np.argmax(towards))
    axis = normals[at] if towards[at] >= np.cos(FACING) else turn[2]
    return np.asarray(axis / np.linalg.norm(axis))


def reference_depth(places: Array, faces: Array, turn: Array) -> float:
    """The extent of a solid along its depth axis, which the user would measure."""
    return float(np.ptp(places @ depth_axis(places, faces, turn)))


def job(kind: str, views: list[Json], depth: float | None, posed: bool) -> Json:
    photos = [{key: view[key] for key in ("file", "size", "focal", *(("pose",) if posed else ()))} for view in views]
    return {"kind": kind, "photos": photos, **({"depth": depth} if depth is not None else {})}


def asked(reference: Path, seen: list[Json], parametric: bool) -> dict[str, Json]:
    """The jobs of a custom model and of the Phase 1 route for one object. Both get the same depth of a part, and the Phase 1 route the poses of several views too."""
    kind, depth = "parametric" if parametric else "organic", None
    if parametric:
        depth = reference_depth(*shapes.load(reference), np.array(seen[0]["pose"]["rotation"]))
    return {"custom": job(kind, seen, depth, posed=False), "phase1": job(kind, seen, depth, posed=len(seen) > 1)}


def stored(out: Path, name: str, image: Array) -> Json:
    path = out / "photos" / f"{name}.rgba"
    path.write_bytes(image.astype(np.uint8).tobytes())
    return {"file": str(path), "size": [image.shape[1], image.shape[0]]}


def painted(places: Array, faces: Array, spots: Array, texture: Array, turns: Array, moves: Array, focals: Array) -> Array:
    """What cameras see of a textured scan under one light, with the mask as the fourth channel. Each pixel is the mean of what `FINE` by `FINE` rays strike."""
    side, views, mesh = SIDE * FINE, len(turns), shapes.mesh(places.astype(np.float32), faces)
    struck, shares = shapes.struck(mesh, turns, moves, focals * FINE, side)
    normals, _ = shapes.look(mesh, turns, moves, focals * FINE, side)
    hit = struck >= 0
    weights = np.concatenate([shares, 1 - shares.sum(-1, keepdims=True)], -1)
    across, up = np.moveaxis((spots[np.maximum(struck, 0)] * weights[..., None]).sum(-2) % 1.0, -1, 0)
    height, width = texture.shape[:2]
    # The second axis of a texture's places runs up, and its lines run down.
    colour = texture[np.minimum(((1 - up) * height).astype(int), height - 1), np.minimum((across * width).astype(int), width - 1)] / 255.0
    light = AMBIENT + (1 - AMBIENT) * np.clip(normals @ LIGHT, 0, None)

    def pooled(values: Array) -> Array:
        found: Array = values.reshape(views, SIDE, FINE, SIDE, FINE, -1).mean((2, 4))
        return found

    share = pooled(hit[..., None].astype(float))
    inside = share >= 0.5
    seen = pooled(colour * light[..., None] * hit[..., None]) / np.maximum(share, 1 / FINE**2)
    return (np.concatenate([np.where(inside, seen, 0.0), inside], -1) * 255).round().astype(np.uint8)


def scans(data: Path, wanted: list[str], out: Path) -> dict[str, list[Json]]:
    """Photographs of each scanned object from the first round of cameras of its pack, in the colours of its texture, and the scan as the reference. The Phase 1 route finds its cameras in what an object shows, so a grey one would give it nothing."""
    left = set(wanted)
    rows: dict[str, Json] = {}
    for pack in packs.packs(data / "fields", "gso-*", set()):
        rows |= {row["uuid"]: row for row in pack.rows if row["uuid"] in left}
    views: dict[str, list[Json]] = {}
    for source in sorted((data / "gso/data").glob("*.tar")):
        found: dict[str, dict[str, bytes]] = {}
        with tarfile.open(source) as archive:
            for member in archive:
                name, _, ending = member.name.partition(".")
                if name in left and ending in ("obj", "texture.png"):
                    content = archive.extractfile(member)
                    assert content is not None
                    found.setdefault(name, {})[ending] = content.read()
        for name, files in found.items():
            row = rows[name]
            places, faces, spots = read_painted(files["obj"].decode("utf-8", "replace"))
            low, high = places.min(0), places.max(0)
            places = (places - (low + high) / 2) / ((high - low).max() / 2)
            texture = np.asarray(Image.open(io.BytesIO(files["texture.png"])).convert("RGB").resize((TEXTURE, TEXTURE), Image.Resampling.BOX))
            turns, moves, focals = (np.array(row[key][:4]) for key in ("turns", "moves", "focals"))
            images = painted(places, faces, spots, texture, turns, moves, focals)
            write_stl(out / "references" / f"{name}.stl", places, faces)
            views[name] = [
                {**stored(out, f"{name}-{view}", images[view]), "focal": row["focals"][view], "pose": {"rotation": row["turns"][view], "translation": row["moves"][view], "centre": [SIDE / 2, SIDE / 2]}}
                for view in range(4)
            ]
            left.discard(name)
    if left:
        raise SystemExit(f"no scan of {sorted(left)}")
    return views


def prints(data: Path, wanted: list[str], out: Path, compiler: str) -> tuple[dict[str, list[Json]], dict[str, str]]:
    """The four photographs of each printed part, whole and with their masks, the solid that was printed as the reference, and the key of each part's shape."""
    left = set(wanted)
    with tarfile.open(data / "photos.tar") as cut:
        told = cut.extractfile("poses.json")
        assert told is not None
        poses = json.load(told)
        masks: dict[str, dict[int, Array]] = {}
        for name in wanted:
            for view in poses["parts"][name]["views"]:
                content = cut.extractfile(f"{name}/{view['view']}.png")
                assert content is not None
                masks.setdefault(name, {})[view["view"]] = np.asarray(Image.open(io.BytesIO(content.read())))[..., 3]
    photos: dict[tuple[str, int], Array] = {}
    views: dict[str, list[Json]] = {name: [] for name in wanted}
    with tarfile.open(data / "openrealcad.tar") as source:
        for member in source:
            path = Path(member.name)
            if path.suffix == ".jpg" and path.parent.name in left:
                content = source.extractfile(member)
                assert content is not None
                photos[path.parent.name, int(path.stem)] = photographs.opened(content.read())
    for name in wanted:
        for own in poses["parts"][name]["views"]:
            photo, cut_out = photos[name, own["view"]], masks[name][own["view"]]
            side = cut_out.shape[0]
            left_edge, top = round(own["frame"][0] - own["frame"][2] / 2), round(own["frame"][1] - own["frame"][2] / 2)
            whole = np.zeros((*photo.shape[:2], 4), np.uint8)
            whole[..., :3] = photo
            lines, columns = np.nonzero(cut_out)
            whole[lines + top, columns + left_edge, 3] = 255
            if not lines.size or side != cut_out.shape[1]:
                raise SystemExit(f"{name} has a photograph without its part")
            pose = {"rotation": own["rotation"], "translation": own["translation"], "centre": [photo.shape[1] / 2, photo.shape[0] / 2]}
            views[name].append({**stored(out, f"{name}-{own['view']}", whole), "focal": poses["focal"], "pose": pose})
    # The cameras stand in the frame of the part whose numbers were rounded, which differs from the exact one by less than a step of its numbers.
    rounded = {row["uuid"]: row["tokens"] for file in sorted((data / "parts").glob("deepcad-*.kept")) for row in map(json.loads, file.read_text(encoding="utf-8").splitlines()) if row["uuid"] in left}
    (out / "wanted.json").write_text(json.dumps(wanted), encoding="utf-8")
    with tarfile.open(data / "deepcad.tar") as archive:
        archive.extract("data/cad_json.tar.gz", out, filter="data")
    subprocess.run([sys.executable, str(Path(__file__).with_name("convert_sequences.py")), str(out / "exact.jsonl"), str(out / "data/cad_json.tar.gz"), str(out / "wanted.json")], check=True, stdout=subprocess.DEVNULL)
    exact = {row["uuid"]: row["part"] for row in map(json.loads, (out / "exact.jsonl").read_text(encoding="utf-8").splitlines()) if "part" in row}
    if left - set(exact) or left - set(rounded):
        raise SystemExit(f"no solid of {sorted(left - set(exact) | left - set(rounded))}")
    # A feature that changes nothing is left out, as in training.
    parts = {row["uuid"]: row["part"] for row in check_programs.settled(compiler, [{"uuid": name, "part": exact[name]} for name in wanted], "part", collections.Counter())}
    if left - set(parts):
        raise SystemExit(f"the references {sorted(left - set(parts))} do not compile")
    solids = out / "solids"
    solids.mkdir(exist_ok=True)
    for at, answer in enumerate(check_programs.compiled([compiler, str(solids)], [{"given": {"part": parts[name]}} for name in wanted])):
        if not answer["valid"]:
            raise SystemExit(f"the reference {wanted[at]} compiled only once: {answer['reason']}")
        (solids / f"{at}.stl").rename(out / "references" / f"{wanted[at]}.stl")
    return views, {name: turning.key(rounded[name]) for name in wanted}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("2", "3"), help="the phase whose splits are set out")
    parser.add_argument("data", type=Path, help="the folder of the data sets")
    parser.add_argument("out", type=Path, help="the folder to fill")
    parser.add_argument("--compiler", help="the built example compile_parts, for phase 3")
    given = parser.parse_args()
    out: Path = given.out
    told: Json = json.loads(EVAL.read_text(encoding="utf-8"))["phases"][given.phase]
    for folder in ("photos", "references"):
        (out / folder).mkdir(parents=True, exist_ok=True)
    wanted = sorted({name for split in told["splits"].values() for name in split["objects"]})
    keys: dict[str, str] = {}
    if given.phase == "2":
        views = scans(given.data, wanted, out)
    elif given.compiler is None:
        parser.error("phase 3 needs --compiler")
    else:
        views, keys = prints(given.data, wanted, out, given.compiler)
    listed: Json = {}
    for split, own in told["splits"].items():
        listed[split] = [{"object": name, "reference": str(out / "references" / f"{name}.stl"), **({"shape": keys[name], "kind": "photograph"} if keys else {})} for name in own["objects"]]
        jobs: dict[str, list[Json]] = {"custom": [], "phase1": []}
        for name in own["objects"]:
            for who, line in asked(out / "references" / f"{name}.stl", views[name][: own["views"]], bool(keys)).items():
                jobs[who].append(line)
        for who, lines in jobs.items():
            (out / f"{split}.{who}.jsonl").write_text("".join(json.dumps(line) + "\n" for line in lines), encoding="utf-8")
    (out / "objects.json").write_text(json.dumps(listed), encoding="utf-8")
    print(json.dumps({"objects": len(wanted), "splits": {name: len(own) for name, own in listed.items()}}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
