"""The suite `pipeline` of T-009: every stage of both phases in sequence from the commands in `training/`, on a tiny generated dataset with tiny networks."""

from __future__ import annotations

import contextlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from collections.abc import Iterator
from pathlib import Path
from typing import Any

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
TRAINING = ROOT / "training"
sys.path[:0] = [str(ROOT / "scripts"), str(TRAINING)]
import environment  # noqa: E402
import eval_custom_models as judge  # noqa: E402
import results  # noqa: E402

Json = dict[str, Any]
LIMITS = judge.read(judge.LIMITS)
BUILT = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release/examples"
# How many programs of each part of the generated set there are.
PROGRAMS = {"train": 48, "val": 16}
SEED = 7
# The networks of both phases, and one that teaches.
SIZES: Json = {"encoder": "dino", "encoder_width": 48, "encoder_depth": 1, "encoder_heads": 3, "width": 48, "depth": 1, "heads": 3}

WRITE_PROGRAMS = """
import json, sys
import pyarrow, pyarrow.parquet
rows = json.load(sys.stdin)
pyarrow.parquet.write_table(pyarrow.table({"uuid": [row[0] for row in rows], "cadquery_file": [row[1].encode() for row in rows]}), sys.argv[1])
"""
# A network with the layers of TripoSR and few numbers in each, for the field generator to learn from.
WRITE_TEACHER = """
import sys, torch
torch.manual_seed(7)
wide, deep, planes = 48, 32, 8
own, start = {}, "image_tokenizer.model."
def linear(name, given, made, bias=True):
    own[name + ".weight"] = torch.randn(made, given) / given ** 0.5
    if bias:
        own[name + ".bias"] = torch.zeros(made)
def norm(name, width):
    own[name + ".weight"], own[name + ".bias"] = torch.ones(width), torch.zeros(width)
own[start + "embeddings.patch_embeddings.projection.weight"] = torch.randn(wide, 3, 16, 16) / 28
own[start + "embeddings.patch_embeddings.projection.bias"] = torch.zeros(wide)
own[start + "embeddings.position_embeddings"] = torch.randn(1, 197, wide)
own[start + "embeddings.cls_token"] = torch.randn(1, 1, wide)
for at in range(12):
    name = f"{start}encoder.layer.{at}"
    for part in ("query", "key", "value"):
        linear(f"{name}.attention.attention.{part}", wide, wide)
    linear(name + ".attention.output.dense", wide, wide)
    linear(name + ".intermediate.dense", wide, wide)
    linear(name + ".output.dense", wide, wide)
    norm(name + ".layernorm_before", wide)
    norm(name + ".layernorm_after", wide)
norm(start + "layernorm", wide)
own["tokenizer.embeddings"] = torch.randn(3, deep, 32, 32)
norm("backbone.norm", deep)
linear("backbone.proj_in", deep, deep)
linear("backbone.proj_out", deep, deep)
for at in range(16):
    name = f"backbone.transformer_blocks.{at}"
    for part, memory in (("attn1", deep), ("attn2", wide)):
        linear(f"{name}.{part}.to_q", deep, deep, False)
        linear(f"{name}.{part}.to_k", memory, deep, False)
        linear(f"{name}.{part}.to_v", memory, deep, False)
        linear(f"{name}.{part}.to_out.0", deep, deep)
    for part in ("norm1", "norm2", "norm3"):
        norm(f"{name}.{part}", deep)
    linear(name + ".ff.net.0.proj", deep, 2 * deep)
    linear(name + ".ff.net.2", deep, deep)
own["post_processor.upsample.weight"] = torch.randn(deep, planes, 2, 2) / deep ** 0.5
own["post_processor.upsample.bias"] = torch.zeros(planes)
linear("decoder.layers.0", 3 * planes, 16)
linear("decoder.layers.2", 16, 4)
torch.save(own, sys.argv[1])
"""


def program(at: int, random: np.random.Generator) -> str:
    """A plate with a hole through it or a plain one, of chance sides."""
    wide, long, high = (round(float(random.uniform(low, 40)), 1) for low in (20, 20, 6))
    hole = f".faces('>Z').workplane().hole({round(min(wide, long) * float(random.uniform(0.2, 0.6)), 1)})" if at % 2 else ""
    return f"import cadquery as cq\nresult = cq.Workplane('XY').box({wide}, {long}, {high}){hole}\n"


def run(*command: str | Path, folder: Path = ROOT, given: str | None = None, variables: dict[str, str] | None = None) -> str:
    """What a command prints. What it says on its error stream is told only when it fails, since it would split the line on which the test runner gives the outcome."""
    ended = subprocess.run([*map(str, command)], cwd=folder, env=variables, input=given, capture_output=True, text=True)
    assert ended.returncode == 0, f"{command[1]} ended with {ended.returncode}:\n{ended.stderr}"
    return ended.stdout


class PipelineTest(unittest.TestCase):
    folder: Path
    prepare: str
    train: str

    @classmethod
    def setUpClass(cls) -> None:
        held = tempfile.TemporaryDirectory()
        cls.addClassCleanup(held.cleanup)
        cls.folder = Path(held.name)
        cls.prepare, cls.train = (str(environment.interpreter(name)) for name in ("prepare", "train"))
        for package, example in (("cad-testkit", "compile_parts"), ("recon-testkit", "run_weight")):
            subprocess.run(["cargo", "build", "--locked", "--release", "-p", package, "--example", example], cwd=ROOT, check=True)

    def command(self, python: str, script: str, *arguments: str | Path) -> None:
        # The processor gives the same numbers on every machine of the environment, and one thread for each job.
        variables = {**os.environ, "CUDA_VISIBLE_DEVICES": "", "PYTHONHASHSEED": "0"}
        run(python, TRAINING / script, *arguments, folder=self.folder, variables=variables)

    def write(self, name: str, config: Json) -> Path:
        path = self.folder / "runs" / f"{name}.json"
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps(config), encoding="utf-8")
        return path

    def log(self, run: str) -> Json:
        found: Json = json.loads((self.folder / "runs" / run / "log.json").read_text(encoding="utf-8"))
        return found

    def fell(self, run: str) -> None:
        """A run changed the weights and lowered the held-out loss."""
        log = self.log(run)
        before, after = results.total(log["before"]), results.total(log["after"])
        self.assertNotEqual(log["weights_before"], log["weights_after"])
        self.assertLessEqual(after, before * (1 - judge.limit(LIMITS, "train_gain_min")), run)

    @contextlib.contextmanager
    def stage(self, name: str) -> Iterator[None]:
        """Names the stage in the message of what fails in it."""
        try:
            yield
        except Exception as failure:
            failure.add_note(f"in the {name}")
            raise

    def prepared(self) -> Path:
        """The packs of both phases, made from programs in the form of the published set."""
        data, random = self.folder / "data", np.random.default_rng(SEED)
        for part, count in PROGRAMS.items():
            target = data / "z2c/data" / part / "0.parquet"
            target.parent.mkdir(parents=True)
            rows = [(f"{part}-{at}", program(at, random)) for at in range(count)]
            # What the representation lacks is dropped, and counted.
            rows.append((f"{part}-text", "import cadquery as cq\nresult = cq.Workplane('XY').text('a', 10, 5)\n"))
            run(self.prepare, "-c", WRITE_PROGRAMS, target, given=json.dumps(rows))
        self.command(self.prepare, "prepare.py", data, BUILT / "compile_parts", "--no-fetch", "--jobs", "2")
        told = results.tally(sorted((data / "parts").glob("*.report")))
        self.assertEqual((told["programs"], told["unsupported"]), (sum(PROGRAMS.values()) + len(PROGRAMS), len(PROGRAMS)))
        self.assertEqual(sum(told["operations"].values()), len(PROGRAMS))
        self.assertGreater(told["kept"], 0)
        (data / "triposr").mkdir()
        run(self.train, "-c", WRITE_TEACHER, data / "triposr/model.ckpt")
        return data

    def loaded(self, name: str) -> None:
        """The runtime of the application runs each file of a quantised checkpoint, whose products read 4 bits."""
        checkpoints = self.folder / "checkpoints"
        for path in results.files(name, checkpoints):
            _, tensors, _ = results.opened(path)
            self.assertEqual({tensor["precision"] for tensor in tensors if tensor["multiplied"]} - judge.FOUR_BITS, set(), path.name)
        with tempfile.TemporaryDirectory() as folder:
            for tensor, shape in (("image", (1, 3, 256, 256)), ("view", (1, 4))):
                Path(folder, f"{tensor}.shape").write_text(" ".join(map(str, shape)), encoding="utf-8")
                Path(folder, f"{tensor}.f32").write_bytes(np.full(shape, 0.5, "<f4").tobytes())
            run(BUILT / "run_weight", results.files(name, checkpoints)[0], folder, "2")
            found = [np.fromfile(path, "<f4") for path in Path(folder).glob("*.out.f32")]
            self.assertTrue(found and all(own.size and np.isfinite(own).all() and own.any() for own in found))

    def traced(self, name: str, base: str) -> None:
        """The lineage beside a checkpoint names what its runs opened, and the files that judge it."""
        checkpoints = self.folder / "checkpoints"
        manifest = judge.read(checkpoints / f"{name}.lineage.json")
        own = results.CHECKPOINTS[name]
        _, log = results.lineage(name, results.logs_of(name, checkpoints), checkpoints)
        told = {"lineage": manifest, "phase": own.phase, "tier": own.tier, "kind": own.kind, "training": {"log": log}}
        self.assertEqual(judge.lineage_faults(told, None, judge.digest(judge.EVAL), judge.digest(judge.LIMITS)), [])
        self.assertEqual(manifest["datasets"], ["zero-to-cad-100k"])
        self.assertEqual(manifest["teachers"], [base])
        # The network by its definition and the file hold equally many numbers in the encoder.
        self.assertEqual(results.opened(results.files(name, checkpoints)[0])[2], manifest["encoder"])
        self.assertEqual(manifest["parent"], results.identity(results.files(str(own.parent), checkpoints)))
        # What is published says nothing about the machine that trained.
        for path in checkpoints.glob("*.json"):
            self.assertNotIn(str(self.folder), path.read_text(encoding="utf-8"), path.name)

    def barred(self, data: Path, phase: str) -> list[str]:
        """The object that is held out of a phase: the first of its packs."""
        rows = [row for path in sorted((data / results.PACKED[phase]).glob("train-*.json")) for row in judge.read(path)]
        return [str(rows[0]["uuid" if phase == "2" else "key"])]

    def kept_out(self, run: str, data: Path, phase: str) -> None:
        """What is published as seen by a run lacks the objects that were held out, and no other."""
        whole = {str(row[key]) for pattern in ("train-*.json", "val-*.json") for path in (data / results.PACKED[phase]).glob(pattern) for row in judge.read(path) for key in ("uuid", "key") if key in row}
        told, held = set(results.seen(run, self.folder / "checkpoints", data, phase)["objects"]), set(self.log(run)["config"]["held_out"])
        self.assertTrue(told and held <= whole)
        self.assertEqual(told & held, set())
        if phase == "2":
            self.assertEqual(whole - told, held)

    def test_every_stage(self) -> None:
        runs, checkpoints = self.folder / "runs", self.folder / "checkpoints"
        with self.stage("preparation"):
            data = self.prepared()
        with self.stage("distillation of the decoder"):
            shared: Json = {"seed": SEED, "held_out": self.barred(data, "3"), "workers": 0, "batch": 16, "rate": 2e-3}
            decoder: Json = {**shared, "data": str(data / "renders"), "shape": {**SIZES, "vocabulary": 0, "longest": 64}, "rendered": ["train-*"], "photographs": [], "photograph_share": 0.0, "checked": ["val-*"], "checked_parts": PROGRAMS["val"], "steps": 300}
            decoder["shape"]["vocabulary"] = int(run(self.train, "-c", "import parts; print(parts.VOCABULARY)", folder=TRAINING))
            self.command(self.train, "train_decoder.py", self.write("teacher", decoder), runs / "teacher")
            guided = {**decoder, "teacher": {"shape": decoder["shape"], "checkpoint": str(runs / "teacher/final.pt")}}
            self.command(self.train, "train_decoder.py", self.write("dino-mobile", guided), runs / "dino-mobile")
            # The other encoder has only to be written as it is defined.
            lined = {**decoder, "shape": {**decoder["shape"], "encoder": "wireframe"}, "teacher": guided["teacher"], "steps": 2}
            self.command(self.train, "train_decoder.py", self.write("wireframe-mobile", lined), runs / "wireframe-mobile")
            self.fell("teacher")
            self.fell("dino-mobile")
        with self.stage("reinforcement learning"):
            self.command(self.train, "reinforce.py", runs / "dino-mobile.json", runs / "dino-mobile/final.pt", BUILT / "compile_parts", runs / "dino-mobile-rl", "--steps", "320", "--jobs", "8", "--rate", "1e-3")
            log = self.log("dino-mobile-rl")
            self.assertNotEqual(log["weights_before"], log["weights_after"])
            self.assertGreater(log["separation"]["valid"], log["separation"]["invalid"])
            # A network this small first decodes nearly the same part for every job, so one token decides the reward of them all. Many drawn parts tell what the training raised.
            self.assertGreaterEqual(log["drawn_after"][0] - log["drawn_before"][0], judge.limit(LIMITS, "reward_gain_min"))
        with self.stage("distillation of the generator"):
            field: Json = {**shared, "held_out": self.barred(data, "2"), "data": str(data / "fields"), "shape": SIZES, "rendered": ["train-*"], "checked": ["val-*"], "checked_solids": PROGRAMS["val"], "places": 512, "batch": 8, "steps": 60, "teacher": str(data / "triposr/model.ckpt")}
            self.command(self.train, "train_field.py", self.write("field-mobile", field), runs / "field-mobile")
            self.fell("field-mobile")
        with self.stage("quantisation and lineage"):
            names = ["dino-mobile-fp16", "dino-mobile-int4", "dino-mobile-rl-fp16", "dino-mobile-rl-int4", "field-mobile-fp16", "field-mobile-int4", "wireframe-mobile-fp16", "wireframe-mobile-int4"]
            self.command(self.train, "collect.py", runs, checkpoints, *names)
            for name, teacher in (("dino-mobile-rl-int4", "photo-to-solid-cad-teacher"), ("wireframe-mobile-int4", "photo-to-solid-cad-teacher"), ("field-mobile-int4", "triposr-upstream")):
                self.traced(name, teacher)
                self.loaded(name)
            for name, phase in (("dino-mobile", "3"), ("dino-mobile-rl", "3"), ("field-mobile", "2")):
                self.kept_out(name, data, phase)


if __name__ == "__main__":
    unittest.main()
