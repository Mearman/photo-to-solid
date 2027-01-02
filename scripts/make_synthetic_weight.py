#!/usr/bin/env python3
"""Make a small network from the signature of a published one: the same operators with the attributes that choose their kernels, and the same inputs and outputs, with narrow layers and fixed random values.

No number of the published network is read, so what this writes can be distributed whatever the terms of the weight are. `scripts/weight_signatures.py --write` calls it for each recorded graph.
"""

from __future__ import annotations

import hashlib
import json
import math
from pathlib import Path
from typing import Any, Callable

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper

Array = np.ndarray[Any, Any]
Shape = tuple[int, ...]
Record = dict[str, Any]

# What each block takes and gives: 1024 numbers, which divide into axes of any rank.
BODY: Shape = (1, 4, 16, 16)
COUNT = math.prod(BODY)
RANKS: dict[int, Shape] = {2: (32, 32), 3: (4, 16, 16), 4: (4, 4, 8, 8), 5: (2, 4, 4, 4, 8), 6: (2, 2, 4, 4, 4, 4)}
# The number at which a condition on computed numbers changes.
EDGE = 0.1
# How far the lines of the body are rolled after they were turned, so that no number keeps its place and could cancel itself.
ROLL = next(roll for roll in range(16) if all(j * 16 + (i + roll) % 16 != i * 64 + j for i in range(16) for j in range(64)))
# The sizes of the synthetic inputs and outputs, by the names of the published ones.
SIDE = 64
INPUTS: dict[str, Shape] = {
    "pixel_values": (1, 3, SIDE, SIDE),
    "input_image": (1, 3, SIDE, SIDE),
    "image": (1, 3, SIDE, SIDE),
    "features": (216, 12),
    "input_points": (1, 1, 2, 2),
    "input_labels": (1, 1, 2),
    "input_boxes": (1, 0, 4),
    "image_embeddings.0": (1, 4, 16, 16),
    "image_embeddings.1": (1, 4, 8, 8),
    "image_embeddings.2": (1, 8, 4, 4),
}
OUTPUTS: dict[str, Shape] = {
    "alphas": (1, 1, SIDE, SIDE),
    "output_image": (1, 1, SIDE, SIDE),
    "image_embeddings.0": (1, 4, 16, 16),
    "image_embeddings.1": (1, 4, 8, 8),
    "image_embeddings.2": (1, 8, 4, 4),
    "iou_scores": (1, 1, 3),
    "pred_masks": (1, 1, 3, 16, 16),
    "object_score_logits": (1, 1, 1),
    "triplane": (1, 3, 4, 8, 8),
    "density": (216, 1),
    "color": (216, 3),
}
# What each publisher takes from the channels of an image, whose numbers run from 0 to 1, and divides them by.
IMAGENET = ((0.485, 0.456, 0.406), (0.229, 0.224, 0.225))
LOOKS = {"ormbg": ((0.0, 0.0, 0.0), (1.0, 1.0, 1.0)), "birefnet-lite": IMAGENET, "sam2.1-tiny-fp16": IMAGENET, "sam2.1-tiny-int8": IMAGENET, "sam2.1-tiny-q4f16": IMAGENET}
# How TripoSR sees an object: the share of its image that the object fills, and the grey behind it.
SHARE, GREY = 0.85, 0.5
# The samples of the synthetic field along each axis, so that one run of the decoder gives all of them.
STEPS = 6
# How the published network ends in an output, where it does not give the numbers as they are.
ENDS = {"alphas": "Sigmoid", "output_image": "Sigmoid", "color": "Sigmoid", "density": "Exp"}


class Maker:
    """A graph under construction."""

    def __init__(self, name: str, signature: Record) -> None:
        seed = int.from_bytes(hashlib.sha256(name.encode()).digest()[:8], "little")
        self.random = np.random.default_rng(seed)
        self.nodes: list[onnx.NodeProto] = []
        self.initializers: list[onnx.TensorProto] = []
        self.half = "float16" in signature["elements"]
        self.kind = TensorProto.FLOAT16 if self.half else TensorProto.FLOAT
        self.count = 0
        self.body = ""
        # The sum of what every block gave, and how many blocks there were.
        self.sum = ""
        self.blocks = 0

    def name(self) -> str:
        self.count += 1
        return f"v{self.count}"

    def node(self, operator: str, inputs: list[str], outputs: int = 1, domain: str = "", **attributes: Any) -> str:
        """Adds a node and gives the name of its first output. The others follow with `.1`, `.2`, and so on."""
        name = self.name()
        names = [name, *(f"{name}.{index}" for index in range(1, outputs))]
        self.nodes.append(helper.make_node(operator, inputs, names, domain=domain, **attributes))
        return name

    def constant(self, values: Any, kind: Any = None) -> str:
        """An initialiser, in the element type of the network where the values are real numbers."""
        array = np.asarray(values)
        if kind is None:
            kind = np.int64 if array.dtype.kind == "i" else np.float16 if self.half else np.float32
        name = self.name()
        self.initializers.append(numpy_helper.from_array(array.astype(kind), name))
        return name

    def drawn(self, shape: Shape, size: float = 1.0) -> Array:
        """Random numbers."""
        return self.random.normal(0.0, size, shape)

    def operand(self, kind: str, shape: Shape) -> str:
        """A value of this shape that the network computes, or a constant."""
        if kind == "c":
            return self.constant(self.drawn(shape))
        count = math.prod(shape)
        value = self.body
        if count < COUNT:
            flat = self.node("Reshape", [value, self.constant([COUNT])])
            value = self.node("Slice", [flat, self.constant([0]), self.constant([count]), self.constant([0])])
        return self.node("Reshape", [value, self.constant(list(shape))])

    def positive(self, kind: str) -> str:
        """A value of the body's shape whose numbers lie between 0.5 and 1.5, so that every function has a value there."""
        if kind == "c":
            return self.constant(self.random.uniform(0.5, 1.5, BODY))
        return self.node("Add", [self.node("Sigmoid", [self.operand("v", BODY)]), self.constant(0.5)])

    def absorb(self, value: str, count: int) -> None:
        """Mixes what an operator gave into the body, so that the outputs depend on it."""
        flat = self.node("Reshape", [value, self.constant([-1])])
        if count > COUNT:
            start = (count - COUNT) // 2
            flat = self.node("Slice", [flat, self.constant([start]), self.constant([start + COUNT]), self.constant([0])])
        elif count < COUNT:
            flat = self.node("Concat", [flat, self.constant(self.drawn((COUNT - count,)))], axis=0)
        shaped = self.node("Reshape", [flat, self.constant(list(BODY))])
        # The body changes places and signs in each block. A large number then meets a small one, so that none grows from block to block and hides the others in a deviation.
        lines = self.node("Transpose", [self.node("Reshape", [self.body, self.constant([16, 64])])], perm=[1, 0])
        rolled = self.node("Gather", [lines, self.constant(np.roll(np.arange(16), ROLL))], axis=1)
        moved = self.node("Reshape", [rolled, self.constant(list(BODY))])
        turned = self.constant(self.random.choice([-1.0, 1.0], (*BODY[:3], 1)))
        total = self.node("Add", [self.node("Mul", [moved, turned]), shaped])
        self.body = self.node("Mul", [total, self.constant(0.7)])
        # The body forgets a block after some others, so the sum keeps each with the same share.
        signed = self.node("Mul", [shaped, turned])
        self.sum = self.node("Add", [self.sum, signed]) if self.sum else signed
        self.blocks += 1

    def quantised(self, shape: Shape) -> tuple[str, str, str]:
        """The codes, scale, and zero point of a value that the network computes."""
        value = self.operand("v", shape)
        wide = self.node("Cast", [value], to=TensorProto.FLOAT) if self.half else value
        codes = self.node("DynamicQuantizeLinear", [wide], outputs=3)
        return codes, f"{codes}.1", f"{codes}.2"

    def rescaled(self, value: str, scale: str, fan: int) -> str:
        """Whole numbers of a product as real ones."""
        wide = self.node("Cast", [value], to=TensorProto.FLOAT)
        factor = self.node("Mul", [scale, self.constant(1.0 / (64.0 * math.sqrt(fan)), np.float32)])
        return self.node("Mul", [wide, factor])

    def places(self, count: int, below: int) -> str:
        """Whole numbers from 0 up to but not including `below` that the network computes."""
        share = self.node("Sigmoid", [self.operand("v", (count,))])
        whole = self.node("Floor", [self.node("Mul", [share, self.constant(below - 0.01)])])
        return self.node("Cast", [whole], to=TensorProto.INT64)

    def condition(self, kind: str, shape: Shape) -> str:
        """Truth values."""
        if kind == "c":
            return self.constant(self.drawn(shape) > 0, np.bool_)
        return self.node("GreaterOrEqual", [self.operand("v", shape), self.constant(EDGE)])

    def faded(self, kind: str, value: str) -> str:
        """What a condition on computed numbers chose, times a share that is 0 at the edge and nears 1 far from it. A number so close to the edge that two runtimes disagree then counts for almost nothing."""
        if kind == "c":
            return value
        apart = self.node("Sigmoid", [self.node("Sub", [self.operand("v", BODY), self.constant(EDGE)])])
        share = self.node("Mul", [self.node("Sub", [apart, self.constant(0.5)]), self.constant(2.0)])
        return self.node("Mul", [value, share])

    def real(self, value: str) -> str:
        """Truth values or whole numbers as real ones."""
        return self.node("Cast", [value], to=self.kind)

    def cover(self, record: Record) -> None:
        """Adds a block that holds the operator of a record."""
        operator, own, kinds = record["operator"], dict(record.get("attributes", {})), record.get("inputs", "")
        first = kinds[:1]
        four = RANKS[4]
        if operator in ("Relu", "Sigmoid", "Erf", "Exp", "Sin", "Cos", "Identity", "Floor", "Sqrt"):
            value = self.positive(first) if operator in ("Exp", "Sqrt") else self.operand(first, BODY)
            self.absorb(self.node(operator, [value]), COUNT)
        elif operator in ("Add", "Sub", "Mul", "Div", "Pow", "Mod"):
            if operator == "Mod":
                one, two = self.constant(np.arange(COUNT).reshape(BODY)), self.constant(7)
            elif operator in ("Div", "Pow"):
                one = self.positive(kinds[0]) if operator == "Pow" else self.operand(kinds[0], BODY)
                two = self.positive(kinds[1])
            else:
                one = self.operand(kinds[0], BODY)
                # The square of a large number would grow from block to block.
                two = self.positive("v") if operator == "Mul" and kinds == "vv" else self.operand(kinds[1], BODY)
            value = self.node(operator, [one, two], **own)
            self.absorb(self.real(value) if operator == "Mod" else value, COUNT)
        elif operator == "Sum":
            self.absorb(self.node("Sum", [self.operand(first, BODY)] * 3), COUNT)
        elif operator == "Equal":
            whole = self.constant(np.arange(COUNT).reshape(BODY) % 3) if first == "c" else self.node("Reshape", [self.places(COUNT, 3), self.constant(list(BODY))])
            self.absorb(self.real(self.node("Equal", [whole, self.constant(1)])), COUNT)
        elif operator == "GreaterOrEqual":
            self.absorb(self.faded("v", self.real(self.condition("v", BODY))), COUNT)
        elif operator == "Not":
            self.absorb(self.faded(first, self.real(self.node("Not", [self.condition(first, BODY)]))), COUNT)
        elif operator == "Where":
            parts = [self.condition(kinds[0], BODY), self.operand(kinds[1], BODY), self.operand(kinds[2], BODY)]
            self.absorb(self.faded(kinds[0], self.node("Where", parts)), COUNT)
        elif operator == "Clip":
            bounds = [self.constant(-0.5), self.constant(0.75)][: len(kinds) - 1]
            self.absorb(self.node("Clip", [self.operand(first, BODY), *bounds]), COUNT)
        elif operator == "Cast":
            self.cast(first, own["to"])
        elif operator in ("Constant", "ConstantOfShape", "Shape", "Range"):
            self.shapes(operator, first)
        elif operator == "Reshape":
            self.absorb(self.node("Reshape", [self.operand(first, BODY), self.constant([16, -1])], **own), COUNT)
        elif operator == "Transpose":
            self.absorb(self.node("Transpose", [self.operand(first, RANKS[len(own["perm"])])], **own), COUNT)
        elif operator == "Unsqueeze":
            self.absorb(self.node("Unsqueeze", [self.operand(first, BODY), self.constant([0, 3])]), COUNT)
        elif operator == "Squeeze":
            self.absorb(self.node("Squeeze", [self.operand(first, BODY), self.constant([0])]), COUNT)
        elif operator == "Expand":
            self.absorb(self.node("Expand", [self.operand(first, (4, 1, 16)), self.constant([4, 16, 16])]), COUNT)
        elif operator == "Tile":
            self.absorb(self.node("Tile", [self.operand(first, (4, 8, 16)), self.constant([1, 2, 1])]), COUNT)
        elif operator == "Slice":
            given = [[1, 2], [4, 16], [0, 2], [1, 2]][: len(kinds) - 1]
            value = self.node("Slice", [self.operand(first, four), *map(self.constant, given)])
            # Without axes the first two are cut, and with steps only every second line is kept.
            self.absorb(value, {2: 3 * 2 * 8 * 8, 3: 3 * 4 * 6 * 8, 4: 3 * 4 * 3 * 8}[len(given)])
        elif operator == "Split":
            value = self.node("Split", [self.operand(first, four), self.constant([1, 3] if own["axis"] == 1 else [2, 6])], outputs=2, **own)
            self.absorb(self.node("Concat", [f"{value}.1", value], axis=own["axis"]), COUNT)
        elif operator == "Concat":
            self.join(kinds, own["axis"])
        elif operator == "Pad":
            value = self.node("Pad", [self.operand(first, (4, 16, 14)), self.constant([0, 0, 1, 0, 0, 1])], **own)
            self.absorb(value, COUNT)
        elif operator in ("Gather", "GatherND", "ScatterND", "OneHot"):
            self.picks(operator, kinds, own)
        elif operator == "If":
            value = self.node("If", [self.constant(True, np.bool_)], then_branch=self.branch("then"), else_branch=self.branch("else"))
            self.absorb(value, COUNT)
        else:
            self.layer(record, operator, own, kinds)

    def branch(self, name: str) -> onnx.GraphProto:
        """A branch that gives the body as it is."""
        given = helper.make_node("Identity", [self.body], [name])
        return helper.make_graph([given], name, [], [helper.make_tensor_value_info(name, self.kind, None)])

    def cast(self, kind: str, to: int) -> None:
        """A change of the element type, and back."""
        value = self.operand(kind, BODY)
        if to == TensorProto.INT64:
            value = self.node("Floor", [self.node("Mul", [value, self.constant(4.0)])])
        self.absorb(self.real(self.node("Cast", [value], to=to)), COUNT)

    def shapes(self, operator: str, kind: str) -> None:
        """What a graph computes on shapes."""
        if operator == "Constant":
            tensor = numpy_helper.from_array(self.drawn(BODY).astype(np.float16 if self.half else np.float32))
            self.absorb(self.node("Constant", [], value=tensor), COUNT)
        elif operator == "ConstantOfShape":
            value = self.node("ConstantOfShape", [self.constant([4, 16])], value=numpy_helper.from_array(np.array([2], np.int64)))
            self.absorb(self.real(value), 64)
        elif operator == "Range":
            value = self.node("Range", [self.constant(0), self.constant(64), self.constant(1)])
            self.absorb(self.node("Mul", [self.real(value), self.constant(1 / 64)]), 64)
        else:
            shape = self.node("Shape", [self.operand(kind, (4, 16, 16))])
            self.absorb(self.node("Reshape", [self.operand("v", (16, 64)), shape]), COUNT)

    def join(self, kinds: str, axis: int) -> None:
        """Parts one after another."""
        shape = list((2, 4, 8, 16) if axis != 3 else RANKS[4])
        shape[axis] //= 2
        parts = [self.operand(kind, tuple(shape)) for kind in (kinds * 2)[:2]]
        self.absorb(self.node("Concat", parts, axis=axis), COUNT)

    def picks(self, operator: str, kinds: str, own: Record) -> None:
        """What picks numbers by their places."""
        if operator == "Gather" and kinds[1] == "c":
            axis = own.get("axis", 0)
            sides = list(RANKS[4])
            indices = self.random.integers(0, sides[axis], sides[axis])
            self.absorb(self.node("Gather", [self.operand(kinds[0], RANKS[4]), self.constant(indices)], **own), COUNT)
        elif operator == "Gather":
            table = self.operand(kinds[0], (5, 16))
            self.absorb(self.node("Gather", [table, self.places(64, 5)], **own), COUNT)
        elif operator == "GatherND":
            data = self.operand("v", (1, 1, 16, 16, 4))
            places = self.node("Reshape", [self.places(256, 16), self.constant([1, 1, 128, 2])])
            self.absorb(self.node("GatherND", [data, places], **own), 512)
        elif operator == "ScatterND":
            data, update = self.operand(kinds[0], (16, 64)), self.operand(kinds[2], (3, 64))
            turned = self.node("Mul", [update, self.constant(-1.5)]) if kinds[2] == "v" else update
            self.absorb(self.node("ScatterND", [data, self.constant([[1], [7], [12]]), turned]), COUNT)
        else:
            value = self.node("OneHot", [self.constant(self.random.integers(0, 16, 64)), self.constant(16), self.constant([0, 1])], **own)
            self.absorb(self.real(value), COUNT)

    def codes(self, shape: Shape) -> str:
        """Signed 8-bit weights of seven bits. On a processor without VNNI, ONNX Runtime adds two products in 16 bits, which wider ones would overflow."""
        return self.constant(self.random.integers(-63, 64, shape), np.int8)

    def layer(self, record: Record, operator: str, own: Record, kinds: str) -> None:
        """What has weights, or computes over whole rows."""
        first = kinds[:1]
        if operator in ("Conv", "ConvInteger"):
            (high, wide), (down, across) = own["kernel_shape"], own["strides"]
            pads, dilation = own.get("pads", [0] * 4), own.get("dilations", [1, 1])[0]
            sides = [(16 + pads[axis] + pads[axis + 2] - dilation * (kernel - 1) - 1) // step + 1 for axis, (kernel, step) in enumerate(((high, down), (wide, across)))]
            rows = max(4, min(64, COUNT // math.prod(sides)))
            shape, count = (rows, 4, high, wide), rows * math.prod(sides)
            if operator == "Conv":
                kernel = self.constant(self.drawn(shape, 1 / math.sqrt(4 * high * wide)))
                bias = [self.constant(self.drawn((rows,), 0.2))] if len(kinds) > 2 else []
                self.absorb(self.node("Conv", [self.operand(first, BODY), kernel, *bias], **own), count)
            else:
                codes, scale, zero = self.quantised(BODY)
                value = self.node("ConvInteger", [codes, self.codes(shape), zero, self.constant(0, np.int8)], **own)
                self.absorb(self.rescaled(value, scale, 4 * high * wide), count)
        elif operator == "ConvTranspose":
            kernel, bias = self.constant(self.drawn((4, 4, 2, 2), 0.5)), self.constant(self.drawn((4,), 0.2))
            self.absorb(self.node("ConvTranspose", [self.operand(first, (1, 4, 8, 8)), kernel, bias], **own), COUNT)
        elif operator == "MatMul":
            left = self.operand(kinds[0], (1, 4, 16, 16))
            right = self.constant(self.drawn((16, 16), 0.25)) if kinds[1] == "c" else self.node("Mul", [self.positive("v"), self.constant(self.random.choice([-0.25, 0.25], (16, 1)))])
            self.absorb(self.node("MatMul", [left, right]), COUNT)
        elif operator == "MatMulInteger":
            codes, scale, zero = self.quantised((1, 64, 16))
            value = self.node("MatMulInteger", [codes, self.codes((16, 16)), zero, self.constant(0, np.int8)])
            self.absorb(self.rescaled(value, scale, 16), COUNT)
        elif operator == "MatMulNBits":
            columns, rows, size = 64, 64, own["block_size"]
            packed = self.random.integers(0, 256, (rows, columns // size, size * own["bits"] // 8))
            middle = 1 << (own["bits"] - 1)
            scales = self.random.uniform(0.5, 1.5, rows * columns // size) * 0.2 / middle
            given = [self.operand(first, (1, 16, columns)), self.constant(packed, np.uint8), self.constant(scales)]
            self.absorb(self.node("MatMulNBits", given, domain="com.microsoft", K=columns, N=rows, **own), COUNT)
        elif operator == "Gemm":
            given = [self.operand(first, (64, 16)), self.constant(self.drawn((16, 16), 0.25)), self.constant(self.drawn((16,), 0.2))]
            self.absorb(self.node("Gemm", given, **own), COUNT)
        elif operator in ("LayerNormalization", "InstanceNormalization", "BatchNormalization"):
            side = 16 if operator == "LayerNormalization" else 4
            given = [self.operand(first, BODY), self.constant(self.random.uniform(0.5, 1.5, side)), self.constant(self.drawn((side,), 0.3))]
            if operator == "BatchNormalization":
                given += [self.constant(self.drawn((side,), 0.3)), self.constant(self.random.uniform(0.5, 1.5, side))]
            self.absorb(self.node(operator, given, epsilon=1e-5, **own), COUNT)
        elif operator == "Softmax":
            shares = self.node("Softmax", [self.operand(first, BODY)], **own)
            self.absorb(self.node("Mul", [shares, self.constant(8.0)]), COUNT)
        elif operator == "MaxPool":
            self.absorb(self.node("MaxPool", [self.operand(first, BODY)], **own), COUNT // 4)
        elif operator == "GlobalAveragePool":
            self.absorb(self.node("GlobalAveragePool", [self.operand(first, (1, 64, 4, 4))]), 64)
        elif operator == "Resize":
            if len(kinds) == 3:
                given = ["", self.constant([1, 1, 2, 2], np.float32)]
            else:
                nothing = "" if kinds[1:3] == "--" else self.constant(np.zeros(0), np.float32)
                given = [nothing, nothing, self.constant([1, 4, 32, 32])]
            self.absorb(self.node("Resize", [self.operand(first, BODY), *given], **own), 4 * COUNT)
        elif operator == "DynamicQuantizeLinear":
            self.absorb(self.node("DequantizeLinear", list(self.quantised(BODY))), COUNT)
        elif operator == "DequantizeLinear" and kinds == "vvv":
            codes, scale, zero = self.quantised((4, 16, 16))
            turned = self.node("Transpose", [codes], perm=[0, 2, 1])
            self.absorb(self.node("DequantizeLinear", [turned, scale, zero]), COUNT)
        elif operator == "DequantizeLinear":
            table = self.constant(self.random.integers(0, 256, (5, 16)), np.uint8)
            codes = self.node("Gather", [table, self.places(64, 5)])
            given = [codes, self.constant(1 / 64, np.float32), self.constant(131, np.uint8)]
            self.absorb(self.node("DequantizeLinear", given), COUNT)
        else:
            raise SystemExit(f"there is no block for {json.dumps(record, sort_keys=True)}")

    def begin(self, inputs: list[Record]) -> list[onnx.ValueInfoProto]:
        """Declares the inputs and mixes them into the body."""
        listed, parts = [], []
        for port in inputs:
            shape, kind = INPUTS[port["name"]], getattr(TensorProto, port["element"].upper())
            listed.append(helper.make_tensor_value_info(port["name"], kind, shape))
            count = math.prod(shape)
            if not count:
                continue
            value = self.node("Cast", [port["name"]], to=self.kind) if kind != self.kind else port["name"]
            if port["name"] == "input_points":
                value = self.node("Mul", [value, self.constant(1 / SIDE)])
            if len(shape) == 4 and shape[2] == SIDE:
                kernel = self.constant(self.drawn((4, 3, 4, 4), 0.5))
                value, count = self.node("Conv", [value, kernel], kernel_shape=[4, 4], strides=[4, 4]), COUNT
            elif shape[-1] == 12:
                value, count = self.node("MatMul", [value, self.constant(self.drawn((12, 4), 0.3))]), shape[0] * 4
            parts.append((value, count))
        self.body = self.constant(self.drawn(BODY, 0.1))
        for value, count in parts:
            self.absorb(value, count)
        return listed

    def end(self, outputs: list[Record]) -> list[onnx.ValueInfoProto]:
        """Gives the outputs from the body and the sum of all blocks."""
        listed = []
        shares = self.node("Mul", [self.sum, self.constant(1.0 / math.sqrt(self.blocks))])
        self.body = self.node("Add", [self.body, shares])
        for port in outputs:
            name, shape = port["name"], OUTPUTS[port["name"]]
            count = math.prod(shape)
            value = self.body
            if count > COUNT:
                # Sixteen channels become the places of four lines and four columns.
                wide = self.node("Conv", [value, self.constant(self.drawn((16, 4, 1, 1), 0.5))], kernel_shape=[1, 1])
                parted = self.node("Reshape", [wide, self.constant([4, 4, 16, 16])])
                value = self.node("Transpose", [parted], perm=[2, 0, 3, 1])
            elif count < COUNT:
                flat = self.node("Reshape", [value, self.constant([COUNT])])
                value = self.node("Slice", [flat, self.constant([0]), self.constant([count]), self.constant([0])])
            value = self.node("Reshape", [value, self.constant(list(shape))])
            if name in ENDS:
                value = self.node(ENDS[name], [value])
            kind = getattr(TensorProto, port["element"].upper())
            self.nodes.append(helper.make_node("Cast", [value], [name], to=kind))
            listed.append(helper.make_tensor_value_info(name, kind, shape))
        return listed


def make(name: str, signature: Record) -> onnx.ModelProto:
    """The synthetic network of a signature."""
    maker = Maker(name, signature)
    inputs = maker.begin(signature["inputs"])
    for record in signature["operators"]:
        maker.cover(record)
    outputs = maker.end(signature["outputs"])
    graph = helper.make_graph(maker.nodes, f"synthetic {name}", inputs, outputs, maker.initializers)
    opsets = [helper.make_opsetid("" if domain == "ai.onnx" else domain, version) for domain, version in signature["opsets"].items()]
    return helper.make_model(graph, opset_imports=opsets, ir_version=8, producer_name="make_synthetic_weight")


# --- the inputs -----------------------------------------------------------------


def picture(random: np.random.Generator) -> tuple[Array, Array]:
    """An image of bytes, by line, column, and channel, and the mask of an object in it. Both are smooth, as those of a photograph are."""
    y, x = np.mgrid[0:SIDE, 0:SIDE] / SIDE
    waves = [random.uniform(1, 9, 3) for _ in range(3)]
    image = np.stack([0.5 + 0.45 * np.sin(own[0] * x * 3 + own[1] * y * 5 + own[2]) * np.cos(own[1] * x * 4 - own[2] * y) for own in waves], axis=-1)
    inside = ((x - 0.52) / 0.3) ** 2 + ((y - 0.47) / 0.24) ** 2 < 1
    return np.round(image * 255).astype(np.uint8), np.where(inside, 255, 0).astype(np.uint8)


def filtered(corner: float, size: float, length: int, count: int) -> Array:
    """The weights with which `count` places along a line of `length` are made, by a triangle that widens where the line shrinks. Beyond the line everything is 0."""
    step = size / count
    reach = max(step, 1.0)
    middles = corner + (np.arange(count) + 0.5) * step
    far = np.arange(-2 * length, 3 * length) + 0.5
    weights = np.maximum(0.0, 1.0 - np.abs(far[None, :] - middles[:, None]) / reach)
    weights /= weights.sum(axis=1, keepdims=True)
    return weights[:, 2 * length : 3 * length]


def cut_out(image: Array, mask: Array) -> Array:
    """The object before a grey background in the middle of a square, as the publisher of TripoSR prepares it."""
    lines, columns = np.nonzero(mask >= 128)
    low, high = np.array([columns.min(), lines.min()]), np.array([columns.max(), lines.max()]) + 1
    side = float((high - low).max()) / SHARE
    corner = (low + high) / 2 - side / 2
    across, down = (filtered(corner[axis], side, SIDE, SIDE) for axis in (0, 1))
    covered = (mask >= 128).astype(np.float64)
    alpha = down @ covered @ across.T
    channels = [down @ (image[:, :, channel] / 255.0 * covered) @ across.T + (1 - alpha) * GREY for channel in range(3)]
    return np.stack(channels)[None]


def sampled(planes: Array) -> Array:
    """The features of every sample of the field in three planes, each read as `torch.nn.functional.grid_sample` does: between neighbours, with 0 beyond the border."""
    index = np.arange(STEPS**3)
    right, down, into = (2.0 * (index // STEPS**power % STEPS) / (STEPS - 1) - 1.0 for power in (0, 1, 2))
    place = np.stack([-into, right, -down])
    found = []
    for plane, (one, two) in zip(planes[0], ((0, 1), (0, 2), (1, 2))):
        channels, height, width = plane.shape
        wide = np.zeros((channels, height + 2, width + 2))
        wide[:, 1:-1, 1:-1] = plane
        across, along = ((place[one] + 1) * width - 1) / 2 + 1, ((place[two] + 1) * height - 1) / 2 + 1
        x, y = np.floor(across).astype(int), np.floor(along).astype(int)
        a, b = across - x, along - y
        found.append(wide[:, y, x] * (1 - a) * (1 - b) + wide[:, y, x + 1] * a * (1 - b) + wide[:, y + 1, x] * (1 - a) * b + wide[:, y + 1, x + 1] * a * b)
    return np.concatenate(found).T


Run = Callable[[Path, str], dict[str, Array]]


def write(folder: Path, name: str, graphs: Record, run: Run) -> None:
    """Writes the networks of a weight in the format of the published ones, whose tensors may lie in files of their own, with the inputs on which they run and what `run` gives for them.

    A network that takes what another one gives runs on that one's outputs, so that the whole weight can be judged through its adapter from `image.u8` and `mask.u8`.
    """
    folder.mkdir(parents=True, exist_ok=True)
    random = np.random.default_rng(int.from_bytes(hashlib.sha256(name.encode()).digest()[8:16], "little"))
    image, mask = picture(random)
    image.tofile(folder / "image.u8")
    mask.tofile(folder / "mask.u8")
    given: dict[str, Array] = {}
    if name in LOOKS:
        mean, deviation = (np.array(own) for own in LOOKS[name])
        seen = ((image / 255.0 - mean) / deviation).transpose(2, 0, 1)[None]
        given |= {"pixel_values": seen, "input_image": seen}
    else:
        given["image"] = cut_out(image, mask)
    given["input_points"] = np.array([[[[20.0, 30.0], [50.0, 9.0]]]])
    given["input_labels"] = np.array([[[1.0, 0.0]]])
    # The first network of each weight is the one that sees the image.
    for graph, signature in sorted(graphs.items(), key=lambda item: not {"pixel_values", "input_image", "image"} & {port["name"] for port in item[1]["inputs"]}):
        model = make(f"{name} {graph}", signature)
        path, data = folder / f"{graph}.onnx", f"{graph}.onnx_data"
        (folder / data).unlink(missing_ok=True)
        if signature["external"]:
            # The runtime reads the shapes that a graph names from the graph itself.
            onnx.save_model(model, str(path), save_as_external_data=True, location=data, size_threshold=256)
        else:
            path.write_bytes(model.SerializeToString(deterministic=True))
        for port in signature["inputs"]:
            if port["name"] in given:
                given[port["name"]].astype("<f4").tofile(folder / f"{graph}.{port['name']}.in.f32")
        for output, values in run(folder, graph).items():
            values.astype("<f4").tofile(folder / f"{graph}.{output}.out.f32")
            given[output] = values
            if output == "triplane":
                given["features"] = sampled(values)
