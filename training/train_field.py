"""Train the field generator of Phase 2: `train_field.py CONFIG RUN`.

The field stands in the frame of the first view: its axes run to the right, down, and into the scene, its middle is that of the object as the view sees it, and the side of the cut-out image is `1 / REACH` of its cube. It learns from places that the solid holds or not, and for a share of each batch also from the field of TripoSR, which is first scaled and moved in depth as it fits the solid best, since one photograph shows neither. A run continues from its last checkpoint, and logs as `train_decoder.py` does.
"""

from __future__ import annotations

import argparse
import json
import sys
import zlib
from pathlib import Path
from typing import Any

import numpy as np
import torch
from torch import Tensor
from torch.utils.data import DataLoader, Dataset, RandomSampler

import data
import models
import triposr
from packs import AROUND, NEAR, packs
from train_decoder import begun, digest, fingerprint, rate

Json = dict[str, Any]
REACH = 1.6
STORED, TOLD = 1000, 100
# The share of a batch that the teacher sees too, and what its field counts there.
GUIDED, FOLLOWED = 0.125, 0.25
SCALES, SHIFTS = (0.55, 0.7, 0.85, 1.0), (-0.3, 0.0, 0.3)


class Solids(Dataset[tuple[Tensor, ...]]):
    """Jobs of one to four views, with places in the frame of the first view and whether each is inside."""

    def __init__(self, folder: Path, patterns: list[str], barred: set[str], places: int, each: int | None = None, views: int | None = None) -> None:
        self.packs = [pack for pattern in patterns for pack in packs(folder, pattern)]
        self.rows = [(pack, at) for pack in self.packs for at in [at for at, row in enumerate(pack.rows) if row["uuid"] not in barred][:each]]
        self.places, self.views = places, views

    def __len__(self) -> int:
        return len(self.rows)

    def __getitem__(self, at: int) -> tuple[Tensor, ...]:
        random = np.random.default_rng(at if self.views is not None else torch.randint(2**31, (2,)).tolist())
        pack, place = self.rows[at]
        row = pack.rows[place]
        count = self.views or int(random.integers(1, models.VIEWS + 1))
        start = 4 * int(random.integers(len(row["turns"]) // 4))
        views = [int(start + own) for own in (range(count) if self.views is not None else random.permutation(4)[:count])]
        images = np.zeros((models.VIEWS, models.SIDE, models.SIDE, 4), np.uint8)
        for index, view in enumerate(views):
            own = np.frombuffer(zlib.decompress(pack.read(place, f"image-{view}")), np.uint8).reshape(models.SIDE, models.SIDE, 3)
            images[index, ..., :3], images[index, ..., 3] = own, own.any(-1) * 255
        points = np.frombuffer(pack.read(place, "points"), np.float16).reshape(-1, 3).astype(np.float32)
        inside = np.unpackbits(np.frombuffer(pack.read(place, "inside"), np.uint8))[: len(points)]
        near = random.choice(NEAR, self.places * 3 // 4, replace=False)
        chosen = np.concatenate([near, NEAR + random.choice(AROUND, self.places - len(near), replace=False)])
        turn, move, focal = np.array(row["turns"][views[0]]), np.array(row["moves"][views[0]]), row["focals"][views[0]]
        half = models.SIDE / 2 / focal * move[2]
        seen = (points[chosen] @ turn.T + move - np.array([0, 0, move[2]])) / half / REACH
        return torch.from_numpy(images), torch.from_numpy(np.arange(models.VIEWS) < count), torch.from_numpy(seen.astype(np.float32)), torch.from_numpy(inside[chosen].astype(np.float32))


@torch.no_grad()
def taught(teacher: triposr.TripoSR, seen: Tensor, places: Tensor, inside: Tensor) -> Tensor:
    """How surely the teacher holds each place to be inside, after the scale and depth that fit the solid best."""
    side = round(triposr.SIDE * triposr.SHARE * 1.05)
    edge = (triposr.SIDE - side) // 2
    small = torch.nn.functional.interpolate(seen, size=(side, side), mode="bilinear", antialias=True)
    images = torch.full((len(seen), 3, triposr.SIDE, triposr.SIDE), triposr.GREY, device=seen.device)
    images[:, :, edge : edge + side, edge : edge + side] = small
    planes = teacher.planes(images)
    unit = triposr.DISTANCE * triposr.SLOPE * triposr.SHARE * 1.05 * REACH
    best, found = torch.full((len(seen),), -1.0, device=seen.device), torch.zeros_like(inside)
    truth = inside > 0.5
    for scale in SCALES:
        for shift in SHIFTS:
            own = torch.stack([-(places[..., 2] + shift / REACH), places[..., 0], -places[..., 1]], -1) * unit * scale
            field = teacher.field(planes, own)
            held = field > 0.5
            fit = (held & truth).sum(1) / ((held | truth).sum(1) + 1)
            better = fit > best
            best, found = torch.where(better, fit, best), torch.where(better[:, None], field, found)
    return found


def loss_of(scores: Tensor, inside: Tensor) -> Tensor:
    return torch.nn.functional.binary_cross_entropy_with_logits(scores.float(), inside)


@torch.no_grad()
def held_out(own: models.FieldGenerator, jobs: DataLoader[Any], device: str) -> tuple[float, float]:
    """The mean loss of the held-out jobs, and the overlap of the places that are inside."""
    own.eval()
    losses, overlaps = [], []
    for images, present, places, inside in jobs:
        images, present, places, inside = (one.to(device) for one in (images, present, places, inside))
        still = data.appearance(images, torch.zeros(len(images), dtype=torch.bool, device=device), still=True)
        with torch.autocast(device, torch.bfloat16):
            planes = own.planes(still, present)
        scores = own.field(planes.float(), places)
        losses.append(float(loss_of(scores, inside)))
        held, truth = scores > 0, inside > 0.5
        overlaps += ((held & truth).sum(1) / ((held | truth).sum(1) + 1)).tolist()
    own.train()
    return sum(losses) / len(losses), sum(overlaps) / len(overlaps)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path, help="the JSON file of the run")
    parser.add_argument("run", type=Path, help="the folder of the run, which continues where it holds a checkpoint")
    given = parser.parse_args()
    config: Json = json.loads(given.config.read_text(encoding="utf-8"))
    run: Path = given.run
    run.mkdir(parents=True, exist_ok=True)
    device = "cuda" if torch.cuda.is_available() else "cpu"
    torch.manual_seed(config["seed"])
    folder, barred = Path(config["data"]), set(config["held_out"])
    solids = Solids(folder, config["rendered"], barred, config["places"])
    checked = Solids(folder, config["checked"], barred, config["places"], config["checked_solids"], models.VIEWS)
    test = DataLoader(checked, config["batch"], num_workers=2)
    own = models.FieldGenerator(models.Shape(**config["shape"]))
    base, teacher = config.get("base"), config.get("teacher")
    if base:
        own.eyes.encoder.load(torch.load(base, weights_only=True, map_location="cpu"))
    own = own.to(device)
    guide = triposr.TripoSR(Path(teacher), device) if teacher else None
    slow = {id(one) for one in own.eyes.encoder.parameters()} if base else set()
    groups = [{"params": [one for one in own.parameters() if (id(one) in slow) == kind], "scale": scale} for kind, scale in ((False, 1.0), (True, 0.1))]
    optimiser = torch.optim.AdamW([group for group in groups if group["params"]], lr=config["rate"], weight_decay=0.02)
    stored, log, step = run / "last.pt", run / "log.json", 0
    if stored.exists():
        last = torch.load(stored, weights_only=True, map_location=device)
        own.load_state_dict(last["network"])
        optimiser.load_state_dict(last["optimiser"])
        step, told = last["step"], json.loads(log.read_text(encoding="utf-8"))
    else:
        told = {"config": config, "opened": {}, **begun(own), "before": held_out(own, test, device), "lines": []}
    opened = {path for one in (solids, checked) for pack in one.packs for path in (pack.path, pack.path.with_suffix(".json"))} | {Path(one) for one in (base, teacher) if one}
    told["opened"] |= {path.name: digest(path) for path in sorted(opened) if path.name not in told["opened"]}
    told["solids"] = len(solids)

    def store() -> None:
        torch.save({"network": own.state_dict(), "optimiser": optimiser.state_dict(), "step": step}, run / "last.part")
        (run / "last.part").rename(stored)
        log.write_text(json.dumps(told, indent=1) + "\n", encoding="utf-8")

    steps, mean, share = config["steps"], 0.0, max(1, round(config["batch"] * GUIDED))
    sampler = RandomSampler(solids, replacement=True, num_samples=max(1, steps - step) * config["batch"])
    for images, present, places, inside in DataLoader(solids, config["batch"], sampler=sampler, num_workers=config["workers"], pin_memory=True, drop_last=True):
        if step >= steps:
            break
        images, present, places, inside = (one.to(device, non_blocking=True) for one in (images, present, places, inside))
        seen = data.appearance(images, torch.zeros(len(images), dtype=torch.bool, device=device))
        for group in optimiser.param_groups:
            group["lr"] = rate(step, steps, config["rate"]) * group["scale"]
        with torch.autocast(device, torch.bfloat16):
            planes = own.planes(seen, present)
            guiding = taught(guide, seen[:share, 0].float(), places[:share], inside[:share]) if guide else None
        scores = own.field(planes.float(), places)
        loss = loss_of(scores, inside)
        if guiding is not None:
            loss = loss + FOLLOWED * share / len(images) * loss_of(scores[:share], guiding.float())
        optimiser.zero_grad(set_to_none=True)
        loss.backward()  # type: ignore[no-untyped-call]
        torch.nn.utils.clip_grad_norm_(own.parameters(), 1.0)
        optimiser.step()
        step += 1
        mean += float(loss.detach()) / TOLD
        if step % TOLD == 0:
            told["lines"].append([step, round(mean, 5)])
            print(step, round(mean, 5), flush=True)
            mean = 0.0
        if step % STORED == 0:
            store()
    told |= {"after": held_out(own, test, device), "weights_after": fingerprint(own)}
    torch.save({"network": own.state_dict(), "shape": config["shape"]}, run / "final.pt")
    store()
    print(json.dumps({"step": step, "before": told["before"], "after": told["after"]}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
