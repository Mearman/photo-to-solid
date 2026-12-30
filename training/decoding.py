"""Decode parts token by token under the grammar (`A-085`), several jobs at once."""

from __future__ import annotations

from dataclasses import dataclass

import torch
from torch import Tensor

import models
import parts

END, PAD = parts.WORDS["end"], parts.WORDS["pad"]


@dataclass
class Decoded:
    """What was decoded for each job."""

    # From `start` on, padded behind the end. A part that reached the most tokens has no end.
    tokens: Tensor
    # Which tokens could have come at each place after `start`.
    allowed: Tensor


def allowed_now(grammars: list[parts.Grammar], done: list[bool]) -> Tensor:
    rows = [[at == PAD for at in range(parts.VOCABULARY)] if ended else grammar.allowed() for grammar, ended in zip(grammars, done)]
    return torch.tensor(rows)


@torch.no_grad()
def decode(network: models.CadDecoder, seen: Tensor, present: Tensor, longest: int, temperature: float = 0.0, enforced: bool = True) -> Decoded:
    """Takes the likeliest token each time, or with a temperature a chance one. Without `enforced` the grammar masks nothing, and a part ends at the first `end`."""
    jobs, device = len(seen), seen.device
    unseen = models.hidden(present)
    keys_across, values_across = network.crossed(network.eyes(seen))
    shape = network.shape
    keys = torch.zeros(shape.depth, jobs, longest, shape.width, device=device, dtype=keys_across.dtype)
    values = torch.zeros_like(keys)
    before = torch.full((jobs, 1, 1, longest), models.MASKED, device=device, dtype=keys.dtype)
    grammars, done = [parts.Grammar() for _ in range(jobs)], [False] * jobs
    last = torch.full((jobs,), parts.WORDS["start"], device=device)
    tokens, masks = [last], []
    place = torch.eye(shape.longest, device=device, dtype=keys.dtype)
    word = torch.eye(shape.vocabulary, device=device, dtype=keys.dtype)
    for at in range(longest - 1):
        scores, key, value = network.step(word[last], place[at].expand(jobs, -1), keys, values, before, keys_across, values_across, unseen)
        keys[:, :, at], values[:, :, at] = key[:, :, 0], value[:, :, 0]
        before[..., at] = 0
        if enforced:
            mask = allowed_now(grammars, done).to(device)
        else:
            ended = torch.tensor(done, device=device)[:, None]
            mask = torch.where(ended, torch.arange(parts.VOCABULARY, device=device) == PAD, True)
        scores = scores.float().masked_fill(~mask, -torch.inf)
        last = scores.argmax(-1) if temperature == 0 else torch.multinomial(torch.softmax(scores / temperature, -1), 1)[:, 0]
        tokens.append(last)
        masks.append(mask)
        for job, token in enumerate(last.tolist()):
            if done[job]:
                continue
            if enforced:
                grammars[job].take(token)
            done[job] = token == END
        if all(done):
            break
    return Decoded(torch.stack(tokens, 1), torch.stack(masks, 1))


def told(row: Tensor) -> list[int]:
    """The tokens of one job without what stands behind its end."""
    return [token for token in row.tolist() if token != PAD]
