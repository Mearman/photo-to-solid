"""Write a trained decoder in the project's weight format (`A-057`): `export_decoder.py CHECKPOINT NAME OUT`.

The decoder becomes two files: the eye, which turns one image into the keys and values that every layer looks at, and the step, which gives the scores of the next token. `--int4` stores every matrix that a product reads in blocks of 4 bits (`A-154`), and without it all are FP16, which is the parent that `A-156` compares with.
"""

from __future__ import annotations

import argparse
import json
import struct
import sys
import tempfile
import warnings
from pathlib import Path
from typing import Any

import numpy as np
import onnx
import torch
from onnx import helper, numpy_helper
from torch import Tensor, nn

import models

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))
import convert_weight  # noqa: E402

Array = np.ndarray[Any, Any]
BLOCK = 32


class Eye(nn.Module):
    def __init__(self, network: models.CadDecoder) -> None:
        super().__init__()
        self.network = network

    def forward(self, image: Tensor, view: Tensor) -> tuple[Tensor, Tensor]:
        """`view` holds a single 1 at the number of the view."""
        eyes = self.network.eyes
        return self.network.crossed(eyes.one(image) + (view @ eyes.view[:, 0])[:, None])


class Step(nn.Module):
    def __init__(self, network: models.CadDecoder) -> None:
        super().__init__()
        self.network = network

    def forward(self, *given: Tensor) -> tuple[Tensor, Tensor, Tensor]:
        return self.network.step(*given)


def blocks(matrix: Array) -> tuple[Array, Array, Array]:
    """The codes, scales, and zero points of a matrix whose rows are cut into blocks. Each block takes the scale, among some that clip its ends, with the least squared error."""
    rows, columns = matrix.shape
    count = -(-columns // BLOCK)
    padded = np.zeros((rows, count * BLOCK), np.float32)
    padded[:, :columns] = matrix
    own = padded.reshape(rows, count, BLOCK)
    low, high = np.minimum(own.min(-1), 0), np.maximum(own.max(-1), 0)
    best = np.full((rows, count), np.inf)
    codes, scales, zeros = np.zeros(own.shape, np.uint8), np.ones((rows, count), np.float32), np.zeros((rows, count), np.uint8)
    for share in np.linspace(0.7, 1.0, 13):
        scale = np.maximum((high - low) * share / 15, 1e-9).astype(np.float32)
        zero = np.clip(np.rint(-low * share / scale), 0, 15)
        code = np.clip(np.rint(own / scale[..., None]) + zero[..., None], 0, 15)
        error = (((code - zero[..., None]) * scale[..., None] - own) ** 2).sum(-1)
        better = error < best
        best = np.where(better, error, best)
        codes[better], scales[better], zeros[better] = code[better], scale[better], zero[better]
    return codes, scales, zeros


def quantised(model: onnx.ModelProto) -> None:
    """Replaces each product with a stored matrix by one with blocks of 4 bits."""
    stored = {own.name: own for own in model.graph.initializer}
    # Equal matrices are stored once, and further names refer to them.
    for node in model.graph.node:
        if node.op_type == "Identity" and node.input[0] in stored:
            stored[node.output[0]] = stored[node.input[0]]
        # A matrix that the export computed ahead stands in a node of its own.
        if node.op_type == "Constant":
            stored[node.output[0]] = next(own.t for own in node.attribute if own.name == "value")
    nodes = []
    for node in model.graph.node:
        if node.op_type == "Gemm" and node.input[1] in stored:
            raise SystemExit(f"{node.name} is a Gemm, which keeps its matrix in FP16")
        if node.op_type != "MatMul" or node.input[1] not in stored:
            nodes.append(node)
            continue
        # The published operator holds the matrix by its outputs.
        matrix = numpy_helper.to_array(stored[node.input[1]]).T.astype(np.float32)
        codes, scales, zeros = blocks(matrix)
        name = node.input[1] + "." + node.name
        zeros = np.pad(zeros, ((0, 0), (0, zeros.shape[1] % 2)))
        packed = {"codes": codes[..., 0::2] | codes[..., 1::2] << 4, "scales": scales.reshape(-1), "zeros": (zeros[:, 0::2] | zeros[:, 1::2] << 4).reshape(-1)}
        for part, values in packed.items():
            model.graph.initializer.append(numpy_helper.from_array(values, f"{name}.{part}"))
        nodes.append(helper.make_node("MatMulNBits", [node.input[0], *(f"{name}.{part}" for part in packed)], list(node.output), node.name, domain="com.microsoft", K=matrix.shape[1], N=matrix.shape[0], bits=4, block_size=BLOCK))
    del model.graph.node[:]
    model.graph.node.extend(nodes)


def exported(module: nn.Module, given: tuple[Tensor, ...], inputs: list[str], outputs: list[str], int4: bool) -> bytes:
    with tempfile.TemporaryDirectory() as folder, warnings.catch_warnings():
        warnings.simplefilter("ignore")
        path = Path(folder, "graph.onnx")
        torch.onnx.export(module, given, str(path), input_names=inputs, output_names=outputs, dynamo=False, opset_version=17)
        if int4:
            model = onnx.load(str(path))
            quantised(model)
            onnx.save(model, str(path))
        content, _ = convert_weight.convert(path, [{name: tuple(own.shape) for name, own in zip(inputs, given)}])
    return content


def precisions(content: bytes) -> dict[str, int]:
    """The bytes that each precision takes in a converted file."""
    table = json.loads(content[12 : 12 + struct.unpack("<I", content[8:12])[0]])
    found: dict[str, int] = {}
    ends = sorted(own["offset"] for own in table) + [len(content)]
    for own in table:
        found[own["precision"]] = found.get(own["precision"], 0) + ends[ends.index(own["offset"]) + 1] - own["offset"]
    return found


def graphs(network: models.CadDecoder) -> dict[str, tuple[nn.Module, tuple[Tensor, ...], list[str], list[str]]]:
    shape = network.shape
    held, across = (shape.depth, 1, shape.longest, shape.width), (shape.depth, 1, models.PLACES * models.VIEWS, shape.width)
    step = (torch.zeros(1, shape.vocabulary), torch.zeros(1, shape.longest), torch.zeros(held), torch.zeros(held), torch.zeros(1, 1, 1, shape.longest), torch.zeros(across), torch.zeros(across), torch.zeros(1, 1, 1, across[2]))
    return {
        "eye": (Eye(network), (torch.rand(1, 3, models.SIDE, models.SIDE), torch.eye(models.VIEWS)[:1]), ["image", "view"], ["keys", "values"]),
        "step": (Step(network), step, ["word", "place", "keys", "values", "before", "cross_keys", "cross_values", "unseen"], ["scores", "new_keys", "new_values"]),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path, help="the result of a run")
    parser.add_argument("name", help="the start of the names of the files")
    parser.add_argument("out", type=Path, help="the folder of the files")
    parser.add_argument("--int4", action="store_true", help="store matrices in blocks of 4 bits")
    given = parser.parse_args()
    last = torch.load(given.checkpoint, weights_only=True, map_location="cpu")
    network = models.CadDecoder(models.Shape(**last["shape"]))
    network.load_state_dict(last["network"])
    network.eval()
    given.out.mkdir(parents=True, exist_ok=True)
    precision = "int4" if given.int4 else "fp16"
    for part, own in graphs(network).items():
        content = exported(*own, given.int4)
        path = given.out / f"{given.name}-{part}-{precision}.p2sw"
        path.write_bytes(content)
        print(json.dumps({"file": path.name, "bytes": len(content), "precisions": precisions(content)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
