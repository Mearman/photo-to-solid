"""Write mock checkpoints for the suite `runtime`: `make_mocks.py OUT`.

They have the networks and the format of the custom models, with narrow layers and no training. A mock decoder tells a known part: each place in the sequence has a row of its own, from which the last layer reads the score of every token. A token that the grammar bars always scores highest, so that a decoder without the mask would tell nothing valid. The mock generator gives a ball, whatever it sees.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import torch

import export_decoder
import export_field
import models
import parts
from parts import Blend, Circle, Extrusion, Path as Outline

# The scores of the token that is wanted, and of one that is barred.
WANTED, BARRED = 20.0, 40.0
SAMPLES = 512


def square(half: float, z: float) -> Outline:
    corners = [(half, -half, z), (half, half, z), (-half, half, z), (-half, -half, z)]
    return Outline((-half, -half, z), tuple((corner,) for corner in corners))


def known() -> list[int]:
    """A block of half the height of its sides with a hole through it."""
    block = Extrusion("union", (square(1.0, -0.5), Circle((0.0, 0.0, -0.5), 0.5)), (0.0, 0.0, 1.0), 1.0)
    return parts.tokens((block,))


def rounded() -> list[int]:
    """The same block, with one edge rounded."""
    return [*known()[:-1], *parts.feature_tokens(Blend("fillet", ((1.0, 1.0, 0.0),), 0.2)), parts.WORDS["end"]]


def empty(shape: models.Shape) -> models.CadDecoder:
    """A decoder whose layers add nothing."""
    network = models.CadDecoder(shape)
    with torch.no_grad():
        for name, own in network.named_parameters():
            if ".blocks." in f".{name}" and "eyes" not in name and name.endswith(("out.weight", "out.bias", "narrow.weight", "narrow.bias")):
                own.zero_()
        network.word.zero_()
        network.norm.weight.fill_(1.0)
        network.norm.bias.zero_()
        network.head.bias.zero_()
    return network.eval()


def telling(rows: list[int], longest: int, period: int | None = None) -> models.CadDecoder:
    """A decoder whose place N scores the token `rows[N + 1]` best among those that may stand there. With a period, the places from the first period on repeat the ones before them."""
    count = len(rows) - 1
    width = -(-(count + 1) // 8) * 8
    shape = models.Shape("wireframe", 16, 1, 2, width, 1, 2, parts.VOCABULARY, longest)
    network = empty(shape)
    assert parts.valid(rows) or period is not None
    with torch.no_grad():
        network.place.zero_()
        network.head.weight.zero_()
        # Another start breaks any part, while padding would only be skipped.
        network.head.bias[parts.WORDS["start"]] = BARRED
        # The normalisation of a row with a single 1 gives it a number near the root of the width.
        size = width**0.5
        for at in range(count):
            network.head.weight[rows[at + 1], at] = WANTED / size
        for place in range(longest):
            row = place if period is None or place < count else count - period + (place - count) % period
            network.place[place, min(row, width - 1)] = 1.0
    return network


def mending() -> models.CadDecoder:
    """A decoder whose likeliest part has its hole across the edge, which no compiler takes, and which gives the middle a fair chance when it draws."""
    good = known()
    at = good.index(parts.WORDS["circle"]) + 1
    bad = [*good[:at], parts.place(0.9), *good[at + 1 :]]
    network = telling(bad, 64)
    with torch.no_grad():
        # Draws take the second token about as often as the first, and the likeliest is still the first.
        network.head.weight[good[at], at - 1] = network.head.weight[bad[at], at - 1] * 0.99
    return network


def endless(longest: int) -> models.CadDecoder:
    """A decoder that repeats a valid feature and never ends."""
    block = known()[1:-1]
    return telling([parts.WORDS["start"], *block, *block], longest, len(block))


def ball(radius: float) -> models.FieldGenerator:
    """A generator whose planes hold the squares of both coordinates, from which the last network makes a ball."""
    network = models.FieldGenerator(models.Shape("wireframe", 16, 1, 2, 16, 1, 2)).eval()
    side, spread = network.side, models.SPREAD
    along = (torch.arange(models.PLANE) + 0.5) / models.PLANE * 2 - 1
    squares = along[None] ** 2 + along[:, None] ** 2
    with torch.no_grad():
        for own in network.parameters():
            own.zero_()
        network.eyes.encoder.places.normal_(0, 0.02)
        # The planes are the same for every input, so the bias of the last layer tells a cell's place in its patch, and the queries that of the patch.
        cells = squares.reshape(side, spread, side, spread).permute(0, 2, 1, 3).reshape(side * side, spread * spread)
        left, sizes, right = torch.linalg.svd(cells, full_matrices=False)
        width = network.shape.width
        network.query[0] = (left * sizes).repeat(3, 1)[:, :width]
        network.norm = torch.nn.Identity()
        network.out.weight[: spread * spread, : spread * spread] = right.T
        # Each square of a coordinate stands in two planes.
        first, second, last = network.density[0], network.density[2], network.density[4]
        for plane in range(3):
            first.weight[0, plane * models.CHANNELS] = -1.0
        first.bias[0] = 100.0
        second.weight[0, 0], second.bias[0] = 1.0, 0.0
        last.weight[0, 0], last.bias[0] = 20.0, -20.0 * (100.0 - 2 * radius**2)
    return network


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="the folder of the files")
    given = parser.parse_args()
    given.out.mkdir(parents=True, exist_ok=True)
    torch.manual_seed(0)
    made = {
        "decoder-known": export_decoder.graphs(telling(known(), 64)),
        "decoder-rounded": export_decoder.graphs(telling(rounded(), 64)),
        "decoder-mending": export_decoder.graphs(mending()),
        "decoder-endless": export_decoder.graphs(endless(4608)),
        "generator-ball": export_field.graphs(ball(0.6), SAMPLES),
    }
    told: dict[str, object] = {"samples": SAMPLES}
    for name, graphs in made.items():
        for part, own in graphs.items():
            (given.out / f"{name}-{part}.p2sw").write_bytes(export_decoder.exported(*own, True))
        network = next(iter(graphs.values()))[0]
        shape = getattr(network, "network", None)
        told[name] = shape.shape.told() if shape is not None else {}
    (given.out / "mocks.json").write_text(json.dumps(told, indent=1) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
