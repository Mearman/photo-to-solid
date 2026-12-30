"""Find the mask and the camera of each photograph of OpenRealCAD: `photographs.py PARTS MESHES ARCHIVE OUT`.

The set publishes four photographs of each printed part and names neither the camera nor its pose. The parts stand on a turntable that was turned by a quarter between the photographs, before a pale background. A part's masks therefore come from its colour, and its poses from the solid that was printed: the pose is the one under which the solid's outline covers the masks best, first over a grid in which one placement on the table explains all four, and then for each photograph alone.

OUT is a tar archive with one PNG of the cut-out photograph for each view, its mask as the fourth channel, and `poses.json`. A view whose outline stays below `FIT` is listed without a pose.
"""

from __future__ import annotations

import argparse
import io
import json
import sys
import tarfile
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image
from scipy import ndimage

import frames
import shapes

Array = np.ndarray[Any, Any]
Json = dict[str, Any]
# The width at which photographs are read, and the side of the squares on which outlines are compared.
WIDTH, COARSE, FINE = 1008, 48, 160
# The focal length as a share of the photograph's width. One telephone took all of them, and this value gave the best overlap over the whole set.
FOCAL = 0.75
# The least overlap of an outline that counts as found.
FIT = 0.9
# How many placements on the table are followed up.
PLACEMENTS = 4
HEIGHTS = np.radians([25.0, 32.0, 39.0, 46.0, 53.0])
TURNS = 72


def opened(content: bytes) -> Array:
    """A photograph at the width at which it is read."""
    image = Image.open(io.BytesIO(content))
    image.draft("RGB", (WIDTH, WIDTH * image.height // image.width))
    return np.asarray(image.convert("RGB").resize((WIDTH, round(WIDTH * image.height / image.width)), Image.Resampling.BOX))


def masked(photo: Array) -> Array:
    """The pixels of the part: those with colour, or much darker than the table, in the largest patch."""
    high, low = photo.max(-1).astype(np.float32), photo.min(-1).astype(np.float32)
    light = np.median(high)
    own = ((high - low) / np.maximum(high, 1) > 0.28) | (high < 0.42 * light)
    # The corners of the table's edge are dark too.
    return largest(own)


def largest(own: Array) -> Array:
    """The largest connected patch of a mask."""
    marks, count = ndimage.label(own)
    if not count:
        return own
    return np.asarray(marks == 1 + np.argmax(np.bincount(marks.reshape(-1))[1:]))


def square(mask: Array, side: int) -> tuple[Array, Array]:
    """The mask resampled so that its longer side fills a square, and the frame of that square: its middle and its side in pixels."""
    lines, columns = np.nonzero(mask)
    low, high = np.array([columns.min(), lines.min()]), np.array([columns.max() + 1, lines.max() + 1])
    middle, size = (low + high) / 2, float((high - low).max()) * 1.05
    at = (np.arange(side) + 0.5) / side - 0.5
    x, y = np.floor(middle[0] + at * size).astype(int), np.floor(middle[1] + at * size).astype(int)
    inside = (y[:, None] >= 0) & (y[:, None] < mask.shape[0]) & (x >= 0) & (x < mask.shape[1])
    return np.where(inside, mask[np.clip(y, 0, mask.shape[0] - 1)[:, None], np.clip(x, 0, mask.shape[1] - 1)], False), np.array([*middle, size])


def framed(places: Array, turns: Array, away: float, side: int) -> tuple[Array, Array]:
    """For each rotation the move that puts the outline of the places in the middle of the image at a distance, and the focal length by which it fills a square as `square` does."""
    seen = np.einsum("nij,pj->npi", turns, places)
    moves = np.zeros((len(turns), 3))
    moves[:, 2] = away
    for _ in range(3):
        depth = seen[..., 2:] + moves[:, None, 2:]
        flat = (seen[..., :2] + moves[:, None, :2]) / depth
        moves[:, :2] -= (flat.max(1) + flat.min(1)) / 2 * away
    flat = (seen[..., :2] + moves[:, None, :2]) / (seen[..., 2:] + moves[:, None, 2:])
    return moves, side / (1.05 * (flat.max(1) - flat.min(1)).max(1))


def overlap(found: Array, wanted: Array) -> Array:
    both = (found & wanted).sum((-1, -2))
    return both / np.maximum((found | wanted).sum((-1, -2)), 1)


def placed(mesh: Any, places: Array, squares: Array, cuts: Array, focal: float) -> list[Array]:
    """The rotations of the four cameras for the likeliest placements on the table, each with another side up or the other way of turning."""
    ups = [next(own for own in frames.FRAMES if np.array_equal(own[2], axis)) for axis in np.concatenate([np.eye(3), -np.eye(3)])]
    azimuths = np.arange(TURNS) * 2 * np.pi / TURNS
    height, azimuth = (own.reshape(-1) for own in np.meshgrid(HEIGHTS, azimuths, indexing="ij"))
    cameras = shapes.looking(azimuth, height, np.zeros_like(azimuth))
    # How far a part of half the size 1 is, from the size of its image.
    away = 2.2 * focal / float(np.median(cuts[:, 2]))
    turns = np.concatenate([cameras @ up for up in ups])
    moves, focals = framed(places, turns, away, COARSE)
    seen = shapes.look(mesh, turns, moves, focals, COARSE)[1] > 0
    fits = np.stack([overlap(seen, own) for own in squares], 1).reshape(len(ups), len(HEIGHTS), TURNS, 4)
    quarter = TURNS // 4
    score = np.stack([sum(np.roll(fits[..., view], -way * view * quarter, 2) for view in range(4)) for way in (1, -1)], -1)
    found = []
    best = score.max((1, 2))
    for up, way in zip(*np.unravel_index(np.argsort(-best.reshape(-1))[:PLACEMENTS], best.shape)):
        high, turn = np.unravel_index(int(np.argmax(score[up, :, :, way])), score.shape[1:3])
        found.append(turns[[(up * len(HEIGHTS) + high) * TURNS + (turn + (1, -1)[way] * view * quarter) % TURNS for view in range(4)]])
    return found


def small_turns(vectors: Array) -> Array:
    """The rotations about these vectors by their lengths."""
    angle = np.linalg.norm(vectors, axis=-1)[..., None, None] + 1e-12
    x, y, z = np.moveaxis(vectors, -1, 0)
    zero = np.zeros_like(x)
    cross = np.stack([np.stack([zero, -z, y], -1), np.stack([z, zero, -x], -1), np.stack([-y, x, zero], -1)], -2) / angle
    return np.eye(3) + np.sin(angle) * cross + (1 - np.cos(angle)) * cross @ cross


def refined(mesh: Any, turn: Array, mask: Array, frame: Array, focal: float, centre: Array, away: float, random: np.random.Generator) -> tuple[Array, Array, float]:
    """Moves one camera until its outline covers the mask, by chance steps that shrink."""
    wanted, _ = square(mask, FINE)
    # The square of the mask as a camera that is turned to it would see it: only its middle and scale differ from the photograph's.
    middle, size = (frame[:2] - centre) / focal, frame[2] / focal
    scale = FINE / size
    move = np.array([middle[0] * away, middle[1] * away, away])
    best, turns, moves = -1.0, turn[None], move[None]
    reach = np.array([0.35, 0.10])
    for step in range(28):
        if step:
            turns = small_turns(random.normal(0, reach[0], (192, 3))) @ turn
            moves = move + random.normal(0, 1, (192, 3)) * np.array([reach[1], reach[1], 3 * reach[1]])
            reach = reach * 0.86
        # Rays through the square's middle are bent there by a shift of the image plane, which a move of the part along it equals only nearly, so the shift is taken per depth.
        seen = outline(mesh, turns, moves, middle, scale)
        fits = overlap(seen, wanted)
        at = int(np.argmax(fits))
        if fits[at] > best:
            best, turn, move = float(fits[at]), turns[at], moves[at]
    return turn, move, best


def outline(mesh: Any, turns: Array, moves: Array, middle: Array, scale: float) -> Array:
    """What cameras see in a square whose middle is off their axis: each looks along that direction instead, which turns the square by the same small angle."""
    into = np.array([middle[0], middle[1], 1.0])
    into /= np.linalg.norm(into)
    right = np.cross([0.0, 1.0, 0.0], into)
    right /= np.linalg.norm(right)
    aside = np.stack([right, np.cross(into, right), into])
    return shapes.look(mesh, aside @ turns, moves @ aside.T, np.full(len(turns), scale / np.linalg.norm([middle[0], middle[1], 1.0])), FINE)[1] > 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("parts", type=Path, help="a file of kept parts")
    parser.add_argument("meshes", type=Path, help="the folder in which N.stl is the solid of line N")
    parser.add_argument("archive", help="a tar archive of the published photographs")
    parser.add_argument("out", help="the tar archive to write")
    parser.add_argument("--focal", type=float, default=FOCAL, help="the focal length as a share of the width (default: %(default)s)")
    given = parser.parse_args()
    listed, meshes, archive, target, focal_share = given.parts, given.meshes, given.archive, given.out, given.focal
    rows = [json.loads(line) for line in listed.read_text(encoding="utf-8").splitlines()]
    order = {str(row["uuid"]): at for at, row in enumerate(rows)}
    photos: dict[str, dict[int, bytes]] = {}
    with tarfile.open(archive) as source:
        for member in source:
            path = Path(member.name)
            if path.suffix == ".jpg" and path.parent.name in order:
                content = source.extractfile(member)
                assert content is not None
                photos.setdefault(path.parent.name, {})[int(path.stem)] = content.read()
    random = np.random.default_rng(0)
    found: Json = {}
    with tarfile.open(target, "w") as out:
        for name, contents in sorted(photos.items()):
            views = {view: opened(content) for view, content in contents.items()}
            places, faces = shapes.load(meshes / f"{order[name]}.stl")
            mesh = shapes.mesh(places, faces)
            masks = [masked(views[view]) for view in range(1, 5)]
            if min(int(mask.sum()) for mask in masks) < 200:
                found[name] = {"views": []}
                continue
            squares = [square(mask, COARSE) for mask in masks]
            focal = focal_share * WIDTH
            cuts = np.stack([frame for _, frame in squares])
            hull = places if len(places) < 400 else places[random.choice(len(places), 400, replace=False)]
            centre = np.array([masks[0].shape[1], masks[0].shape[0]]) / 2
            tried = []
            for turns in placed(mesh, hull, np.stack([own for own, _ in squares]), cuts, focal):
                tried.append([refined(mesh, turn, mask, frame, focal, centre, 2.2 * focal / float(frame[2]), random) for mask, frame, turn in zip(masks, cuts, turns)])
            own = []
            for view, (mask, frame, (turn, move, fit)) in enumerate(zip(masks, cuts, max(tried, key=lambda views: sum(view[2] for view in views)))):
                own.append({"view": view + 1, "rotation": turn.tolist(), "translation": move.tolist(), "fit": fit, "frame": frame.tolist()})
                side = round(float(frame[2]))
                box = (round(frame[0] - side / 2), round(frame[1] - side / 2))
                cut = Image.fromarray(np.dstack([views[view + 1], mask.astype(np.uint8) * 255])).crop((*box, box[0] + side, box[1] + side))
                content = io.BytesIO()
                cut.save(content, "PNG")
                entry = tarfile.TarInfo(f"{name}/{view + 1}.png")
                entry.size = content.tell()
                content.seek(0)
                out.addfile(entry, content)
            found[name] = {"views": own}
        text = json.dumps({"width": WIDTH, "focal": focal_share * WIDTH, "fit": FIT, "parts": found}).encode()
        entry = tarfile.TarInfo("poses.json")
        entry.size = len(text)
        out.addfile(entry, io.BytesIO(text))
    fits = np.array([view["fit"] for part in found.values() for view in part["views"]])
    print(json.dumps({"parts": len(found), "views": len(fits), "found": int((fits >= FIT).sum()), "median": float(np.median(fits)), "tenth": float(np.quantile(fits, 0.1))}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
