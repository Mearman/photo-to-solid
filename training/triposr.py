"""The published TripoSR network, as the teacher of the field generator. Its field stands in a frame whose axes run towards the camera, to its right, and up."""

from __future__ import annotations

import math
from pathlib import Path

import torch
from torch import Tensor, nn

from models import PATCH

# The side of its image, the share that the object fills, the grey behind it, and its camera's distance and field of view.
SIDE, SHARE, GREY = 512, 0.85, 0.5
DISTANCE, SLOPE = 1.9, math.tan(math.radians(20))
RADIUS, DENSITY = 0.87, 25.0
Weights = dict[str, Tensor]


def attended(own: Weights, name: str, given: Tensor, memory: Tensor, heads: int, names: tuple[str, str, str, str]) -> Tensor:
    def linear(part: str, value: Tensor) -> Tensor:
        return nn.functional.linear(value, own[f"{name}.{part}.weight"], own.get(f"{name}.{part}.bias"))

    query, key, value = (linear(part, one).unflatten(-1, (heads, -1)).transpose(1, 2) for part, one in zip(names, (given, memory, memory)))
    return linear(names[3], nn.functional.scaled_dot_product_attention(query, key, value).transpose(1, 2).flatten(2))


class TripoSR:
    def __init__(self, checkpoint: Path, device: str) -> None:
        self.own: Weights = {name: value.to(device) for name, value in torch.load(checkpoint, weights_only=True, map_location="cpu").items()}
        self.mean = torch.tensor([0.485, 0.456, 0.406], device=device).reshape(1, 3, 1, 1)
        self.deviation = torch.tensor([0.229, 0.224, 0.225], device=device).reshape(1, 3, 1, 1)

    def norm(self, name: str, value: Tensor, eps: float) -> Tensor:
        return nn.functional.layer_norm(value, value.shape[-1:], self.own[name + ".weight"], self.own[name + ".bias"], eps)

    def linear(self, name: str, value: Tensor) -> Tensor:
        return nn.functional.linear(value, self.own[name + ".weight"], self.own[name + ".bias"])

    def tokens(self, images: Tensor) -> Tensor:
        start = "image_tokenizer.model."
        projection = start + "embeddings.patch_embeddings.projection."
        own = nn.functional.conv2d((images - self.mean) / self.deviation, self.own[projection + "weight"], self.own[projection + "bias"], stride=PATCH)
        side = own.shape[-1]
        own = own.flatten(2).transpose(1, 2)
        places = self.own[start + "embeddings.position_embeddings"]
        grid = places[:, 1:].transpose(1, 2).unflatten(2, (14, 14))
        grid = nn.functional.interpolate(grid, size=(side, side), mode="bicubic", align_corners=False).flatten(2).transpose(1, 2)
        first = self.own[start + "embeddings.cls_token"] + places[:, :1]
        own = torch.cat([first.expand(len(own), -1, -1), own + grid], 1)
        for at in range(12):
            name = f"{start}encoder.layer.{at}"
            seen = self.norm(name + ".layernorm_before", own, 1e-12)
            weights = {key.replace("attention.attention.", "attention.").replace("attention.output.dense", "attention.out"): value for key, value in self.own.items() if key.startswith(name + ".attention")}
            own = own + attended(weights, name + ".attention", seen, seen, 12, ("query", "key", "value", "out"))
            own = own + self.linear(name + ".output.dense", nn.functional.gelu(self.linear(name + ".intermediate.dense", self.norm(name + ".layernorm_after", own, 1e-12))))
        return self.norm(start + "layernorm", own, 1e-12)

    @torch.no_grad()
    def planes(self, images: Tensor) -> Tensor:
        """The three planes of each image, whose colours run from 0 to 1."""
        memory = self.tokens(images)
        start = self.own["tokenizer.embeddings"].transpose(0, 1).flatten(1).expand(len(images), -1, -1)
        own = nn.functional.group_norm(start, 32, self.own["backbone.norm.weight"], self.own["backbone.norm.bias"], 1e-6)
        own = self.linear("backbone.proj_in", own.transpose(1, 2))
        for at in range(16):
            name = f"backbone.transformer_blocks.{at}"
            seen = self.norm(name + ".norm1", own, 1e-5)
            own = own + attended(self.own, name + ".attn1", seen, seen, 16, ("to_q", "to_k", "to_v", "to_out.0"))
            own = own + attended(self.own, name + ".attn2", self.norm(name + ".norm2", own, 1e-5), memory, 16, ("to_q", "to_k", "to_v", "to_out.0"))
            wide, gate = self.linear(name + ".ff.net.0.proj", self.norm(name + ".norm3", own, 1e-5)).chunk(2, -1)
            own = own + self.linear(name + ".ff.net.2", wide * nn.functional.gelu(gate))
        own = self.linear("backbone.proj_out", own).transpose(1, 2) + start
        flat = own.unflatten(2, (3, 32, 32)).transpose(1, 2).flatten(0, 1)
        return nn.functional.conv_transpose2d(flat, self.own["post_processor.upsample.weight"], self.own["post_processor.upsample.bias"], stride=2).unflatten(0, (-1, 3))

    @torch.no_grad()
    def field(self, planes: Tensor, places: Tensor) -> Tensor:
        """How surely each place is inside, from 0 to 1. Places are in its own frame and units."""
        own = places / RADIUS
        pairs = torch.stack([own[..., [0, 1]], own[..., [0, 2]], own[..., [1, 2]]], 1)
        found = nn.functional.grid_sample(planes.flatten(0, 1), pairs.flatten(0, 1)[:, None], align_corners=False, mode="bilinear", padding_mode="zeros")
        value = found[:, :, 0].unflatten(0, (-1, 3)).flatten(1, 2).transpose(1, 2)
        layers = sorted(int(name.split(".")[2]) for name in self.own if name.startswith("decoder.layers.") and name.endswith("weight"))
        for at in layers[:-1]:
            value = nn.functional.silu(self.linear(f"decoder.layers.{at}", value))
        density = torch.exp(self.linear(f"decoder.layers.{layers[-1]}", value)[..., 0].float() - 1.0)
        return density / (density + DENSITY)
