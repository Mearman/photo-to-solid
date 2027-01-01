"""The networks of both phases. Each is made of matrix products, normalisations, and functions of single numbers, so `scripts/convert_weight.py` can lower it to the steps that the deployed runtime has."""

from __future__ import annotations

import math
from dataclasses import asdict, dataclass
from typing import Any

import torch
from torch import Tensor, nn

# The side of the images that every network takes, and that of their patches.
SIDE, PATCH = 256, 16
CELLS = SIDE // PATCH
# The most views of one job. The first is the primary one.
VIEWS = 4
# What a masked score is lowered by.
MASKED = -1e4


@dataclass(frozen=True)
class Shape:
    """The sizes of a network."""

    # `dino` or `wireframe`.
    encoder: str
    encoder_width: int
    encoder_depth: int
    encoder_heads: int
    width: int
    depth: int
    heads: int
    # For a decoder of parts.
    vocabulary: int = 0
    longest: int = 0

    def told(self) -> dict[str, Any]:
        return asdict(self)


def split(values: Tensor, heads: int) -> Tensor:
    batch, count, width = values.shape
    return values.reshape(batch, count, heads, width // heads).transpose(1, 2)


class Attention(nn.Module):
    def __init__(self, width: int, heads: int) -> None:
        super().__init__()
        self.heads = heads
        self.query, self.key, self.value, self.out = (nn.Linear(width, width) for _ in range(4))

    def forward(self, given: Tensor, key: Tensor, value: Tensor, mask: Tensor | None = None) -> Tensor:
        """Attends to keys and values that were made before."""
        query = split(self.query(given), self.heads)
        key, value = split(key, self.heads), split(value, self.heads)
        if torch.onnx.is_in_onnx_export():
            score = query @ key.transpose(2, 3) * (query.shape[-1] ** -0.5)
            found = torch.softmax(score if mask is None else score + mask, -1) @ value
        else:
            found = nn.functional.scaled_dot_product_attention(query, key, value, attn_mask=mask)
        return self.out(found.transpose(1, 2).flatten(2))

    def told(self, memory: Tensor) -> tuple[Tensor, Tensor]:
        return self.key(memory), self.value(memory)


class Mlp(nn.Module):
    def __init__(self, width: int) -> None:
        super().__init__()
        self.wide, self.narrow = nn.Linear(width, 4 * width), nn.Linear(4 * width, width)

    def forward(self, given: Tensor) -> Tensor:
        return self.narrow(nn.functional.gelu(self.wide(given)))


class Block(nn.Module):
    """A layer of a transformer, with or without a look at a memory."""

    def __init__(self, width: int, heads: int, crossed: bool, eps: float = 1e-6) -> None:
        super().__init__()
        self.before, self.own = nn.LayerNorm(width, eps), Attention(width, heads)
        self.between = nn.LayerNorm(width, eps) if crossed else None
        self.cross = Attention(width, heads) if crossed else None
        self.after, self.mlp = nn.LayerNorm(width, eps), Mlp(width)

    def forward(self, given: Tensor, memory: Tensor | None = None, mask: Tensor | None = None, hidden: Tensor | None = None) -> Tensor:
        own = self.before(given)
        given = given + self.own(own, *self.own.told(own), mask)
        if self.cross is not None and self.between is not None and memory is not None:
            given = given + self.cross(self.between(given), *self.cross.told(memory), hidden)
        return given + self.mlp(self.after(given))


def patches(images: Tensor) -> Tensor:
    """The numbers of each patch, channel by channel and line by line."""
    batch = images.shape[0]
    cut = images.reshape(batch, 3, CELLS, PATCH, CELLS, PATCH).permute(0, 2, 4, 1, 3, 5)
    return cut.reshape(batch, CELLS * CELLS, 3 * PATCH * PATCH)


class DinoEncoder(nn.Module):
    """The published DINO vision transformer, whose places are resampled to the side of the images here."""

    def __init__(self, width: int, depth: int, heads: int) -> None:
        super().__init__()
        self.patch = nn.Linear(3 * PATCH * PATCH, width)
        self.first = nn.Parameter(torch.zeros(1, 1, width))
        self.places = nn.Parameter(torch.zeros(1, 1 + CELLS * CELLS, width))
        self.blocks = nn.ModuleList(Block(width, heads, False, 1e-12) for _ in range(depth))
        self.norm = nn.LayerNorm(width, 1e-12)
        self.register_buffer("mean", torch.tensor([0.485, 0.456, 0.406]).reshape(1, 3, 1, 1), persistent=False)
        self.register_buffer("deviation", torch.tensor([0.229, 0.224, 0.225]).reshape(1, 3, 1, 1), persistent=False)

    def forward(self, images: Tensor) -> Tensor:
        own = self.patch(patches((images - self.mean) / self.deviation))
        own = torch.cat([self.first.expand(own.shape[0], -1, -1), own], 1) + self.places
        for block in self.blocks:
            own = block(own)
        return self.norm(own)[:, 1:]

    @torch.no_grad()
    def load(self, published: dict[str, Tensor]) -> None:
        """Takes the weights of the published checkpoint."""
        own = {name.removeprefix("vit."): value for name, value in published.items()}
        self.patch.weight.copy_(own["embeddings.patch_embeddings.projection.weight"].flatten(1))
        self.patch.bias.copy_(own["embeddings.patch_embeddings.projection.bias"])
        self.first.copy_(own["embeddings.cls_token"])
        places = own["embeddings.position_embeddings"]
        side = round(math.sqrt(places.shape[1] - 1))
        grid = places[:, 1:].reshape(1, side, side, -1).permute(0, 3, 1, 2)
        grid = nn.functional.interpolate(grid, size=(CELLS, CELLS), mode="bicubic", align_corners=False)
        self.places.copy_(torch.cat([places[:, :1], grid.flatten(2).transpose(1, 2)], 1))
        names = {
            "before": "layernorm_before", "after": "layernorm_after", "own.query": "attention.attention.query", "own.key": "attention.attention.key", "own.value": "attention.attention.value", "own.out": "attention.output.dense",
            "mlp.wide": "intermediate.dense", "mlp.narrow": "output.dense",
        }
        for at, block in enumerate(self.blocks):
            for name, theirs in names.items():
                for kind in ("weight", "bias"):
                    block.get_parameter(f"{name}.{kind}").copy_(own[f"encoder.layer.{at}.{theirs}.{kind}"])
        self.norm.weight.copy_(own["layernorm.weight"])
        self.norm.bias.copy_(own["layernorm.bias"])


class WireframeEncoder(nn.Module):
    """Sees only the lines of an image. Fixed arithmetic finds how bright changes run in each small cell, and a transformer that starts from nothing reads the strength, direction, and place of each such piece of a line."""

    CELL = 4
    ones: Tensor
    right: Tensor
    below: Tensor

    def __init__(self, width: int, depth: int, heads: int) -> None:
        super().__init__()
        pieces = (PATCH // self.CELL) ** 2
        self.patch = nn.Linear(pieces * 5, width)
        self.places = nn.Parameter(torch.randn(1, CELLS * CELLS, width) * 0.02)
        self.blocks = nn.ModuleList(Block(width, heads, False) for _ in range(depth))
        self.norm = nn.LayerNorm(width, 1e-6)
        # What each number of a cell counts for in a sum over the cell, and in the middle of its changes to the right and downwards.
        step = (torch.arange(self.CELL) + 0.5) / self.CELL - 0.5
        self.register_buffer("ones", torch.ones(self.CELL**2), persistent=False)
        self.register_buffer("right", step.repeat(self.CELL), persistent=False)
        self.register_buffer("below", step.repeat_interleave(self.CELL), persistent=False)

    def lines(self, images: Tensor) -> Tensor:
        """For each cell the strength of its changes, twice the angle at which they run as a direction, and the middle of them."""
        grey = (images[:, 0] + images[:, 1] + images[:, 2]) / 3
        across = grey[:, 1:-1, 2:] - grey[:, 1:-1, :-2]
        down = grey[:, 2:, 1:-1] - grey[:, :-2, 1:-1]
        across, down = (nn.functional.pad(own, (1, 1, 1, 1)) for own in (across, down))
        cell, count = self.CELL, SIDE // self.CELL

        def cells(own: Tensor) -> Tensor:
            return own.reshape(-1, count, cell, count, cell).permute(0, 1, 3, 2, 4).reshape(-1, count, count, cell * cell)

        # The runtime has matrix products and no sums along an axis.
        def weighed(own: Tensor, weights: Tensor) -> Tensor:
            return (own @ weights[:, None])[..., 0]

        power = cells(across * across + down * down)
        ones, right, below = (own.to(power.dtype) for own in (self.ones, self.right, self.below))
        total = weighed(power, ones) + 1e-4
        turned, crossed = cells(across * across - down * down), cells(across * down)
        parts = [total.sqrt(), weighed(turned, ones) / total, 2 * weighed(crossed, ones) / total, weighed(power, right) / total, weighed(power, below) / total]
        return torch.stack(parts, -1)

    def forward(self, images: Tensor) -> Tensor:
        own = self.lines(images)
        inner = PATCH // self.CELL
        own = own.reshape(-1, CELLS, inner, CELLS, inner, 5).permute(0, 1, 3, 2, 4, 5).reshape(-1, CELLS * CELLS, inner * inner * 5)
        own = self.patch(own) + self.places
        for block in self.blocks:
            own = block(own)
        return self.norm(own)


def encoder_of(shape: Shape) -> nn.Module:
    kinds = {"dino": DinoEncoder, "wireframe": WireframeEncoder}
    return kinds[shape.encoder](shape.encoder_width, shape.encoder_depth, shape.encoder_heads)


class Eyes(nn.Module):
    """Turns the views of a job into the memory that a network looks at. Two by two patches share one place there."""

    def __init__(self, shape: Shape) -> None:
        super().__init__()
        self.encoder = encoder_of(shape)
        self.join = nn.Linear(4 * shape.encoder_width, shape.width)
        self.norm = nn.LayerNorm(shape.width, 1e-6)
        self.view = nn.Parameter(torch.randn(VIEWS, 1, shape.width) * 0.02)

    def one(self, images: Tensor) -> Tensor:
        """The memory of single images, without the mark of the view."""
        own = self.encoder(images)
        half = CELLS // 2
        own = own.reshape(-1, half, 2, half, 2, own.shape[-1]).permute(0, 1, 3, 2, 4, 5).reshape(-1, half * half, 4 * own.shape[-1])
        return self.norm(self.join(own))

    def forward(self, images: Tensor) -> Tensor:
        """`images` are jobs by views by channels, lines, and columns."""
        jobs, views = images.shape[:2]
        own = self.one(images.flatten(0, 1))
        return (own.reshape(jobs, views, *own.shape[1:]) + self.view[:views]).flatten(1, 2)


PLACES = (CELLS // 2) ** 2


def hidden(present: Tensor) -> Tensor:
    """The mask that hides the memory of absent views, from jobs by views of truths."""
    own = torch.where(present, 0.0, MASKED)
    return own[:, None, None, :, None].expand(-1, 1, 1, -1, PLACES).flatten(3)


class CadDecoder(nn.Module):
    """Emits the tokens of a part from up to four views."""

    def __init__(self, shape: Shape) -> None:
        super().__init__()
        self.shape = shape
        self.eyes = Eyes(shape)
        self.word = nn.Parameter(torch.randn(shape.vocabulary, shape.width) * 0.02)
        self.place = nn.Parameter(torch.randn(shape.longest, shape.width) * 0.02)
        self.blocks = nn.ModuleList(Block(shape.width, shape.heads, True) for _ in range(shape.depth))
        self.norm = nn.LayerNorm(shape.width, 1e-6)
        self.head = nn.Linear(shape.width, shape.vocabulary)

    def forward(self, images: Tensor, present: Tensor, tokens: Tensor) -> Tensor:
        """The scores of every next token."""
        return self.told(self.eyes(images), hidden(present), tokens)

    def told(self, memory: Tensor, unseen: Tensor, tokens: Tensor) -> Tensor:
        count = tokens.shape[1]
        own = self.word[tokens] + self.place[:count]
        later = torch.full((count, count), MASKED, device=own.device, dtype=own.dtype).triu(1)
        for block in self.blocks:
            own = block(own, memory, later, unseen.to(own.dtype))
        return self.head(self.norm(own))

    def crossed(self, memory: Tensor) -> tuple[Tensor, Tensor]:
        """The keys and values of the memory for every layer: layers by jobs by places by width."""
        pairs = [block.cross.told(memory) for block in self.blocks]
        return torch.stack([key for key, _ in pairs]), torch.stack([value for _, value in pairs])

    def step(self, word: Tensor, place: Tensor, keys: Tensor, values: Tensor, before: Tensor, cross_keys: Tensor, cross_values: Tensor, unseen: Tensor) -> tuple[Tensor, Tensor, Tensor]:
        """One token further. `word` and `place` hold a single 1 for each job. `keys` and `values` are what earlier tokens left in each layer, and `before` hides the places that are still empty. Gives the scores, and what this token leaves."""
        own = (word @ self.word + place @ self.place)[:, None]
        new_keys, new_values = [], []
        for at, block in enumerate(self.blocks):
            seen = block.before(own)
            key, value = block.own.told(seen)
            new_keys.append(key)
            new_values.append(value)
            shown = torch.cat([before, torch.zeros_like(before[..., :1])], -1)
            own = own + block.own(seen, torch.cat([keys[at], key], 1), torch.cat([values[at], value], 1), shown)
            own = own + block.cross(block.between(own), cross_keys[at], cross_values[at], unseen)
            own = own + block.mlp(block.after(own))
        return self.head(self.norm(own))[:, 0], torch.stack(new_keys), torch.stack(new_values)


# The cells of a plane along one side, the numbers of each, and the cells for which one query stands.
PLANE, CHANNELS, SPREAD = 64, 32, 4


class FieldGenerator(nn.Module):
    """Gives the field of an object from up to four views, in the frame of the first."""

    def __init__(self, shape: Shape) -> None:
        super().__init__()
        self.shape = shape
        self.eyes = Eyes(shape)
        self.side = PLANE // SPREAD
        self.query = nn.Parameter(torch.randn(1, 3 * self.side**2, shape.width) * 0.02)
        self.blocks = nn.ModuleList(Block(shape.width, shape.heads, True) for _ in range(shape.depth))
        self.norm = nn.LayerNorm(shape.width, 1e-6)
        self.out = nn.Linear(shape.width, CHANNELS * SPREAD * SPREAD)
        self.density = nn.Sequential(nn.Linear(3 * CHANNELS, 96), nn.GELU(), nn.Linear(96, 96), nn.GELU(), nn.Linear(96, 1))

    def planes(self, images: Tensor, present: Tensor) -> Tensor:
        return self.painted(self.eyes(images), hidden(present))

    def painted(self, memory: Tensor, unseen: Tensor) -> Tensor:
        """The three planes: jobs by planes by channels, lines, and columns."""
        own = self.query.expand(memory.shape[0], -1, -1)
        for block in self.blocks:
            own = block(own, memory, None, unseen.to(memory.dtype))
        own = self.out(self.norm(own)).reshape(-1, 3, self.side, self.side, CHANNELS, SPREAD, SPREAD)
        return own.permute(0, 1, 4, 2, 5, 3, 6).reshape(-1, 3, CHANNELS, PLANE, PLANE)

    def field(self, planes: Tensor, places: Tensor) -> Tensor:
        """The score of each place, positive inside. Places are jobs by count by three, from -1 to 1."""
        pairs = torch.stack([places[..., [0, 1]], places[..., [0, 2]], places[..., [1, 2]]], 1)
        found = nn.functional.grid_sample(planes.flatten(0, 1), pairs.flatten(0, 1)[:, None], align_corners=False, mode="bilinear", padding_mode="zeros")
        found = found[:, :, 0].reshape(planes.shape[0], 3 * CHANNELS, -1).transpose(1, 2)
        return self.density(found)[..., 0]


def encoder_count(network: nn.Module) -> int:
    """The parameters of the vision encoder, which `A-157` bounds."""
    return sum(own.numel() for own in network.eyes.encoder.parameters())
