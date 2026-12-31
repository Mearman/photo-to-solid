"""Train a decoder further on what the default mesh compiler says of its parts: `reinforce.py CONFIG CHECKPOINT COMPILER RUN`.

For each job several parts are drawn. One that does not compile earns nothing, and any other earns `COMPILED` and the rest by its overlap with the recorded part. The network then makes the parts that earned more than the others of their job likelier. A share of the recorded tokens keeps it from drifting. CONFIG is that of the supervised run, CHECKPOINT its result, and RUN holds the checkpoints and `log.json` with the held-out reward before and after, of first decodes and of drawn parts.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

import torch
from torch import Tensor
from torch.utils.data import ConcatDataset, DataLoader, Dataset, RandomSampler

import check_programs
import data
import decoding
import models
import parts
from packs import Pack
from packs import packs as packed
from train_decoder import begun, digest, fingerprint, network, rate

Json = dict[str, Any]
COMPILED = 0.3
# How many parts are drawn for a job, how freely, and what the recorded tokens count.
DRAWN, TEMPERATURE, RECORDED = 6, 1.0, 0.2
# How many parts are drawn for a held-out job, whose mean reward is what the training raises.
HELD_OUT_DRAWN = 16
STORED, TOLD = 100, 10


def rewards(compiler: str, found: list[list[int]], wanted: list[list[int]]) -> list[float]:
    """What each part earns against the recorded one."""
    lines = [{"given": {"tokens": own}, "reference": {"tokens": right}} for own, right in zip(found, wanted)]
    earned = []
    for answer in check_programs.compiled([compiler], lines):
        overlap = answer["shared"] / answer["together"] if "shared" in answer else 0.0
        earned.append(COMPILED + (1 - COMPILED) * overlap if answer["valid"] else 0.0)
    return earned


def separation(compiler: str, jobs: DataLoader[Any]) -> dict[str, float]:
    """The mean reward of the recorded parts of the held-out jobs, which compile, and that of the same parts after a cut that leaves nothing of them, which the compiler refuses."""
    corners = [(-1.0, -1.0, -1.0), (1.0, -1.0, -1.0), (1.0, 1.0, -1.0), (-1.0, 1.0, -1.0)]
    whole = parts.Path(corners[0], tuple((corner,) for corner in (*corners[1:], corners[0])))
    cut = parts.feature_tokens(parts.Extrusion("difference", (whole,), (0.0, 0.0, 1.0), 2.0))
    known = [decoding.told(row) for _, _, tokens, _ in jobs for row in tokens]
    emptied = [[*own[:-1], *cut, own[-1]] for own in known]
    return {name: sum(earned) / len(earned) for name, earned in (("valid", rewards(compiler, known, known)), ("invalid", rewards(compiler, emptied, known)))}


def likelihoods(own: models.CadDecoder, seen: Tensor, present: Tensor, found: decoding.Decoded) -> Tensor:
    """The logarithm of how likely each decoded token was under the grammar's mask."""
    scores = own(seen, present, found.tokens[:, :-1]).float().masked_fill(~found.allowed, -1e9)
    return torch.log_softmax(scores, -1).gather(-1, found.tokens[:, 1:, None])[..., 0]


@torch.no_grad()
def held_out(own: models.CadDecoder, jobs: DataLoader[Any], compiler: str, device: str, drawn: int | None = None) -> tuple[float, float]:
    """The mean reward on the held-out jobs, and the share that compiles: of first decodes, or of `drawn` parts for each job."""
    times, temperature = (1, 0.0) if drawn is None else (drawn, TEMPERATURE)
    own.eval()
    earned: list[float] = []
    for images, present, tokens, photographed in jobs:
        images, present = images.to(device), present.to(device)
        seen = data.appearance(images, photographed.to(device), still=True)
        with torch.autocast(device, torch.bfloat16):
            found = decoding.decode(own, seen.repeat_interleave(times, 0), present.repeat_interleave(times, 0), own.shape.longest, temperature)
        earned += rewards(compiler, [decoding.told(row) for row in found.tokens], [decoding.told(row) for row in tokens for _ in range(times)])
    own.train()
    return sum(earned) / len(earned), sum(one > 0 for one in earned) / len(earned)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path, help="the JSON file of the supervised run")
    parser.add_argument("checkpoint", type=Path, help="the result of the supervised run")
    parser.add_argument("compiler", help="the built example compile_parts")
    parser.add_argument("run", type=Path, help="the folder of the run, which continues where it holds a checkpoint")
    parser.add_argument("--steps", type=int, default=2000, help="how often the network is changed (default: %(default)s)")
    parser.add_argument("--jobs", type=int, default=16, help="the jobs of one step (default: %(default)s)")
    parser.add_argument("--rate", type=float, default=1e-5, help="how far the largest step goes (default: %(default)s)")
    given = parser.parse_args()
    config: Json = json.loads(given.config.read_text(encoding="utf-8"))
    run: Path = given.run
    run.mkdir(parents=True, exist_ok=True)
    device = "cuda" if torch.cuda.is_available() else "cpu"
    # cuDNN compiles its attention again for every new length of a batch, and the lengths of parts vary.
    torch.backends.cuda.enable_cudnn_sdp(False)
    torch.manual_seed(config["seed"] + 1)
    folder, barred, longest = Path(config["data"]), set(config["held_out"]), config["shape"]["longest"]

    def packs(patterns: list[str]) -> list[Pack]:
        return [pack for pattern in patterns for pack in packed(folder, pattern, barred)]

    rendered, photographs, checked = packs(config["rendered"]), packs(config["photographs"]), packs(config["checked"])
    many, few = data.Parts(rendered, longest), data.Parts(photographs, longest)
    sets: list[Dataset[Any]] = [many]
    if len(few):
        sets.append(data.Parts(photographs, longest, repeat=max(1, round(len(many) * config["photograph_share"] / len(few)))))
    whole: Dataset[Any] = ConcatDataset(sets)
    seen_keys = {row["key"] for pack in rendered + photographs for row in pack.rows}
    for pack in checked:
        pack.rows = [row for row in pack.rows if row["key"] not in seen_keys][: config["checked_parts"]]
    test = DataLoader(data.Parts(checked, longest, views=1, seed=1), batch_size=64)

    own = network(config["shape"], given.checkpoint).to(device)
    optimiser = torch.optim.AdamW(own.parameters(), lr=given.rate, weight_decay=0.0)
    stored, log = run / "last.pt", run / "log.json"
    step = 0
    if stored.exists():
        last = torch.load(stored, weights_only=True, map_location=device)
        own.load_state_dict(last["network"])
        optimiser.load_state_dict(last["optimiser"])
        step, told = last["step"], json.loads(log.read_text(encoding="utf-8"))
    else:
        told = {"config": config, "steps": given.steps, "rate": given.rate, "opened": {}, **begun(own), "separation": separation(given.compiler, test), "before": held_out(own, test, given.compiler, device), "drawn_before": held_out(own, test, given.compiler, device, HELD_OUT_DRAWN), "lines": []}
        print("before", told["before"], told["drawn_before"], flush=True)
    opened = {given.checkpoint} | {path for pack in rendered + photographs + checked for path in (pack.path, pack.path.with_suffix(".json"))}
    told["opened"] |= {path.name: digest(path) for path in sorted(opened) if path.name not in told["opened"]}

    def store() -> None:
        torch.save({"network": own.state_dict(), "optimiser": optimiser.state_dict(), "step": step}, run / "last.part")
        (run / "last.part").rename(stored)
        log.write_text(json.dumps(told, indent=1) + "\n", encoding="utf-8")

    sampler = RandomSampler(whole, replacement=True, num_samples=max(1, given.steps - step) * given.jobs)  # type: ignore[arg-type]
    jobs = DataLoader(whole, given.jobs, sampler=sampler, num_workers=config["workers"], drop_last=True)
    total, compiled = 0.0, 0.0
    for images, present, tokens, photographed in jobs:
        if step >= given.steps:
            break
        images, present, tokens, photographed = (one.to(device) for one in (images, present, tokens, photographed))
        seen = data.appearance(images, photographed)
        many_seen, many_present = seen.repeat_interleave(DRAWN, 0), present.repeat_interleave(DRAWN, 0)
        own.eval()
        with torch.autocast(device, torch.bfloat16):
            found = decoding.decode(own, many_seen, many_present, longest, TEMPERATURE)
        wanted = [decoding.told(row) for row in tokens for _ in range(DRAWN)]
        earned = torch.tensor(rewards(given.compiler, [decoding.told(row) for row in found.tokens], wanted), device=device).reshape(-1, DRAWN)
        # Only what earned more than the mean of its job counts. To make the rest unlikelier has no bound, and the network then soon gives no part at all.
        better = ((earned - earned.mean(1, keepdim=True)) / (earned.std(1, keepdim=True) + 0.05)).clamp(min=0).flatten()
        own.train()
        with torch.autocast(device, torch.bfloat16):
            likely = likelihoods(own, many_seen, many_present, found)
            real = found.tokens[:, 1:] != data.PAD
            drawn = -(better[:, None] * likely * real).sum() / real.sum()
            short = tokens[:, : int((tokens != data.PAD).sum(1).max())]
            recorded = torch.nn.functional.cross_entropy(own(seen, present, short[:, :-1]).float().flatten(0, 1), short[:, 1:].flatten(), ignore_index=data.PAD)
        for group in optimiser.param_groups:
            group["lr"] = rate(step, given.steps, given.rate)
        optimiser.zero_grad(set_to_none=True)
        (drawn + RECORDED * recorded).backward()  # type: ignore[no-untyped-call]
        torch.nn.utils.clip_grad_norm_(own.parameters(), 1.0)
        optimiser.step()
        step += 1
        total, compiled = total + float(earned.mean()) / TOLD, compiled + float((earned > 0).float().mean()) / TOLD
        if step % TOLD == 0:
            told["lines"].append([step, round(total, 4), round(compiled, 4)])
            print(*told["lines"][-1], flush=True)
            total, compiled = 0.0, 0.0
        if step % STORED == 0:
            store()
    told |= {"after": held_out(own, test, given.compiler, device), "drawn_after": held_out(own, test, given.compiler, device, HELD_OUT_DRAWN), "weights_after": fingerprint(own)}
    torch.save({"network": own.state_dict(), "shape": config["shape"]}, run / "final.pt")
    store()
    print(json.dumps({"step": step, **{key: told[key] for key in ("before", "after", "drawn_before", "drawn_after")}}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
