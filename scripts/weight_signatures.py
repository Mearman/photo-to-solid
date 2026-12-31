#!/usr/bin/env python3
"""Record what each published weight of the Phase 1 component table computes, and check the records (`A-030`).

For every weight, `tests/fixtures/weights/signatures/<name>.json` holds its operators with the attributes that choose a kernel, its inputs, and its outputs, read from the published files, which are fetched by the digests in the manifest for inspection only. The folder `<name>` beside it is for a synthetic network with the same operators and small random values, the inputs that it is run on, and the outputs that its own runtime gives.

`--write` writes the records and the synthetic networks again, and `--check` reads the published files and runs the synthetic networks again and compares. A weight whose published files hold no operator graph, or whose commercial terms are not cleared, cannot be recorded. Its record says which, and the check fails for it by name until a graph that may be used is published or exported and pinned.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path
from typing import Any

import numpy as np
import onnx
import onnx.numpy_helper

import build_dist
import convert_weight
import make_synthetic_weight
import slot_status
import verify_task

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
from tests.licence import bundles  # noqa: E402

SIGNATURES = ROOT / "tests/fixtures/weights/signatures"
TOLERANCES = ROOT / "configs/parity_tolerances.json"
LIMITS = ROOT / "configs/limits.json"
Record = dict[str, Any]

# Attributes that give sizes or small numbers, by which no kernel is chosen.
SIZES = {"K", "N", "epsilon", "momentum", "value", "training_mode", "keep_aspect_ratio_policy", "accuracy_level", "antialias", "exclude_outside", "extrapolation_value"}
# Operators that take any number of inputs, of which only the kinds matter.
VARIADIC = {"Concat", "Sum", "Max", "Min"}


def attribute(value: Any) -> Any:
    """An attribute as JSON holds it."""
    if isinstance(value, bytes):
        return value.decode()
    if isinstance(value, float):
        return round(value, 6)
    return [attribute(item) for item in value] if isinstance(value, (list, tuple)) or type(value).__name__.startswith("Repeated") else value


def operators(graph: onnx.GraphProto, outer: frozenset[str] = frozenset()) -> set[str]:
    """The operators of a graph as JSON texts, each with its attributes and which of its inputs the network computes (`v`) and which are constant (`c`)."""
    computed = set(outer) | {item.name for item in graph.input} - {item.name for item in graph.initializer}
    found = set()
    for node in graph.node:
        own: Record = {"operator": node.op_type}
        if node.domain:
            own["domain"] = node.domain
        listed = {}
        for item in node.attribute:
            if item.type == onnx.AttributeProto.GRAPH:
                found |= operators(item.g, frozenset(computed))
            elif item.type != onnx.AttributeProto.TENSOR and item.name not in SIZES and not item.name.startswith("value_"):
                listed[item.name] = attribute(onnx.helper.get_attribute_value(item))
        if listed:
            own["attributes"] = listed
        kinds = "".join("v" if name in computed else "c" if name else "-" for name in node.input)
        kinds = "".join(sorted(set(kinds))) if node.op_type in VARIADIC else kinds.rstrip("-")
        if kinds:
            own["inputs"] = kinds
        found.add(json.dumps(own, sort_keys=True))
        # The shape of a computed value is known once the sizes of the inputs are.
        if "v" in kinds and node.op_type != "Shape":
            computed |= set(node.output)
    return found


def ports(items: Any) -> list[Record]:
    """Inputs or outputs with their element types and shapes, in which a size that is not fixed keeps its name."""
    return [
        {
            "name": item.name,
            "element": onnx.TensorProto.DataType.Name(item.type.tensor_type.elem_type).lower(),
            "shape": [side.dim_param or side.dim_value for side in item.type.tensor_type.shape.dim],
        }
        for item in items
    ]


def signature(model: onnx.ModelProto) -> Record:
    """What a graph computes."""
    given = {item.name for item in model.graph.initializer}
    kinds = sorted({onnx.TensorProto.DataType.Name(item.data_type).lower() for item in model.graph.initializer})
    return {
        "inputs": ports(item for item in model.graph.input if item.name not in given),
        "outputs": ports(model.graph.output),
        "elements": kinds,
        "external": any(item.data_location == onnx.TensorProto.EXTERNAL for item in model.graph.initializer),
        "opsets": {item.domain or "ai.onnx": item.version for item in model.opset_import},
        "operators": [json.loads(text) for text in sorted(operators(model.graph))],
    }


# --- the published files ------------------------------------------------------


def table() -> list[str]:
    """The names of the weights in the component table."""
    return [name for _, weights in slot_status.SLOTS.values() for name in weights]


def published(entry: Record, cache: Path) -> dict[str, Path]:
    """The files of an entry, fetched by address and checked against the manifest's digests. Of a file beside a graph only the graph is read, but a digest is checked for each."""
    base = str(entry["source"]).replace("/tree/", "/resolve/")
    # The files of a component inside a shared repository are named from its root.
    base = re.sub(r"(/resolve/[0-9a-f]{40}).*", r"\1", base)
    found = {}
    for file in entry["files"]:
        path = cache / file["sha256"]
        if not path.is_file():
            path.parent.mkdir(parents=True, exist_ok=True)
            part = path.with_suffix(".part")
            request = urllib.request.Request(f"{base}/{file['path']}", headers={"User-Agent": "weight-signatures"})
            with urllib.request.urlopen(request, timeout=300) as answer, part.open("wb") as target:
                while block := answer.read(1 << 20):
                    target.write(block)
            part.replace(path)
        digest = hashlib.sha256()
        with path.open("rb") as source:
            while block := source.read(1 << 20):
                digest.update(block)
        if digest.hexdigest() != file["sha256"]:
            path.unlink()
            raise SystemExit(f"{entry['name']}: {file['path']} has another digest than the manifest pins")
        found[file["path"]] = path
    return found


def graphs(files: dict[str, Path]) -> dict[str, onnx.ModelProto]:
    """The operator graphs among published files, without their tensors."""
    return {Path(path).stem: onnx.load(str(own), load_external_data=False) for path, own in files.items() if path.endswith(".onnx")}


def record(name: str, entry: Record, cache: Path) -> Record:
    """The record of a weight. One without an operator graph says what its files are."""
    # A graph made with the publisher's code derives from it, so a weight whose commercial terms are not cleared gets none (`A-034`).
    if slot_status.verdict(entry, "commercial") != "cleared":
        term = entry["clearance"]["commercial"].get("term", "nothing states them")
        return {"name": name, "source": entry["source"], "graphs": {}, "blocked": f"its commercial terms are not cleared, so no operator graph may be made with its publisher's code: {term}"}
    # A pack or a checkpoint is judged by the names of its files, which the manifest pins, so it is not fetched.
    if not any(file["path"].endswith(".onnx") for file in entry["files"]):
        kinds = sorted({Path(file["path"]).suffix for file in entry["files"]})
        return {
            "name": name,
            "source": entry["source"],
            "graphs": {},
            "blocked": f"the published files ({', '.join(kinds)}) hold tensors and no operator graph",
        }
    found = graphs(published(entry, cache))
    return {"name": name, "source": entry["source"], "graphs": {key: signature(model) for key, model in sorted(found.items())}}


# --- the synthetic networks ----------------------------------------------------


def outputs(folder: Path, graph: str) -> dict[str, np.ndarray[Any, Any]]:
    """What ONNX Runtime gives for a synthetic network on its stored inputs."""
    import onnxruntime

    options = onnxruntime.SessionOptions()
    options.intra_op_num_threads = 1
    # The runtime computes each operator as the published graph names it.
    options.graph_optimization_level = onnxruntime.GraphOptimizationLevel.ORT_DISABLE_ALL
    session = onnxruntime.InferenceSession(str(folder / f"{graph}.onnx"), options, providers=["CPUExecutionProvider"])
    given = {}
    for item in session.get_inputs():
        kind = np.int64 if "int64" in item.type else np.float32
        shape = [int(side) for side in item.shape]
        path = folder / f"{graph}.{item.name}.in.f32"
        given[item.name] = np.fromfile(path, "<f4").reshape(shape).astype(kind) if path.is_file() else np.zeros(shape, kind)
    return dict(zip([item.name for item in session.get_outputs()], session.run(None, given)))


def deviation(own: np.ndarray[Any, Any], other: np.ndarray[Any, Any]) -> float:
    """The root-mean-square difference as a share of the stored root mean square."""
    if own.shape != other.shape or not np.isfinite(own).all():
        return float("inf")
    size = float(np.sqrt(np.mean(np.square(other.astype(np.float64)))))
    return float(np.sqrt(np.mean(np.square(own.astype(np.float64) - other)))) / size if size else float("inf")


def check_synthetic(name: str, stored: Record) -> list[str]:
    """What is wrong with the synthetic network of a weight."""
    tolerance = json.loads(TOLERANCES.read_text(encoding="utf-8"))["tensor_outputs"]["values"]["FP32"]["value"]
    folder, wrong = SIGNATURES / name, []
    for graph, own in stored["graphs"].items():
        path = folder / f"{graph}.onnx"
        if not path.is_file():
            wrong.append(f"{name}: there is no synthetic network for {graph}")
            continue
        made = operators(onnx.load(str(path), load_external_data=False).graph)
        for wanted in own["operators"]:
            if json.dumps(wanted, sort_keys=True) not in made:
                wrong.append(f"{name}: the synthetic {graph} lacks {json.dumps(wanted, sort_keys=True)}")
        for output, values in outputs(folder, graph).items():
            kept = np.fromfile(folder / f"{graph}.{output}.out.f32", "<f4")
            far = deviation(values.reshape(-1), kept)
            if not far <= tolerance:
                wrong.append(f"{name}: {output} of the synthetic {graph} is {far:.2e} from the stored one")
    return wrong


def synthetic_forms(name: str, folder: Path) -> list[Record]:
    """The converted forms of a synthetic network, made as those of its weight are."""
    own = make_synthetic_weight
    return convert_weight.forms(name, {path.name: path for path in folder.glob("*.onnx*")}, {**own.INPUTS, **own.OUTPUTS})


def check_converted(name: str) -> list[str]:
    """The stored converted files of a synthetic network that the conversion does not give now."""
    folder = SIGNATURES / name
    made = {file["path"]: file["content"] for form in synthetic_forms(name, folder) for file in form["files"]}
    stored = {path.name: path.read_bytes() for path in folder.glob("*.p2sw")}
    return [f"{name}: {path} is not what the conversion gives" for path in sorted({*made, *stored}) if made.get(path) != stored.get(path)]


def from_published(cache: Path) -> list[str]:
    """Every difference between the stored records and what the published files and runtimes give now."""
    by_name = {str(entry["name"]): entry for entry in slot_status.entries(slot_status.MANIFEST)}
    wrong = []
    for name in table():
        path = SIGNATURES / f"{name}.json"
        if not path.is_file():
            wrong.append(f"{name}: there is no record")
            continue
        stored = json.loads(path.read_text(encoding="utf-8"))
        if stored != record(name, by_name[name], cache):
            wrong.append(f"{name}: the record is not what the published files give")
        if "blocked" in stored:
            wrong.append(f"{name}: {stored['blocked']}, so neither a signature nor a synthetic network can be made")
            continue
        wrong += check_synthetic(name, stored)
        wrong += check_converted(name)
    return wrong


def anchored(converted: list[Record]) -> dict[str, list[str]]:
    """The digests of the store's chunks of each converted file, computed from its content."""
    chunk = json.loads(LIMITS.read_text(encoding="utf-8"))["store_chunk_max"]["value"]
    digests = {}
    for form in converted:
        for file in form["files"]:
            content = file["content"]
            digests[file["identifier"]] = [hashlib.sha256(content[at : at + chunk]).hexdigest() for at in range(0, len(content), chunk)]
    return digests


def pinned(converted: list[Record]) -> list[Record]:
    """The forms as an entry of the manifest pins them."""
    return [{**form, "files": [{"identifier": file["identifier"], "sha256": hashlib.sha256(file["content"]).hexdigest(), "chunks": file["chunks"]} for file in form["files"]]} for form in converted]


def beyond_fp16(name: str) -> bool:
    """Whether the conversion refuses a copy of a synthetic network in which one real number lies beyond the range of FP16."""
    with tempfile.TemporaryDirectory() as place:
        folder = Path(place, name)
        shutil.copytree(SIGNATURES / name, folder)
        path = next(folder.glob("*.onnx"))
        model = onnx.load(str(path))
        kernel = next(item for item in model.graph.initializer if item.data_type == onnx.TensorProto.FLOAT and len(item.dims) == 4 and item.dims[0] > 1)
        values = onnx.numpy_helper.to_array(kernel).copy()
        values.reshape(-1)[0] = 70000.0
        kernel.CopyFrom(onnx.numpy_helper.from_array(values, kernel.name))
        path.write_bytes(model.SerializeToString())
        try:
            synthetic_forms(name, folder)
        except convert_weight.Refused as refusal:
            return "FP16 range" in str(refusal)
    return False


def trust_anchor(cache: Path) -> list[str]:
    """Every difference between the anchors of the bundles and the chunk digests of files that are converted again."""
    listed, report = slot_status.entries(slot_status.MANIFEST), slot_status.read_report(slot_status.REPORT)
    by_name = {str(entry["name"]): entry for entry in listed}
    expected: dict[str, list[str]] = {}
    for name, (status, _) in slot_status.wanted(listed, report).items():
        if status == "shipped":
            expected |= anchored(convert_weight.forms(name, published(by_name[name], cache), convert_weight.SIZES))
    wrong = []
    for target in bundles.TARGETS:
        try:
            folder = bundles.bundle(target)
        except (OSError, ValueError, verify_task.Refused, subprocess.CalledProcessError) as error:
            wrong.append(f"{target}: there is no bundle to compare: {error}")
            continue
        found = json.loads((folder / build_dist.ANCHOR).read_text(encoding="utf-8"))["weights"]
        if found != expected:
            wrong.append(f"{target}: the anchor differs in {sorted(name for name in {*found, *expected} if found.get(name) != expected.get(name))}")
    # A synthetic weight that is marked as cleared and kept goes the same way, so that the anchor is proven while no weight ships.
    name, slot = "ormbg", "automatic-masking"
    converted = synthetic_forms(name, SIGNATURES / name)
    cleared = {part: {"verdict": "cleared"} for part in ("territory", "commercial")}
    lineage = {"bases": {"none": "It is generated."}, "teachers": {"none": "It is generated."}, "datasets": []}
    entry: Record = {"name": name, "kind": "weight", "clearance": cleared, "lineage": lineage, "converted": pinned(converted)}
    scores = {"slots": {slot: {"components": {slot_status.SLOTS[slot][0]: {"score": 0.0}, name: {"score": 1.0}}}}}
    with tempfile.TemporaryDirectory() as folder:
        build_dist.write_slots([entry], scores, Path(folder))
        found = json.loads(Path(folder, build_dist.ANCHOR).read_text(encoding="utf-8"))["weights"]
        shipped = [weight["id"] for weight in json.loads(Path(folder, build_dist.SLOTS).read_text(encoding="utf-8"))["shipped"]]
    if shipped != [name] or not found or found != anchored(converted):
        wrong.append("the anchor of a synthetic weight that is cleared and kept is not that of its converted files")
    if not beyond_fp16(name):
        wrong.append("the conversion takes a value beyond the FP16 range")
    return wrong


def write(cache: Path) -> None:
    """Writes every record again."""
    by_name = {str(entry["name"]): entry for entry in slot_status.entries(slot_status.MANIFEST)}
    SIGNATURES.mkdir(parents=True, exist_ok=True)
    for name in table():
        own = record(name, by_name[name], cache)
        (SIGNATURES / f"{name}.json").write_text(json.dumps(own, indent=1, sort_keys=True) + "\n", encoding="utf-8")
        if not own["graphs"]:
            continue
        make_synthetic_weight.write(SIGNATURES / name, name, own["graphs"], outputs)
        for form in synthetic_forms(name, SIGNATURES / name):
            for file in form["files"]:
                (SIGNATURES / name / file["path"]).write_bytes(file["content"])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    default = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "photo-to-solid/published"
    parser.add_argument("--cache", type=Path, default=default, help="where published files are kept between runs")
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--write", action="store_true")
    arguments = parser.parse_args()
    if arguments.write:
        write(arguments.cache)
        return 0
    only = os.environ.get("PHOTO_TO_SOLID_ONLY")
    failed = False
    for test, run in (("from_published", lambda: from_published(arguments.cache)), ("trust_anchor", lambda: trust_anchor(arguments.cache))):
        if only not in (None, f"signatures::{test}"):
            continue
        wrong = run()
        print("\n".join(wrong), file=sys.stderr)
        print(f"test signatures::{test} ... {'FAILED' if wrong else 'ok'}", flush=True)
        failed |= bool(wrong)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
