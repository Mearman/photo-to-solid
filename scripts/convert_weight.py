#!/usr/bin/env python3
"""Convert a published ONNX graph into the project's weight format (`A-057`), with the steps by which the inference runtime computes it.

The input sizes are fixed, so all arithmetic on shapes is done here, and what is left are the steps of `crates/orchestrator/src/graph.rs`. A quantised tensor keeps its codes, scales, and zero points. A tensor in FP32 is stored in FP16, and one that holds a value beyond the FP16 range is refused. `--fp16` writes every quantised tensor in FP16 too.

A step that has no kernel is refused with the name of its operator, so no file is written for a graph that the runtime could not compute.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import shutil
import struct
import sys
import tempfile
from pathlib import Path
from typing import Any, Callable, Iterable

import numpy as np
import onnx
from onnx import numpy_helper
from onnx.reference import ReferenceEvaluator

Array = np.ndarray[Any, Any]
Shape = tuple[int, ...]
Step = dict[str, Any]

MAGIC, VERSION, ALIGNMENT = b"P2SW", (1, 1), 256
FP16_MAX = 65504.0
# The most numbers in a row of a step that works on each number by itself.
ROW_MAX = 1 << 14
# The tensor that holds the steps, as text in words. The steps for further sizes of the inputs end in `-1`, `-2`, and so on.
GRAPH = "graph"


class Refused(Exception):
    """Why a file cannot be converted."""


# --- the weight format ------------------------------------------------------


def block_size(precision: str) -> int:
    """The number of weights that share a scale."""
    return 32 if precision.endswith("-32") else 64


def fp16(name: str, values: Array) -> Array:
    """The values in FP16, or a refusal where one lies beyond its range."""
    wide = values.astype(np.float64)
    if not np.isfinite(wide).all() or (np.abs(wide) > FP16_MAX).any():
        raise Refused(f"{name} holds a value whose magnitude exceeds the FP16 range")
    return values.astype(np.float16)


def fp16_rows(name: str, matrix: Array) -> bytes:
    """The rows of a matrix in FP16, each padded to a word."""
    half = fp16(name, matrix)
    if half.shape[1] % 2:
        half = np.pad(half, ((0, 0), (0, 1)))
    return half.astype("<f2").tobytes()


def block_rows(precision: str, codes: Array, scales: Array, zeros: Array) -> bytes:
    """Rows of blocks. `codes` is rows by columns, and `scales` and `zeros` are rows by blocks."""
    size = block_size(precision)
    rows, columns = codes.shape
    blocks = math.ceil(columns / size)
    padded = np.zeros((rows, blocks * size), np.uint8)
    padded[:, :columns] = codes
    padded = padded.reshape(rows, blocks, size)
    if precision.startswith("int4"):
        padded = padded[:, :, 0::2] | padded[:, :, 1::2] << 4
    head = np.zeros((rows, blocks, 8), np.uint8)
    head[:, :, :4] = scales.astype("<f4")[:, :, None].view(np.uint8).reshape(rows, blocks, 4)
    head[:, :, 4:] = zeros.astype("<i4")[:, :, None].view(np.uint8).reshape(rows, blocks, 4)
    return np.concatenate([head, padded], axis=2).tobytes()


class File:
    """The tensors of one converted file."""

    def __init__(self, quantised: bool) -> None:
        self.quantised = quantised
        self.tensors: list[tuple[dict[str, Any], bytes]] = []
        self.places: dict[str, str] = {}

    def add(self, name: str, precision: str, rows: int, columns: int, data: bytes) -> str:
        """Adds a tensor, or finds one with the same content."""
        key = hashlib.sha256(f"{precision} {rows} {columns} ".encode() + data).hexdigest()
        if key not in self.places:
            self.places[key] = f"{len(self.tensors)}:{name}"[:120]
            self.tensors.append(({"name": self.places[key], "precision": precision, "rows": rows, "columns": columns}, data))
        return self.places[key]

    def matrix(self, name: str, matrix: Array) -> str:
        """Adds a matrix of real numbers in FP16."""
        return self.add(name, "fp16", *matrix.shape, fp16_rows(name, matrix))

    def blocks(self, name: str, precision: str, codes: Array, scales: Array, zeros: Array) -> str:
        """Adds a quantised matrix, or its FP16 form."""
        if self.quantised:
            return self.add(name, precision, *codes.shape, block_rows(precision, codes, scales, zeros))
        size, columns = block_size(precision), codes.shape[1]
        wide = codes.astype(np.float32) - np.repeat(zeros, size, axis=1)[:, :columns]
        return self.matrix(name, wide * np.repeat(scales, size, axis=1)[:, :columns].astype(np.float32))

    def encode(self, graphs: list[dict[str, Any]]) -> bytes:
        """The whole file, with the graphs before the tensors."""
        listed = []
        for index, graph in enumerate(graphs):
            text = json.dumps(graph, separators=(",", ":"), sort_keys=True).encode()
            text += b" " * (-len(text) % 4)
            listed.append(({"name": f"{GRAPH}-{index}" if index else GRAPH, "precision": "fp32", "rows": 1, "columns": len(text) // 4}, text))
        listed += self.tensors
        places = [{**head, "offset": 2**63} for head, _ in listed]
        length = len(json.dumps(places, separators=(",", ":")))
        end = 12 + length
        for place, (_, data) in zip(places, listed):
            place["offset"] = -(-end // ALIGNMENT) * ALIGNMENT
            end = place["offset"] + len(data)
        table = json.dumps(places, separators=(",", ":")).encode().ljust(length)
        file = bytearray(MAGIC + struct.pack("<HHI", *VERSION, length) + table)
        for place, (_, data) in zip(places, listed):
            file.extend(bytes(place["offset"] - len(file)))
            file.extend(data)
        return bytes(file)


# --- lowering ----------------------------------------------------------------

UNARY = {"Relu": "relu", "Sigmoid": "sigmoid", "Erf": "erf", "Exp": "exp", "Sqrt": "sqrt", "Sin": "sin", "Cos": "cos", "Floor": "floor", "Neg": "negate", "Not": "not"}
BINARY = {"Add": "add", "Sum": "add", "Sub": "subtract", "Mul": "multiply", "Div": "divide", "Pow": "power", "Equal": "equal", "GreaterOrEqual": "at-least", "Greater": "above", "Less": "below", "And": "multiply", "Max": "largest", "Min": "smallest", "Mod": "modulo"}
SAME = {"Identity", "Cast", "Dropout"}
# What may read the codes of a quantised value: operators that take its zero point away as their first input says, and moves, whose results are codes again.
CENTRED = {"ConvInteger", "MatMulInteger", "DequantizeLinear"}
MOVES = {"Identity", "Transpose", "Reshape", "Flatten", "Squeeze", "Unsqueeze", "Slice", "Split", "Gather", "Expand"}


def attributes(node: onnx.NodeProto) -> dict[str, Any]:
    """The attributes of a node by name."""
    return {item.name: onnx.helper.get_attribute_value(item) for item in node.attribute}


def folded(count: Shape) -> tuple[int, int]:
    """The rows and the row length into which the numbers of a shape are divided for a step on single numbers."""
    row = 1
    for side in reversed(count):
        if row * side > ROW_MAX:
            break
        row *= side
    return math.prod(count) // row, row


def strides(shape: Shape) -> list[int]:
    """How far apart neighbours along each axis lie."""
    steps, step = [], 1
    for side in reversed(shape):
        steps.append(step)
        step *= side
    return steps[::-1]


class Lowering:
    """Turns the nodes of a graph into steps."""

    def __init__(self, model: onnx.ModelProto, sizes: dict[str, Shape], file: File) -> None:
        self.file = file
        self.opsets = list(model.opset_import)
        self.ir_version = model.ir_version
        self.steps: list[Step] = []
        self.known: dict[str, Array] = {item.name: numpy_helper.to_array(item) for item in model.graph.initializer}
        # Dynamic values by the graph's name: the number of the value in the steps, and its shape.
        self.values: dict[str, tuple[int, Shape]] = {}
        self.count = 0
        self.stored: dict[tuple[bytes, Shape], int] = {}
        # The zero points that DynamicQuantizeLinear gave. They have a number and no step.
        self.zeros: set[int] = set()
        # The names of codes, which the steps hold without their zero point.
        self.codes_of: set[str] = set()
        self.inputs = []
        for item in model.graph.input:
            if item.name in self.known:
                continue
            if item.name not in sizes:
                raise Refused(f"the size of the input {item.name} is not given")
            if 0 in sizes[item.name]:
                # An input that nobody gives, such as the boxes of a job with clicks alone, is a constant without numbers.
                self.known[item.name] = np.zeros(sizes[item.name], onnx.helper.tensor_dtype_to_np_dtype(item.type.tensor_type.elem_type))
                continue
            self.inputs.append({"name": item.name, "shape": list(sizes[item.name]), "value": self.fresh(item.name, sizes[item.name])})
        self.run(model.graph.node)
        self.outputs = []
        for item in model.graph.output:
            value, shape = self.value(item.name)
            self.outputs.append({"name": item.name, "shape": list(shape), "value": value})

    # Values.

    def number(self) -> int:
        """The number of a new value."""
        self.count += 1
        return self.count - 1

    def fresh(self, name: str, shape: Shape) -> int:
        """A new value under a name of the graph."""
        value = self.number()
        self.values[name] = (value, tuple(int(side) for side in shape))
        return value

    def step(self, op: str, shape: Shape, **fields: Any) -> int:
        """Adds a step and gives the number of its value."""
        to = self.number()
        self.steps.append({"op": op, "to": to, "shape": [int(side) for side in shape], **fields})
        return to

    def value(self, name: str) -> tuple[int, Shape]:
        """A value of the graph. A constant one is read from the file."""
        if name in self.values:
            return self.values[name]
        if name not in self.known:
            raise Refused(f"{name} has no value")
        content = self.known[name]
        return self.constant(name, content.astype(np.float32)), content.shape

    def constant(self, name: str, content: Array) -> int:
        """A constant as a value."""
        key = (content.astype(np.float32).tobytes(), content.shape)
        if key not in self.stored:
            if content.size and (content == content.reshape(-1)[0]).all():
                single = float(np.float32(content.reshape(-1)[0]))
                if not math.isfinite(single):
                    raise Refused(f"{name} holds a value that is not finite")
                self.stored[key] = self.step("fill", content.shape, value=single)
            else:
                rows, row = folded(content.shape)
                self.stored[key] = self.step("constant", content.shape, tensor=self.file.matrix(name, content.reshape(rows, row)))
        return self.stored[key]

    # Moves. None of them computes a number.

    def view(self, value: int, source: Shape, shape: Shape, offset: int, steps: list[int]) -> int:
        """Numbers picked at regular distances. One that would copy the whole value unchanged gives the value itself."""
        if offset == 0 and math.prod(source) == math.prod(shape) and [s for s, side in zip(steps, shape) if side > 1] == [s for s, side in zip(strides(shape), shape) if side > 1]:
            return value
        return self.step("view", shape, source=value, offset=int(offset), strides=[int(step) for step in steps])

    def expand(self, value: int, shape: Shape, target: Shape) -> int:
        """The value repeated along the axes that `target` has beyond `shape`."""
        if shape == target or math.prod(shape) == math.prod(target):
            return value
        steps = [0] * (len(target) - len(shape)) + [0 if side == 1 else step for side, step in zip(shape, strides(shape))]
        return self.view(value, shape, target, 0, steps)

    def transpose(self, value: int, shape: Shape, order: Iterable[int]) -> tuple[int, Shape]:
        """The axes in another order."""
        order = list(order)
        steps = strides(shape)
        target = tuple(shape[axis] for axis in order)
        return self.view(value, shape, target, 0, [steps[axis] for axis in order]), target

    # Computations.

    def map(self, function: str, value: int, shape: Shape, low: float = 0.0, high: float = 0.0) -> int:
        """A function of each number."""
        return self.step("map", shape, source=value, function=function, rows=folded(shape)[0], low=low, high=high)

    def combine(self, function: str, parts: list[tuple[int, Shape]]) -> tuple[int, Shape]:
        """A function of numbers at the same place of several values."""
        target = tuple(np.broadcast_shapes(*[shape for _, shape in parts]))
        sources = [self.expand(value, shape, target) for value, shape in parts]
        return self.step("combine", target, sources=sources, function=function, rows=folded(target)[0]), target

    def blend(self, value: int, shape: Shape, axis: int, taps: Array, weights: Array) -> tuple[int, Shape]:
        """For each place along an axis the sum of some numbers of that axis times weights. `taps` and `weights` are places by taps."""
        places, count = taps.shape
        front, side, back = math.prod(shape[:axis]), shape[axis], math.prod(shape[axis + 1 :])
        target = (*shape[:axis], places, *shape[axis + 1 :])
        gathered = [self.step("pick", (front, places, back), source=value, before=front, side=side, after=back, indices=[int(index) for index in taps[:, tap]]) for tap in range(count)]
        # The places come last, so that every row has the same weights.
        turned = [self.transpose(part, (front, places, back), (0, 2, 1))[0] for part in gathered]
        flat = [float(weight) for weight in weights.T.reshape(-1)]
        mixed = self.step("blend", (front, back, places), sources=turned, weights=flat)
        return self.view(mixed, (front, back, places), target, 0, self.back(target, axis, places, back)), target

    @staticmethod
    def back(target: Shape, axis: int, places: int, back: int) -> list[int]:
        """The distances that turn (front, back, places) into the order of `target`."""
        after = [step * places for step in strides(target[axis + 1 :])]
        front = [step * places * back for step in strides(target[:axis])]
        return [*front, 1, *after]

    def matmul(self, value: int, shape: Shape, tensor: str, columns: int, rows: int) -> int:
        """The product of the last axis with a stored matrix, whose rows give the numbers of the result."""
        count = math.prod(shape) // columns
        turned, _ = self.transpose(value, (count, columns), (1, 0))
        product = self.step("matmul", (rows, count), source=turned, tensor=tensor)
        return self.transpose(product, (rows, count), (1, 0))[0]

    # The walk over the graph.

    def fold(self, node: onnx.NodeProto) -> None:
        """Computes a node whose inputs are all known."""
        inputs = [onnx.helper.make_tensor_value_info(name, onnx.TensorProto.UNDEFINED, None) for name in dict.fromkeys(node.input) if name]
        outputs = [onnx.helper.make_tensor_value_info(name, onnx.TensorProto.UNDEFINED, None) for name in node.output if name]
        graph = onnx.helper.make_graph([node], "fold", inputs, outputs)
        model = onnx.helper.make_model(graph, opset_imports=self.opsets, ir_version=self.ir_version)
        results = ReferenceEvaluator(model).run(None, {name: self.known[name] for name in node.input if name})
        self.known.update(zip([name for name in node.output if name], [np.asarray(result) for result in results]))

    def run(self, nodes: Iterable[onnx.NodeProto]) -> None:
        """Lowers nodes in order."""
        for node in nodes:
            given = [name for name in node.input if name]
            if self.codes_of.intersection(given):
                if node.op_type in MOVES:
                    self.codes_of.update(node.output)
                elif node.op_type not in CENTRED or self.codes_of.intersection(node.input[1:]):
                    raise Refused(f"{node.op_type} reads the codes of a quantised value with their zero point, which no step has")
            if node.op_type == "If":
                branch = attributes(node)["then_branch" if bool(self.known[given[0]].reshape(-1)[0]) else "else_branch"]
                self.known.update({item.name: numpy_helper.to_array(item) for item in branch.initializer})
                self.run(branch.node)
                for outer, inner in zip(node.output, branch.output):
                    source = self.known if inner.name in self.known else self.values
                    source[outer] = source[inner.name]  # type: ignore[index]
            elif node.op_type == "Shape":
                shape = self.known[given[0]].shape if given[0] in self.known else self.values[given[0]][1]
                own = attributes(node)
                self.known[node.output[0]] = np.array(shape[own.get("start", 0) : own.get("end", None)], np.int64)
            elif self.empty(node, given):
                continue
            elif node.domain == "" and all(name in self.known for name in given):
                self.fold(node)
            else:
                handler: Callable[[onnx.NodeProto, dict[str, Any]], None] | None = getattr(self, f"on_{node.op_type.lower()}", None)
                try:
                    if node.op_type in SAME:
                        self.values[node.output[0]] = self.values[given[0]]
                    elif node.op_type in UNARY:
                        value, shape = self.value(given[0])
                        self.values[node.output[0]] = (self.map(UNARY[node.op_type], value, shape), shape)
                    elif node.op_type in BINARY:
                        parts = [self.value(name) for name in given]
                        total = parts[0]
                        for part in parts[1:]:
                            total = self.combine(BINARY[node.op_type], [total, part])
                        self.values[node.output[0]] = total
                    elif handler is None:
                        raise Refused("the runtime has no step for it")
                    else:
                        handler(node, attributes(node))
                except Refused as refusal:
                    raise Refused(f"{node.op_type} {node.name}: {refusal}") from refusal

    def empty(self, node: onnx.NodeProto, given: list[str]) -> bool:
        """Whether a node computes on numbers of which there are none, as the graph of clicks does for boxes that nobody gave. Its outputs are then constants without numbers."""
        shapes = [self.known[name].shape if name in self.known else self.values[name][1] for name in given]
        if node.op_type == "DynamicQuantizeLinear" and 0 in shapes[0]:
            self.known.update({node.output[0]: np.zeros(shapes[0], np.uint8), node.output[1]: np.ones((), np.float32), node.output[2]: np.zeros((), np.uint8)})
            return True
        if node.op_type in BINARY and 0 in np.broadcast_shapes(*shapes):
            shape = np.broadcast_shapes(*shapes)
        elif node.op_type in ("MatMulNBits", "MatMulInteger", "MatMul") and 0 in shapes[0]:
            shape = (*shapes[0][:-1], attributes(node)["N"] if node.op_type == "MatMulNBits" else shapes[1][-1])
        else:
            return False
        self.known[node.output[0]] = np.zeros(shape, np.int32 if node.op_type == "MatMulInteger" else np.float32)
        return True

    def shaped(self, node: onnx.NodeProto, shape: Iterable[int]) -> None:
        """Gives the first input another shape."""
        value, _ = self.value(node.input[0])
        self.values[node.output[0]] = (value, tuple(int(side) for side in shape))

    def on_reshape(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        _, shape = self.value(node.input[0])
        wanted = [int(side) for side in self.known[node.input[1]]]
        wanted = [shape[axis] if side == 0 else side for axis, side in enumerate(wanted)]
        if -1 in wanted:
            rest = math.prod(side for side in wanted if side != -1)
            wanted[wanted.index(-1)] = math.prod(shape) // rest
        self.shaped(node, wanted)

    def axes(self, node: onnx.NodeProto, own: dict[str, Any]) -> list[int] | None:
        """The axes that a node names in an input or an attribute."""
        if len(node.input) > 1 and node.input[1]:
            return [int(axis) for axis in self.known[node.input[1]].reshape(-1)]
        return own.get("axes")

    def on_unsqueeze(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        _, shape = self.value(node.input[0])
        axes = self.axes(node, own) or []
        rank = len(shape) + len(axes)
        places = {axis % rank for axis in axes}
        rest = iter(shape)
        self.shaped(node, [1 if axis in places else next(rest) for axis in range(rank)])

    def on_squeeze(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        _, shape = self.value(node.input[0])
        axes = self.axes(node, own)
        gone = {axis % len(shape) for axis in axes} if axes is not None else {axis for axis, side in enumerate(shape) if side == 1}
        self.shaped(node, [side for axis, side in enumerate(shape) if axis not in gone])

    def on_flatten(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        _, shape = self.value(node.input[0])
        axis = own.get("axis", 1)
        self.shaped(node, [math.prod(shape[:axis]), math.prod(shape[axis:])])

    def on_transpose(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        self.values[node.output[0]] = self.transpose(value, shape, own.get("perm", range(len(shape))[::-1]))

    def on_expand(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        target = tuple(np.broadcast_shapes(shape, tuple(int(side) for side in self.known[node.input[1]])))
        self.values[node.output[0]] = (self.expand(value, shape, target), target)

    def on_tile(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        for axis, times in enumerate(int(count) for count in self.known[node.input[1]]):
            if times != 1:
                value, shape = self.joined([(value, shape)] * times, axis)
        self.values[node.output[0]] = (value, shape)

    def on_slice(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        given = [self.known[name].reshape(-1) if name else None for name in node.input[1:]]
        starts, ends = given[0], given[1]
        assert starts is not None and ends is not None
        axes = given[2] if len(given) > 2 and given[2] is not None else np.arange(len(starts))
        by = given[3] if len(given) > 3 and given[3] is not None else np.ones(len(starts), np.int64)
        steps, target, offset = strides(shape), list(shape), 0
        for start, end, axis, step in zip(starts, ends, axes, by):
            axis = int(axis) % len(shape)
            places = range(shape[axis])[slice(int(start), int(end), int(step))]
            target[axis] = len(places)
            offset += (places[0] if len(places) else 0) * steps[axis]
            steps[axis] *= int(step)
        if 0 in target:
            self.known[node.output[0]] = np.zeros(target, np.float32)
            return
        self.values[node.output[0]] = (self.view(value, shape, tuple(target), offset, steps), tuple(target))

    def on_split(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        axis = own.get("axis", 0) % len(shape)
        sizes = [int(size) for size in self.known[node.input[1]]] if len(node.input) > 1 and node.input[1] else own.get("split") or [shape[axis] // len(node.output)] * len(node.output)
        steps, start = strides(shape), 0
        for name, size in zip(node.output, sizes):
            target = (*shape[:axis], size, *shape[axis + 1 :])
            self.values[name] = (self.view(value, shape, target, start * steps[axis], steps), target)
            start += size

    def joined(self, parts: list[tuple[int, Shape]], axis: int) -> tuple[int, Shape]:
        """Values one after another along an axis."""
        shape = parts[0][1]
        axis %= len(shape)
        parts = [part for part in parts if part[1][axis]]
        target = (*shape[:axis], sum(part[1][axis] for part in parts), *shape[axis + 1 :])
        if len(parts) == 1:
            return parts[0]
        lengths = [math.prod(part[1][axis:]) for part in parts]
        return self.step("join", target, sources=[value for value, _ in parts], lengths=lengths), target

    def on_concat(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        # A part without a number, such as that of a box that nobody gave, adds nothing.
        names = [name for name in node.input if name not in self.known or self.known[name].size]
        self.values[node.output[0]] = self.joined([self.value(name) for name in names], own["axis"])

    def on_gather(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        axis = own.get("axis", 0) % len(shape)
        if node.input[1] not in self.known:
            if axis:
                raise Refused("the graph computes its indices along another axis than the first")
            index, places = self.value(node.input[1])
            target = (*places, *shape[1:])
            self.values[node.output[0]] = (self.step("look-up", target, source=value, index=index, before=1, side=shape[0], after=math.prod(shape[1:])), target)
            return
        indices = self.known[node.input[1]]
        flat = [int(index) % shape[axis] for index in indices.reshape(-1)]
        front, back = math.prod(shape[:axis]), math.prod(shape[axis + 1 :])
        target = (*shape[:axis], *indices.shape, *shape[axis + 1 :])
        if len(flat) == 1:
            taken = self.view(value, (front, shape[axis], back), (front, back), flat[0] * back, [shape[axis] * back, 1])
        else:
            taken = self.step("pick", target, source=value, before=front, side=shape[axis], after=back, indices=flat)
        self.values[node.output[0]] = (taken, target)

    def on_gathernd(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        index, places = self.value(node.input[1])
        batch, depth = own.get("batch_dims", 0), places[-1]
        if shape[:batch] != places[:batch]:
            raise Refused(f"it has no step for data of {shape} at places of {places}")
        end = batch + depth
        front, side, back = math.prod(shape[:batch]), math.prod(shape[batch:end]), math.prod(shape[end:])
        if side >= 1 << 24:
            raise Refused("FP32 cannot count its places")
        target = (*places[:-1], *shape[end:])
        # The place along the joined axes, from the place along each.
        whole, total = places[:-1], None
        for axis, step in enumerate(strides(shape[batch:end])):
            part = self.view(index, places, whole, axis, [apart * depth for apart in strides(whole)])
            part = self.affine(part, whole, float(step), 0.0) if step > 1 else part
            total = (part, whole) if total is None else self.combine("add", [total, (part, whole)])
        assert total is not None
        index = total[0]
        self.values[node.output[0]] = (self.step("look-up", target, source=value, index=index, before=front, side=side, after=back), target)

    def on_pad(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        if own.get("mode", b"constant") != b"constant":
            raise Refused("it does not pad with a constant")
        pads = [int(pad) for pad in self.known[node.input[1]]]
        fill = float(self.known[node.input[2]].reshape(-1)[0]) if len(node.input) > 2 and node.input[2] else 0.0
        if len(node.input) > 3 and node.input[3]:
            raise Refused("it names its axes")
        half = len(pads) // 2
        self.values[node.output[0]] = self.padded(value, shape, pads[:half], pads[half:], fill)

    def padded(self, value: int, shape: Shape, before: list[int], after: list[int], fill: float) -> tuple[int, Shape]:
        """The value with a border."""
        for axis, (low, high) in enumerate(zip(before, after)):
            if low < 0 or high < 0:
                raise Refused("it cuts instead of padding")
            sides = [(*shape[:axis], count, *shape[axis + 1 :]) for count in (low, high)]
            parts = [(self.step("fill", side, value=fill) if side[axis] else -1, side) for side in sides]
            if low or high:
                value, shape = self.joined([parts[0], (value, shape), parts[1]], axis)
        return value, shape

    def on_where(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        self.values[node.output[0]] = self.combine("choose", [self.value(name) for name in node.input])

    def on_onehot(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        depth, (off, on) = int(self.known[node.input[1]].reshape(-1)[0]), self.known[node.input[2]]
        if own.get("axis", -1) not in (-1, len(shape)):
            raise Refused("its new axis is not the last one")
        numbers = self.constant("one-hot", np.arange(depth, dtype=np.float32))
        hot, target = self.combine("equal", [(value, (*shape, 1)), (numbers, (depth,))])
        self.values[node.output[0]] = (self.affine(hot, target, float(on) - float(off), float(off)), target)

    def affine(self, value: int, shape: Shape, factor: float, added: float) -> int:
        """The value times a number plus another."""
        return self.map("line", value, shape, factor, added)

    def on_clip(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        bounds = [float(self.known[name].reshape(-1)[0]) if name else None for name in node.input[1:]] + [None, None]
        low, high = own.get("min", bounds[0]), own.get("max", bounds[1])
        widest = float(np.finfo(np.float32).max)
        self.values[node.output[0]] = (self.map("clip", value, shape, -widest if low is None else low, widest if high is None else high), shape)

    def on_scatternd(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        """Rows of a value replaced at known places."""
        value, shape = self.value(node.input[0])
        if node.input[1] not in self.known:
            raise Refused("its indices are computed by the graph")
        indices = self.known[node.input[1]]
        update, _ = self.value(node.input[2])
        depth = indices.shape[-1]
        steps = np.array(strides(shape)[:depth])
        row = math.prod(shape[depth:])
        starts = (np.where(indices < 0, indices + np.array(shape[:depth]), indices) * steps).sum(-1).reshape(-1)
        order = np.arange(math.prod(shape[:depth]))
        # The numbers are picked from the value followed by the update.
        order[starts // row] = len(order) + np.arange(len(starts))
        whole = (len(order) + len(starts), row)
        both = self.step("join", whole, sources=[value, update], lengths=[len(order) * row, len(starts) * row])
        self.values[node.output[0]] = (self.step("pick", shape, source=both, before=1, side=whole[0], after=row, indices=[int(place) for place in order]), shape)

    # Networks.

    def convolved(self, value: int, shape: Shape, tensor: str, kernel: Shape, own: dict[str, Any]) -> tuple[int, Shape]:
        """A two-dimensional convolution with a stored kernel."""
        (batch, channels, height, width), (rows, inner, high, wide) = shape, kernel
        if batch != 1 or own.get("group", 1) != 1 or inner != channels:
            raise Refused("it works on several images or groups")
        if own.get("auto_pad", b"NOTSET") != b"NOTSET":
            raise Refused("it leaves its padding to the runtime")
        top, left, bottom, right = own.get("pads", [0, 0, 0, 0])
        (down, across), (apart, aside) = own.get("strides", [1, 1]), own.get("dilations", [1, 1])
        out = ((height + top + bottom - apart * (high - 1) - 1) // down + 1, (width + left + right - aside * (wide - 1) - 1) // across + 1)
        target = (1, rows, *out)
        return self.step("convolution", target, source=value, tensor=tensor, size=[height, width], kernel=[high, wide], strides=[down, across], dilations=[apart, aside], pads=[top, left]), target

    def biased(self, result: tuple[int, Shape], node: onnx.NodeProto, place: int, axis: int) -> tuple[int, Shape]:
        """The result with the bias that the node may name, along `axis`."""
        if len(node.input) <= place or not node.input[place]:
            return result
        value, shape = self.value(node.input[place])
        aligned = [1] * len(result[1])
        aligned[axis] = math.prod(shape)
        return self.combine("add", [result, (value, tuple(aligned))])

    def on_conv(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        kernel = self.known[node.input[1]]
        tensor = self.file.matrix(node.input[1], kernel.reshape(kernel.shape[0], -1))
        self.values[node.output[0]] = self.biased(self.convolved(value, shape, tensor, kernel.shape, own), node, 2, 1)

    def codes(self, name: str, content: Array, zero: Array, scale: Array, axis: int) -> tuple[Array, Array, Array]:
        """Unsigned codes of a stored integer matrix with a scale and a zero point for each block. `axis` is the row's axis for zero points that differ."""
        rows, columns = content.shape
        shift = 128 if content.dtype == np.int8 else 0
        blocks = math.ceil(columns / 64)
        zeros = np.broadcast_to(np.asarray(zero, np.int32).reshape(-1, 1) + shift, (rows, blocks))
        scales = np.broadcast_to(np.asarray(scale, np.float32).reshape(-1, 1), (rows, blocks))
        return (content.astype(np.int32) + shift).astype(np.uint8), scales, zeros

    def on_convinteger(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.centred(node, 0, 2)
        kernel = self.known[node.input[1]]
        zero = self.known[node.input[3]] if len(node.input) > 3 and node.input[3] else np.zeros((), np.int32)
        tensor = self.file.blocks(node.input[1], "int8", *self.codes(node.input[1], kernel.reshape(kernel.shape[0], -1), zero, np.ones(()), 0))
        self.values[node.output[0]] = self.convolved(value, shape, tensor, kernel.shape, own)

    def centred(self, node: onnx.NodeProto, place: int, zero: int) -> tuple[int, Shape]:
        """The codes of a quantised input without its zero point, which is how `on_dynamicquantizelinear` gives them, and every move after it."""
        name = node.input[zero] if len(node.input) > zero else ""
        if name not in self.values or self.values[name][0] not in self.zeros:
            raise Refused("its input is not one that DynamicQuantizeLinear gave")
        return self.value(node.input[place])

    def on_dynamicquantizelinear(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        rows, row = folded(shape)
        ends = self.step("extent", (rows, 2), source=value)
        if rows > 1:
            ends = self.step("extent", (1, 2), source=ends)
        scale = self.step("blend", (1, 1, 1), sources=[self.view(ends, (2,), (1,), place, [1]) for place in (0, 1)], weights=[-1.0 / 255.0, 1.0 / 255.0])
        centred = self.step("quantise", shape, source=value, extent=ends, rows=rows)
        # The zero point is only ever taken away again, so its value is never computed.
        zero = self.number()
        self.values[node.output[0]] = (centred, shape)
        self.codes_of.add(node.output[0])
        self.values[node.output[1]] = (scale, ())
        self.values[node.output[2]] = (zero, ())
        self.zeros.add(zero)

    def on_dequantizelinear(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        if node.input[1] not in self.known:
            centred, _ = self.centred(node, 0, 2)
            self.values[node.output[0]] = self.combine("multiply", [(centred, shape), self.value(node.input[1])])
            return
        scale = self.known[node.input[1]]
        zero = self.known[node.input[2]] if len(node.input) > 2 and node.input[2] else np.zeros(())
        if scale.size != 1 or zero.size != 1:
            raise Refused("it has several scales")
        factor = float(scale.reshape(-1)[0])
        self.values[node.output[0]] = (self.affine(value, shape, factor, -factor * float(zero.reshape(-1)[0])), shape)

    def on_convtranspose(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        kernel = self.known[node.input[1]]
        inner, outer, high, wide = kernel.shape
        plain = own.get("strides", [1, 1]) == [high, wide] and not any(own.get("pads", [0])) and not any(own.get("output_padding", [0])) and own.get("group", 1) == 1
        if not plain or "output_shape" in own:
            raise Refused("its kernel overlaps itself")
        batch, _, height, width = shape
        rows = outer * high * wide
        value, _ = self.transpose(value, shape, (1, 0, 2, 3))
        tensor = self.file.matrix(node.input[1], kernel.reshape(inner, rows).T)
        product = self.step("matmul", (rows, batch * height * width), source=value, tensor=tensor)
        target = (batch, outer, height * high, width * wide)
        turned, _ = self.transpose(product, (outer, high, wide, batch, height, width), (3, 0, 4, 1, 5, 2))
        self.values[node.output[0]] = self.biased((turned, target), node, 2, 1)

    def on_matmul(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        left, right = node.input[:2]
        if right in self.known and self.known[right].ndim == 2:
            value, shape = self.value(left)
            matrix = self.known[right]
            tensor = self.file.matrix(right, matrix.T)
            self.values[node.output[0]] = (self.matmul(value, shape, tensor, *matrix.shape), (*shape[:-1], matrix.shape[1]))
            return
        (one, first), (two, second) = self.value(left), self.value(right)
        if len(first) < 2 or len(second) < 2:
            raise Refused("it takes a vector")
        ahead = tuple(np.broadcast_shapes(first[:-2], second[:-2]))
        one, two = self.expand(one, first, (*ahead, *first[-2:])), self.expand(two, second, (*ahead, *second[-2:]))
        target = (*ahead, first[-2], second[-1])
        batches = math.prod(ahead)
        self.values[node.output[0]] = (self.step("product", target, left=one, right=two, batches=batches, common=first[-1]), target)

    def on_matmulinteger(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        value, shape = self.centred(node, 0, 2)
        matrix = self.known[node.input[1]]
        zero = self.known[node.input[3]] if len(node.input) > 3 and node.input[3] else np.zeros((), np.int32)
        tensor = self.file.blocks(node.input[1], "int8", *self.codes(node.input[1], matrix.T, zero, np.ones(()), 0))
        self.values[node.output[0]] = (self.matmul(value, shape, tensor, *matrix.shape), (*shape[:-1], matrix.shape[1]))

    def on_matmulnbits(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        columns, rows, bits, size = own["K"], own["N"], own.get("bits", 4), own["block_size"]
        if bits not in (4, 8) or size not in (32, 64):
            raise Refused(f"the format has no blocks of {size} weights with {bits} bits")
        packed = self.known[node.input[1]].reshape(rows, -1, size * bits // 8)
        blocks = packed.shape[1]
        codes = packed if bits == 8 else np.stack([packed & 15, packed >> 4], axis=-1)
        codes = codes.reshape(rows, blocks * size)[:, :columns]
        scales = self.known[node.input[2]].reshape(rows, blocks).astype(np.float32)
        if len(node.input) > 3 and node.input[3]:
            zeros = self.known[node.input[3]].reshape(rows, -1)
            zeros = zeros if bits == 8 else np.stack([zeros & 15, zeros >> 4], axis=-1).reshape(rows, -1)[:, :blocks]
        else:
            zeros = np.full((rows, blocks), 1 << (bits - 1))
        precision = f"int{bits}" + ("-32" if size == 32 else "")
        tensor = self.file.blocks(node.input[1], precision, codes, scales, zeros)
        result = (self.matmul(value, shape, tensor, columns, rows), (*shape[:-1], rows))
        self.values[node.output[0]] = self.biased(result, node, 5, -1)

    def on_gemm(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        matrix = self.known[node.input[1]]
        if own.get("transA", 0) or own.get("alpha", 1.0) != 1.0 or own.get("beta", 1.0) != 1.0:
            raise Refused("it scales or turns its input")
        matrix = matrix.T if own.get("transB", 0) else matrix
        tensor = self.file.matrix(node.input[1], matrix.T)
        result = (self.matmul(value, shape, tensor, *matrix.shape), (*shape[:-1], matrix.shape[1]))
        self.values[node.output[0]] = self.biased(result, node, 2, -1)

    def on_softmax(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        if own.get("axis", -1) % len(shape) != len(shape) - 1:
            raise Refused("it does not work along the last axis")
        self.values[node.output[0]] = (self.step("softmax", shape, source=value), shape)

    def normalised(self, value: int, shape: Shape, last: int, epsilon: float) -> int:
        """Each run of `last` numbers with a mean of 0 and a variance of 1."""
        return self.step("normalise", shape, source=value, length=last, epsilon=epsilon)

    def on_layernormalization(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        axis = own.get("axis", -1) % len(shape)
        result = (self.normalised(value, shape, math.prod(shape[axis:]), own.get("epsilon", 1e-5)), shape)
        result = self.combine("multiply", [result, self.value(node.input[1])])
        if len(node.input) > 2 and node.input[2]:
            result = self.combine("add", [result, self.value(node.input[2])])
        self.values[node.output[0]] = result

    def scaled(self, result: tuple[int, Shape], factor: Array, added: Array, name: str) -> tuple[int, Shape]:
        """Each channel times a factor plus a number."""
        aligned = (1, len(factor), *[1] * (len(result[1]) - 2))
        result = self.combine("multiply", [result, (self.constant(name, factor.reshape(aligned)), aligned)])
        return self.combine("add", [result, (self.constant(name, added.reshape(aligned)), aligned)])

    def on_instancenormalization(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        result = (self.normalised(value, shape, math.prod(shape[2:]), own.get("epsilon", 1e-5)), shape)
        self.values[node.output[0]] = self.scaled(result, self.known[node.input[1]], self.known[node.input[2]], node.name)

    def on_batchnormalization(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        scale, bias, mean, variance = (self.known[name].astype(np.float64) for name in node.input[1:5])
        factor = scale / np.sqrt(variance + own.get("epsilon", 1e-5))
        self.values[node.output[0]] = self.scaled(self.value(node.input[0]), factor, bias - mean * factor, node.name)

    def on_globalaveragepool(self, node: onnx.NodeProto, _: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        size = math.prod(shape[2:])
        target = (*shape[:2], *[1] * (len(shape) - 2))
        self.values[node.output[0]] = (self.step("mean", target, source=value, length=size), target)

    def on_maxpool(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        (high, wide), (down, across) = own["kernel_shape"], own.get("strides", [1, 1])
        batch, channels, height, width = shape
        exact = [high, wide] == [down, across] and height % high == 0 and width % wide == 0
        if not exact or any(own.get("pads", [0])) or own.get("dilations", [1, 1]) != [1, 1] or len(node.output) > 1:
            raise Refused("its windows overlap or leave a border")
        target = (batch, channels, height // high, width // wide)
        steps = strides(shape)
        parts = [(self.view(value, shape, target, y * width + x, [steps[0], steps[1], width * high, wide]), target) for y in range(high) for x in range(wide)]
        self.values[node.output[0]] = self.combine("largest", parts)

    def on_resize(self, node: onnx.NodeProto, own: dict[str, Any]) -> None:
        value, shape = self.value(node.input[0])
        given = [self.known[name] if name and self.known[name].size else None for name in node.input[1:]] + [None] * 3
        sizes = given[2] if given[2] is not None else None
        factors = given[1]
        if sizes is None:
            assert factors is not None
            target = [int(math.floor(side * float(factor))) for side, factor in zip(shape, factors)]
        else:
            target = [int(side) for side in sizes]
        mode = own.get("mode", b"nearest").decode()
        rule = own.get("coordinate_transformation_mode", b"half_pixel").decode()
        for axis, side in enumerate(target):
            if side == shape[axis]:
                continue
            factor = float(factors[axis]) if factors is not None and sizes is None else side / shape[axis]
            taps, weights = sampling(shape[axis], side, factor, mode, rule, own)
            if taps.shape[1] == 1:
                front, back = math.prod(shape[:axis]), math.prod(shape[axis + 1 :])
                resized = (*shape[:axis], side, *shape[axis + 1 :])
                value = self.step("pick", resized, source=value, before=front, side=shape[axis], after=back, indices=[int(tap) for tap in taps[:, 0]])
                shape = resized
            else:
                value, shape = self.blend(value, shape, axis, taps, weights)
        self.values[node.output[0]] = (value, shape)


def sampling(side: int, target: int, factor: float, mode: str, rule: str, own: dict[str, Any]) -> tuple[Array, Array]:
    """The places that each place of a resized axis takes from, and their weights."""
    places = np.arange(target, dtype=np.float64)
    if rule == "align_corners":
        at = places * (side - 1) / (target - 1) if target > 1 else places * 0
    elif rule == "asymmetric":
        at = places / factor
    elif rule in ("half_pixel", "pytorch_half_pixel"):
        at = (places + 0.5) / factor - 0.5
        if rule == "pytorch_half_pixel" and target == 1:
            at = places * 0
    else:
        raise Refused(f"it places its samples by {rule}")
    if mode == "nearest":
        how = own.get("nearest_mode", b"round_prefer_floor").decode()
        found = {"floor": np.floor(at), "ceil": np.ceil(at), "round_prefer_floor": np.ceil(at - 0.5), "round_prefer_ceil": np.floor(at + 0.5)}[how]
        return np.clip(found, 0, side - 1).astype(int)[:, None], np.ones((target, 1))
    low = np.floor(at)
    part = at - low
    if mode == "linear":
        # A sample beyond the border has the value of the border.
        at = np.clip(at, 0, side - 1)
        low = np.floor(at)
        part = at - low
        taps, weights = np.stack([low, low + 1], 1), np.stack([1 - part, part], 1)
    elif mode == "cubic" and not own.get("exclude_outside", 0):
        bend = own.get("cubic_coeff_a", -0.75)
        near = lambda x: ((bend + 2) * x - (bend + 3)) * x * x + 1
        far = lambda x: ((bend * x - 5 * bend) * x + 8 * bend) * x - 4 * bend
        taps = np.stack([low - 1, low, low + 1, low + 2], 1)
        weights = np.stack([far(part + 1), near(part), near(1 - part), far(2 - part)], 1)
    else:
        raise Refused(f"it samples by {mode}")
    return np.clip(taps, 0, side - 1).astype(int), weights


def pruned(graph: dict[str, Any]) -> None:
    """Removes the steps whose values nothing reads, and numbers the rest from 0."""
    def read(step: Step) -> list[int]:
        return [step[key] for key in ("source", "index", "left", "right", "extent") if key in step] + step.get("sources", [])

    wanted = {output["value"] for output in graph["outputs"]}
    kept = []
    for step in reversed(graph["steps"]):
        if step["to"] in wanted:
            wanted.update(read(step))
            kept.append(step)
    names = {item["value"]: index for index, item in enumerate(graph["inputs"])}
    graph["steps"] = kept[::-1]
    for step in graph["steps"]:
        for key in ("source", "index", "left", "right", "extent"):
            if key in step:
                step[key] = names[step[key]]
        if "sources" in step:
            step["sources"] = [names[value] for value in step["sources"]]
        names[step["to"]] = step["to"] = len(names)
    for item in [*graph["inputs"], *graph["outputs"]]:
        item["value"] = names[item["value"]]


def convert(path: Path, sizes: list[dict[str, Shape]], quantised: bool = True) -> tuple[bytes, list[dict[str, Any]]]:
    """The converted file of a published graph, and its steps for each of the given sizes of its inputs."""
    model = onnx.load(str(path))
    file = File(quantised)
    graphs = []
    for own in sizes:
        lowered = Lowering(model, own, file)
        graph = {"inputs": lowered.inputs, "outputs": lowered.outputs, "steps": lowered.steps}
        pruned(graph)
        graphs.append(graph)
    used = {step["tensor"] for graph in graphs for step in graph["steps"] if "tensor" in step}
    file.tensors = [item for item in file.tensors if item[0]["name"] in used]
    return file.encode(graphs), graphs


# --- the weights of the component table ---------------------------------------------

# The clicks for which the decoder of SAM 2.1 tiny has steps, as crates/orchestrator/src/adapters.rs states.
CLICKS_MAX = 16
# The thresholds `store_chunk_max` and `tile_min` of configs/limits.json.
STORE_CHUNK, TILE = 4 << 20, 16 << 20
# The sizes of the inputs of the published graphs.
SIZES: dict[str, Shape] = {
    "pixel_values": (1, 3, 1024, 1024),
    "input_image": (1, 3, 1024, 1024),
    "image": (1, 3, 512, 512),
    "features": (8192, 120),
    "image_embeddings.0": (1, 32, 256, 256),
    "image_embeddings.1": (1, 64, 128, 128),
    "image_embeddings.2": (1, 256, 64, 64),
}


def recipe(name: str, sizes: dict[str, Shape]) -> list[tuple[str, str, list[dict[str, Shape]]]]:
    """The graphs of a weight in the order in which its component loads them, each with the name of its converted file and the sizes of its inputs. Where `sizes` gives none for the clicks, there are steps for each number of them."""
    seen = {key: sizes[key] for key in sizes if key.startswith("image_embeddings.")}
    if name.startswith("sam2.1-tiny-"):
        form = name.removeprefix("sam2.1-tiny-")
        counts = [sizes["input_points"][2]] if "input_points" in sizes else range(1, CLICKS_MAX + 1)
        clicks = [{"input_points": (1, 1, count, 2), "input_labels": (1, 1, count), "input_boxes": (1, 0, 4), **seen} for count in counts]
        return [(f"vision_encoder_{form}.onnx", "encoder", [{"pixel_values": sizes["pixel_values"]}]), (f"prompt_encoder_mask_decoder_{form}.onnx", "decoder", clicks)]
    known: dict[str, list[tuple[str, str, str]]] = {
        "ormbg": [("model_int8.onnx", "model", "pixel_values")],
        "birefnet-lite": [("model_fp16.onnx", "model", "input_image")],
        "triposr": [("triplane_q8.onnx", "triplane", "image"), ("decoder.onnx", "decoder", "features")],
    }
    if name not in known:
        raise Refused(f"{name} is published without an operator graph, so nothing says how to compute it")
    return [(path, part, [{port: sizes[port]}]) for path, part, port in known[name]]


def peak(graph: dict[str, Any], tile: int = TILE) -> int:
    """The bytes that a run holds at most, by the rule of `Graph::peak` in crates/orchestrator/src/graph.rs."""
    moves = {"fill", "constant", "view", "join", "pick", "look-up"}

    def read(step: Step) -> list[int]:
        return [step[key] for key in ("source", "index", "left", "right", "extent") if key in step] + step.get("sources", [])

    sizes = [math.prod(item["shape"]) * 4 for item in [*graph["inputs"], *graph["steps"]]]
    kept = {item["value"] for item in graph["outputs"]}
    last = {value: at for at, step in enumerate(graph["steps"]) for value in read(step) if value not in kept}
    held = sum(sizes[: len(graph["inputs"])])
    most = held
    for at, step in enumerate(graph["steps"]):
        held += sizes[step["to"]]
        copies = 0 if step["op"] in moves else min(max((sizes[value] for value in read(step)), default=0), 2 * tile) + sizes[step["to"]] + 8 * tile
        most = max(most, held + copies)
        held -= sum(sizes[value] for value in set(read(step)) if last.get(value) == at)
    return most


def forms(name: str, files: dict[str, Path], sizes: dict[str, Shape]) -> list[dict[str, Any]]:
    """A weight of the table in each precision that the governor can choose, the published one first. `files` are the published ones by their paths. Each form names its files with their content and the digests of the store's chunks."""
    made: list[dict[str, Any]] = []
    for quantised in (True, False):
        converted: list[tuple[str, bytes]] = []
        own, precisions = 0, set()
        with tempfile.TemporaryDirectory() as folder:
            # The tensors beside a graph are named from its own folder, and ONNX follows no link to them.
            for path, source in files.items():
                shutil.copyfile(source, Path(folder, Path(path).name))
            for path, part, inputs in recipe(name, sizes):
                content, graphs = convert(Path(folder, Path(path).name), inputs, quantised)
                table = json.loads(content[12 : 12 + struct.unpack("<I", content[8:12])[0]])
                precisions |= {tensor["precision"] for tensor in table}
                converted.append((part, content))
                own = max(own, *(peak(graph) for graph in graphs))
        precision = next((kind for kind in ("int4", "int8") if any(item.startswith(kind) for item in precisions)), "fp16")
        if any(form["precision"] == precision for form in made):
            break
        listed = []
        for part, content in converted:
            chunks = [hashlib.sha256(content[at : at + STORE_CHUNK]).hexdigest() for at in range(0, len(content), STORE_CHUNK)]
            listed.append({"identifier": f"{name}/{part}@{precision}", "path": f"{name}-{part}-{precision}.p2sw", "chunks": chunks, "content": content})
        made.append({"precision": precision, "weights": [file["identifier"] for file in listed], "peak": own, "files": listed})
    return made


def variants(sizes: list[tuple[str, Shape]]) -> list[dict[str, Shape]]:
    """The sizes of the inputs for each graph. An input that is named several times has another size in each, and one that is named once the same in all."""
    named: dict[str, list[Shape]] = {}
    for name, shape in sizes:
        named.setdefault(name, []).append(shape)
    count = max((len(shapes) for shapes in named.values()), default=1)
    if any(len(shapes) not in (1, count) for shapes in named.values()):
        raise Refused("the inputs have different numbers of sizes")
    return [{name: shapes[index if len(shapes) > 1 else 0] for name, shapes in named.items()} for index in range(count)]


def size(text: str) -> tuple[str, Shape]:
    """Reads NAME=1x3x64x64."""
    name, _, sides = text.partition("=")
    return name, tuple(int(side) for side in sides.split("x") if side)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("graph", type=Path, help="the published ONNX file")
    parser.add_argument("output", type=Path, help="the converted file")
    parser.add_argument("--size", type=size, action="append", default=[], metavar="NAME=1x3x64x64", help="the size of an input. A further size of the same input adds a graph for it")
    parser.add_argument("--fp16", action="store_true", help="write quantised tensors in FP16")
    arguments = parser.parse_args()
    try:
        content, _ = convert(arguments.graph, variants(arguments.size), not arguments.fp16)
    except Refused as refusal:
        print(f"{arguments.graph.name}: {refusal}", file=sys.stderr)
        return 1
    arguments.output.write_bytes(content)
    return 0


if __name__ == "__main__":
    sys.exit(main())
