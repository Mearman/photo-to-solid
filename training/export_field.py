"""Write a trained field generator in the project's weight format (`A-057`): `export_field.py CHECKPOINT NAME OUT`.

The generator becomes three files: the eye, which turns one image into its part of the memory, the painter, which gives the three planes, and the field, which scores places from their features. `--int4` works as in `export_decoder.py`.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import torch
from torch import Tensor, nn

import models
from export_decoder import exported, precisions

# The places that the last network scores at once, as crates/orchestrator/src/generator.rs states.
SAMPLES = 8192
Graph = tuple[nn.Module, tuple[Tensor, ...], list[str], list[str]]


class Eye(nn.Module):
    def __init__(self, network: models.FieldGenerator) -> None:
        super().__init__()
        self.eyes = network.eyes

    def forward(self, image: Tensor, view: Tensor) -> Tensor:
        return self.eyes.one(image) + (view @ self.eyes.view[:, 0])[:, None]


class Painter(nn.Module):
    def __init__(self, network: models.FieldGenerator) -> None:
        super().__init__()
        self.network = network

    def forward(self, memory: Tensor, unseen: Tensor) -> Tensor:
        return self.network.painted(memory, unseen)


class Field(nn.Module):
    def __init__(self, network: models.FieldGenerator) -> None:
        super().__init__()
        self.density = network.density

    def forward(self, features: Tensor) -> Tensor:
        # Three dimensions keep each layer a product with a stored matrix, which can be cut into blocks.
        return self.density(features[None])[0]


def graphs(network: models.FieldGenerator, samples: int = SAMPLES) -> dict[str, Graph]:
    places = models.PLACES * models.VIEWS
    return {
        "eye": (Eye(network), (torch.rand(1, 3, models.SIDE, models.SIDE), torch.eye(models.VIEWS)[:1]), ["image", "view"], ["memory"]),
        "painter": (Painter(network), (torch.zeros(1, places, network.shape.width), torch.zeros(1, 1, 1, places)), ["memory", "unseen"], ["planes"]),
        "field": (Field(network), (torch.zeros(samples, 3 * models.CHANNELS),), ["features"], ["score"]),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path, help="the result of a run")
    parser.add_argument("name", help="the start of the names of the files")
    parser.add_argument("out", type=Path, help="the folder of the files")
    parser.add_argument("--int4", action="store_true", help="store matrices in blocks of 4 bits")
    given = parser.parse_args()
    last = torch.load(given.checkpoint, weights_only=True, map_location="cpu")
    network = models.FieldGenerator(models.Shape(**last["shape"]))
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
