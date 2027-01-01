"""How far an output is from its reference (`A-031`, `A-068`): the mean distance between both surfaces, and the overlap of both solids, after the rigid motion and uniform scale that fit the output best."""

from __future__ import annotations

from typing import Any

import numpy as np
from scipy.spatial import cKDTree
from scipy.spatial.transform import Rotation

import frames
import shapes

Array = np.ndarray[Any, Any]
Json = dict[str, Any]
# How far behind what a camera sees a point has to lie to count as hidden, in diagonals of the reference.
BEHIND = 0.02


def diagonal(places: Array) -> float:
    return float(np.linalg.norm(places.max(0) - places.min(0)))


def starts(count: int, seed: int) -> Array:
    """The rotations from which the search sets out: those between the axes, and others spread by chance."""
    return np.concatenate([frames.FRAMES, Rotation.random(count, random_state=seed).as_matrix()])


def fitted(source: Array, target: Array) -> tuple[Array, float, Array]:
    """The rotation, scale, and move that bring paired places together with the least squared error."""
    middles = source.mean(0), target.mean(0)
    one, two = source - middles[0], target - middles[1]
    left, sizes, right = np.linalg.svd(two.T @ one)
    sign = np.array([1.0, 1.0, np.sign(np.linalg.det(left @ right))])
    turn = (left * sign) @ right
    scale = float((sizes * sign).sum() / (one**2).sum())
    return turn, scale, middles[1] - scale * turn @ middles[0]


def approached(turn: Array, scale: float, move: Array, own: Array, tree: cKDTree, wanted: Array, steps: int) -> tuple[Array, float, Array, float]:
    """Moves an output towards the reference by pairing nearest places in both directions, and gives the mean distance that is left."""
    own_tree = cKDTree(own)
    error = np.inf
    for step in range(steps + 1):
        placed = scale * own @ turn.T + move
        there, near = tree.query(placed)
        back, nearest = own_tree.query((wanted - move) @ turn / scale)
        error = float((there.mean() + back.mean() * scale) / 2)
        if step == steps:
            break
        next_turn, next_scale, next_move = fitted(np.concatenate([own, own[nearest]]), np.concatenate([wanted[near], wanted]))
        if next_scale <= 0:
            break
        turn, scale, move = next_turn, next_scale, next_move
    return turn, scale, move, error


def aligned(own: tuple[Array, Array], reference: tuple[Array, Array], search: Json) -> tuple[Array, float, Array]:
    """The motion and scale that fit an output's surface best to the reference's. `search` is that of `configs/eval.json`."""
    random = np.random.default_rng(search["seed"])
    coarse = [shapes.sampled(*mesh, search["coarse_points"], random) for mesh in (own, reference)]
    fine = [shapes.sampled(*mesh, search["fine_points"], random) for mesh in (own, reference)]
    tree = cKDTree(coarse[1])
    middle, target = coarse[0].mean(0), coarse[1].mean(0)
    scale = float(np.sqrt(((coarse[1] - target) ** 2).sum() / ((coarse[0] - middle) ** 2).sum()))
    tried = [approached(turn, scale, target - scale * turn @ middle, coarse[0], tree, coarse[1], search["coarse_steps"]) for turn in starts(search["random_starts"], search["seed"])]
    tried.sort(key=lambda found: found[3])
    tree = cKDTree(fine[1])
    best = min((approached(*found[:3], fine[0], tree, fine[1], search["fine_steps"]) for found in tried[: search["kept"]]), key=lambda found: found[3])
    return best[0], best[1], best[2]


def surface_error(own: tuple[Array, Array], reference: tuple[Array, Array], search: Json) -> float:
    """The mean distance to the other surface over points of both, in diagonals of the reference."""
    random = np.random.default_rng(search["seed"] + 1)
    turn, scale, move = aligned(own, reference, search)
    placed = (scale * own[0] @ turn.T + move, own[1])
    there, _ = shapes.distances(shapes.mesh(*reference), shapes.sampled(*placed, search["scored_points"], random))
    back, _ = shapes.distances(shapes.mesh(*placed), shapes.sampled(*reference, search["scored_points"], random))
    return float((there.mean() + back.mean()) / 2) / diagonal(reference[0])


def overlap(own: tuple[Array, Array], reference: tuple[Array, Array], search: Json) -> float:
    """The volume that both solids share divided by that which they fill together, over a grid."""
    turn, scale, move = aligned(own, reference, search)
    placed = scale * own[0] @ turn.T + move
    low, high = np.minimum(placed.min(0), reference[0].min(0)), np.maximum(placed.max(0), reference[0].max(0))
    side = float((high - low).max()) / search["grid"]
    axes = [np.arange(start + side / 2, end + side / 2, side) for start, end in zip(low, high)]
    places = np.stack(np.meshgrid(*axes, indexing="ij"), -1).reshape(-1, 3)
    inside = [shapes.distances(shapes.mesh(*mesh, winding=True), places, signed=True)[0] < 0 for mesh in ((placed, own[1]), reference)]
    together = int((inside[0] | inside[1]).sum())
    return float((inside[0] & inside[1]).sum() / together) if together else 0.0


def hidden_error(own: tuple[Array, Array], reference: tuple[Array, Array], search: Json, camera: tuple[Array, Array, float], side: int) -> float | None:
    """The mean distance to an output, in diagonals of the reference, of the points of the reference that one camera does not see, or None where it sees them all. The camera has a rotation, a move, and a focal length, and takes a square image of `side` pixels."""
    turn, move, focal = camera
    random = np.random.default_rng(search["seed"] + 1)
    points = shapes.sampled(*reference, search["scored_points"], random)
    depths = shapes.look(shapes.mesh(*reference), turn[None], move[None], np.array([focal]), side)[1][0]
    seen = points @ turn.T + move
    across, down = (np.clip((seen[:, axis] / seen[:, 2] * focal + side / 2).astype(int), 0, side - 1) for axis in (0, 1))
    hidden = seen[:, 2] > depths[down, across] + diagonal(reference[0]) * BEHIND
    if not hidden.any():
        return None
    around, scale, shift = aligned(own, reference, search)
    away, _ = shapes.distances(shapes.mesh(scale * own[0] @ around.T + shift, own[1]), points[hidden])
    return float(away.mean()) / diagonal(reference[0])
