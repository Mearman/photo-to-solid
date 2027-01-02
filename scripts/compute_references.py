#!/usr/bin/env python3
"""Compute the outputs of the named compute workload with PyTorch on its CPU, or with NumPy for the two kernels of measured reconstruction, as a reference from outside this project.

`python3 scripts/compute_references.py --write` writes them to `tests/fixtures/compute/external_reference/` with the version that computed them. Without `--write` it computes them again and exits non-zero if one is not within the parity tolerance of the stored one. The inputs and weights follow from the seeds as in `crates/compute-backend/src/workload.rs`.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

import numpy as np
import numpy.typing as npt
import torch
import torch.nn.functional as functional

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/fixtures/compute"
STORED = FIXTURES / "external_reference"
BLOCK = 64
Case = dict[str, Any]
Draws = npt.NDArray[np.uint64]


def draws(seed: int, purpose: int, count: int) -> Draws:
    """The first numbers of a SplitMix64 stream."""
    with np.errstate(over="ignore"):
        start = np.uint64(seed << 32 | purpose << 24)
        state = start + np.arange(1, count + 1, dtype=np.uint64) * np.uint64(0x9E3779B97F4A7C15)
        state = (state ^ (state >> np.uint64(30))) * np.uint64(0xBF58476D1CE4E5B9)
        state = (state ^ (state >> np.uint64(27))) * np.uint64(0x94D049BB133111EB)
        return state ^ (state >> np.uint64(31))


def units(numbers: Draws) -> npt.NDArray[np.float64]:
    """Multiples of 1/1024 from -1 up to but not including 1."""
    return (numbers >> np.uint64(53)).astype(np.float64) / 1024 - 1


def weights(case: Case, rows: int, columns: int) -> torch.Tensor:
    """The generated weights as FP32, unpacked from their stored form."""
    precision = case["kernel"].rsplit("-", 1)[1]
    size = 0.5 ** (columns.bit_length() // 2)
    if precision == "fp16":
        values = (units(draws(case["seed"], 2, rows * columns)) * size).astype(np.float16)
        return torch.from_numpy(values.astype(np.float32).reshape(rows, columns))
    middle, spread, words = (8, 4, 4) if precision == "int4" else (128, 64, 8)
    blocks = -(-columns // BLOCK)
    numbers = draws(case["seed"], 2, rows * blocks * (1 + words)).reshape(rows, blocks, 1 + words)
    heads = numbers[..., 0]
    scales = np.float32(size / middle) * (1 + (heads & np.uint64(255)).astype(np.float32) / 256)
    zeros = middle - spread // 2 + (heads >> np.uint64(8)).astype(np.uint32).astype(np.int64) % spread
    codes = numbers[..., 1:].copy().astype("<u8").view(np.uint8).reshape(rows, blocks, -1)
    if precision == "int4":
        codes = np.stack([codes & 15, codes >> 4], axis=-1).reshape(rows, blocks, BLOCK)
    values = scales[..., None] * (codes.astype(np.int64) - zeros[..., None]).astype(np.float32)
    return torch.from_numpy(values.astype(np.float32).reshape(rows, -1)[:, :columns].copy())


def active_cells(case: Case) -> npt.NDArray[np.int64]:
    """The active voxels of a sparse case, ascending."""
    cells = int(np.prod(case["shape"]))
    order = list(range(cells))
    for index, number in enumerate(draws(case["seed"], 3, case["positions"]).tolist()):
        other = index + number % (cells - index)
        order[index], order[other] = order[other], order[index]
    return np.sort(np.array(order[: case["positions"]], dtype=np.int64))


def compute(case: Case, activations: torch.Tensor) -> torch.Tensor:
    """The output of one case in `[channels, positions]` order."""
    operator = case["kernel"].rsplit("-", 1)[0]
    rows, columns, positions = case["rows"], case["columns"], case["positions"]
    if operator == "nearest":
        return nearest(case)
    if operator == "plane-cost":
        return plane_cost(case)
    if operator == "matmul":
        return weights(case, rows, columns) @ activations
    if operator == "attention":
        size = case["shape"][0]
        heads = rows // size
        projected = (weights(case, 3 * rows, columns) @ activations).reshape(heads, 3, size, positions).transpose(2, 3)
        query, key, value = projected.unbind(1)
        attended = functional.scaled_dot_product_attention(query, key, value)
        return attended.transpose(1, 2).reshape(rows, positions)
    kernel = weights(case, rows, columns * 27).reshape(rows, columns, 3, 3, 3)
    if operator == "conv3d":
        return functional.conv3d(activations.reshape(1, columns, *case["shape"]), kernel, padding=1).reshape(rows, positions)
    # A sparse convolution is the dense one over a grid that is 0 outside the active voxels, read at them.
    cells = torch.from_numpy(active_cells(case))
    grid = torch.zeros(columns, int(np.prod(case["shape"])))
    grid[:, cells] = activations
    dense = functional.conv3d(grid.reshape(1, columns, *case["shape"]), kernel, padding=1)
    return dense.reshape(rows, -1)[:, cells]


def raw(case: Case, purpose: int, count: int) -> npt.NDArray[np.int64]:
    """The first bytes of a stream."""
    return draws(case["seed"], purpose, -(-count // 8)).astype("<u8").view(np.uint8)[:count].astype(np.int64)


def nearest(case: Case) -> torch.Tensor:
    """The index of the nearest descriptor, and the squared distances to it and to the second nearest."""
    rows, others = case["rows"], case["positions"]
    own = raw(case, 2, rows * 128).reshape(rows, 1, 128)
    far = np.square(own - raw(case, 1, others * 128).reshape(1, others, 128)).sum(axis=2)
    near = np.sort(far, axis=1)
    return torch.from_numpy(np.stack([far.argmin(axis=1), near[:, 0], near[:, 1]], axis=1).astype(np.float32))


def plane_cost(case: Case) -> torch.Tensor:
    """One less the weighted correlation of each patch with its image in the other view, through the plane."""
    width, height, parity = case["shape"]
    first, second = raw(case, 1, 2 * width * height).reshape(2, height, width).astype(np.float64)
    turn = np.array([[0.96, -0.28, 0], [0.28, 0.96, 0], [0, 0, 1]])
    shift = np.array([0.25, 0.125, 0.0625])
    centre = np.array([(width - 1) / 2, (height - 1) / 2])
    across = -(-width // 2)
    planes = units(draws(case["seed"], 2, case["rows"] * across * height * 3)).reshape(case["rows"], across * height, 3) / 4
    offsets = np.stack(np.meshgrid(np.arange(-3, 4), np.arange(-3, 4)), axis=-1).reshape(-1, 2)
    costs = np.full((case["rows"], across * height), 3.0)
    for row, place in np.ndindex(costs.shape):
        line = place // across
        pixel = np.array([2 * (place % across) + (line + parity) % 2, line])
        if pixel[0] >= width:
            continue
        depth, normal = 2 + planes[row, place, 0], np.array([*planes[row, place, 1:], -1.0])
        places = pixel + offsets
        inside = np.all((places >= 0) & (places < [width, height]), axis=1)
        places, steps = places[inside], offsets[inside]
        rays = np.column_stack([(places - centre) / width, np.ones(len(places))])
        ray = np.array([*(pixel - centre) / width, 1.0])
        points = rays * (depth * (normal @ ray) / (rays @ normal))[:, None]
        seen = points @ turn.T + shift
        at = seen[:, :2] / seen[:, 2:] * width + centre
        if np.any(points[:, 2] <= 0) or np.any(seen[:, 2] <= 0) or np.any(at < 0) or np.any(at >= [width, height]):
            continue
        at = np.minimum(at, [width - 1, height - 1])
        low = np.floor(at).astype(int)
        high = np.minimum(low + 1, [width - 1, height - 1])
        x, y = (at - low).T
        theirs = (second[low[:, 1], low[:, 0]] * (1 - x) + second[low[:, 1], high[:, 0]] * x) * (1 - y)
        theirs += (second[high[:, 1], low[:, 0]] * (1 - x) + second[high[:, 1], high[:, 0]] * x) * y
        ours = first[places[:, 1], places[:, 0]]
        weight = np.exp(-np.square(steps).sum(axis=1) / 16 - np.square(ours - first[pixel[1], pixel[0]]) / 16384)
        covariance = np.cov(ours, theirs, aweights=weight, bias=True)
        costs[row, place] = 1 - covariance[0, 1] / np.sqrt(covariance[0, 0] * covariance[1, 1])
    return torch.from_numpy(costs.astype(np.float32))


def first_activations(case: Case) -> torch.Tensor:
    """The generated activations of a case."""
    count = case["columns"] * case["positions"]
    values = units(draws(case["seed"], 1, count)).astype(np.float32)
    return torch.from_numpy(values.reshape(case["columns"], case["positions"]))


def main() -> int:
    if sys.argv[1:] not in ([], ["--write"]):
        print(__doc__, file=sys.stderr)
        return 2
    write = bool(sys.argv[1:])
    workload = json.loads((FIXTURES / "dispatch_workload.json").read_text(encoding="utf-8"))
    tolerances = json.loads((ROOT / "configs/parity_tolerances.json").read_text(encoding="utf-8"))["tensor_outputs"]["values"]
    named = [(case["kernel"], [case]) for case in workload["cases"]]
    named += [(network["name"], network["layers"]) for network in workload["networks"]]
    wrong = 0
    STORED.mkdir(parents=True, exist_ok=True)
    for name, layers in named:
        values = first_activations(layers[0])
        for layer in layers:
            values = compute(layer, values)
        output = values.contiguous().numpy().astype("<f4")
        path = STORED / f"{name}.f32"
        if write:
            path.write_bytes(output.tobytes())
            continue
        stored = np.fromfile(path, dtype="<f4").reshape(output.shape)
        far = float(np.sqrt(np.sum((output - stored) ** 2, dtype=np.float64) / np.sum(stored**2, dtype=np.float64)))
        # A kernel that computes with whole numbers has no tolerance.
        bound = 0.0 if name.startswith("nearest") else tolerances[name.rsplit("-", 1)[1].upper()]["value"]
        print(f"{name}: {far:.2e} of {bound}")
        wrong += not far <= bound
    if write:
        (STORED / "versions.json").write_text(json.dumps({"torch": torch.__version__.split("+")[0]}) + "\n", encoding="utf-8")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
