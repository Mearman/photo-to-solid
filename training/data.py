"""What the decoder of parts is trained on: rendered parts and photographs of printed ones, each with the tokens of the part in the frame of the primary view (`A-095`)."""

from __future__ import annotations

import zlib
from pathlib import Path
from typing import Any, Iterable

import numpy as np
import torch
from torch import Tensor
from torch.utils.data import Dataset

import frames
import parts
from models import SIDE, VIEWS
from packs import Pack, packs
from turning import turned

Array = np.ndarray[Any, Any]
Json = dict[str, Any]
PAD = parts.WORDS["pad"]
# How often a job has one view. The others have two to four, equally often.
ALONE = 0.5


class Parts(Dataset[tuple[Tensor, Tensor, Tensor, Tensor]]):
    """Jobs of one to four views. Each gives the images, which views there are, the tokens, and whether the images are photographs.

    A rendered image holds the normals of what is seen, and a photograph its colours. Both have their mask in the fourth channel.
    """

    def __init__(self, sources: Iterable[Pack], longest: int, views: int | None = None, repeat: int = 1, seed: int = 0) -> None:
        self.rows = [(pack, at) for pack in sources for at, row in enumerate(pack.rows) if len(row["tokens"]) <= longest and row["turns"]]
        self.longest, self.views, self.repeat, self.seed = longest, views, repeat, seed

    def __len__(self) -> int:
        return len(self.rows) * self.repeat

    def job(self, at: int, random: np.random.Generator) -> tuple[Pack, int, list[int]]:
        pack, place = self.rows[at % len(self.rows)]
        count = len(pack.rows[place]["turns"])
        # Cameras stand in rounds of four, of which each has another side of the part up.
        start = 4 * int(random.integers(count // 4))
        views = self.views or (1 if random.random() < ALONE else int(random.integers(2, VIEWS + 1)))
        if self.views is not None:
            return pack, place, list(range(start, start + views))
        return pack, place, [int(start + own) for own in random.permutation(4)[:views]]

    def __getitem__(self, at: int) -> tuple[Tensor, Tensor, Tensor, Tensor]:
        random = np.random.default_rng((self.seed, at) if self.views is not None else torch.randint(2**31, (2,)).tolist())
        pack, place, views = self.job(at, random)
        row = pack.rows[place]
        images = np.zeros((VIEWS, SIDE, SIDE, 4), np.uint8)
        photographed = "photographs" in row
        for index, view in enumerate(views):
            own = np.frombuffer(zlib.decompress(pack.read(place, f"image-{view}")), np.uint8).reshape(SIDE, SIDE, -1)
            images[index, ..., : own.shape[-1]] = own
            if not photographed:
                images[index, ..., 3] = own.any(-1) * 255
        frame = frames.FRAMES[frames.facing(np.array(row["turns"][views[0]]))]
        told = turned(row["tokens"], frame)
        tokens = np.full(self.longest, PAD, np.int64)
        tokens[: len(told)] = told
        present = np.arange(VIEWS) < len(views)
        return torch.from_numpy(images), torch.from_numpy(present), torch.from_numpy(tokens), torch.tensor(photographed)


def appearance(images: Tensor, photographed: Tensor, still: bool = False) -> Tensor:
    """The pictures that a network sees, on grey, from jobs by views of coded images. Normals become surfaces of one colour under chance lights, and photographs change a little in brightness and colour. `still` gives every job the same light."""
    jobs, views = images.shape[:2]
    device = images.device
    own = images.float() / 255
    mask = own[..., 3:]

    def chance(*shape: int) -> Tensor:
        return torch.full(shape, 0.5, device=device) if still else torch.rand(shape, device=device)

    normal = torch.nn.functional.normalize(own[..., :3] * 255 - 128, dim=-1)
    colour = chance(jobs, 1, 1, 1, 3) * 0.8 + 0.12
    grey = chance(jobs, 1, 1, 1, 1) * 0.8 + 0.12
    colour = torch.where(chance(jobs, 1, 1, 1, 1) < 0.35, grey, colour)
    light = 0.2 + 0.3 * chance(jobs, 1, 1, 1, 1)
    for strength in (0.75, 0.4):
        # Lights stand on the camera's side and mostly above, which is against the second axis.
        way = torch.stack([chance(jobs, views) * 2 - 1, chance(jobs, views) * 1.4 - 1.2, -0.35 - chance(jobs, views)], -1)
        way = torch.nn.functional.normalize(way, dim=-1)[:, :, None, None]
        light = light + strength * (0.4 + 0.6 * chance(jobs, 1, 1, 1, 1)) * (normal * way).sum(-1, keepdim=True).clamp(min=0)
    shine = (normal[..., 2:] * -1).clamp(min=0) ** 24 * chance(jobs, 1, 1, 1, 1) * 0.35
    made = colour * light + shine
    real = own[..., :3] * (0.75 + 0.5 * chance(jobs, views, 1, 1, 1)) * (0.9 + 0.2 * chance(jobs, views, 1, 1, 3)) if not still else own[..., :3]
    seen = torch.where(photographed[:, None, None, None, None], real, made)
    if not still:
        seen = seen + torch.randn_like(seen) * 0.03 * chance(jobs, views, 1, 1, 1)
    seen = (seen * mask + 0.5 * (1 - mask)).clamp(0, 1)
    return seen.permute(0, 1, 4, 2, 3)


def rendered(folder: Path, pattern: str, barred: set[str]) -> list[Pack]:
    """The packs of a folder without the parts that are held out."""
    found = []
    for pack in packs(folder, pattern):
        pack.rows = [row for row in pack.rows if row["key"] not in barred]
        found.append(pack)
    return found
