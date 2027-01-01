"""Train a decoder of parts, alone or from a teacher: `train_decoder.py CONFIG RUN`.

CONFIG is a JSON file that names the sizes of the network, the steps, the packs of rendered parts and of photographs, the parts that are held out, and the checkpoint of the teacher where there is one. A run continues from its last checkpoint, since a job on a shared cluster ends after its time. RUN holds that checkpoint and `log.json` with the held-out loss before and after, and every file that the run opened, which the lineage manifest is held against (`A-096`).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import signal
import sys
from pathlib import Path
from typing import Any

import torch
from torch import Tensor
from torch.utils.data import ConcatDataset, DataLoader, Dataset, RandomSampler

import data
import models
import parts
from packs import Pack
from packs import packs as packed

Json = dict[str, Any]
CONFIGS = Path(__file__).resolve().parent.parent / "configs"
# The steps after which a run is stored, and those between two lines of the log.
STORED, TOLD = 1000, 100
# The share of the loss that follows the teacher's scores instead of the recorded token.
FOLLOWED = 0.5


def narrowed(device: str) -> torch.autocast:
    """Computes in 16 bits on a GPU. A processor computes in 32 bits, since one without instructions for the 16 bits takes far more work with them."""
    return torch.autocast(device, torch.bfloat16, enabled=device == "cuda")


def digest(path: Path) -> str:
    found = hashlib.sha256()
    with path.open("rb") as source:
        while block := source.read(1 << 22):
            found.update(block)
    return found.hexdigest()


def fingerprint(own: torch.nn.Module) -> str:
    """The digest of a network's numbers."""
    found = hashlib.sha256()
    for name, numbers in sorted(own.state_dict().items()):
        found.update(name.encode())
        found.update(numbers.detach().cpu().contiguous().numpy().tobytes())
    return found.hexdigest()


def seeing(own: torch.nn.Module) -> int:
    """How many numbers turn an image into what the rest of a network reads: those of its eyes, and in a decoder of parts also those that make the keys and values of every layer from them, since its eye gives these (`A-157`)."""
    made = (".cross.key.", ".cross.value.") if isinstance(own, models.CadDecoder) else ()
    return sum(numbers.numel() for name, numbers in [*own.named_parameters(), *own.named_buffers()] if name.startswith("eyes.") or any(part in name for part in made))


def begun(own: torch.nn.Module) -> Json:
    """What a run's lineage states of its start: the files that fix how it will be judged, and the numbers that it changes (`A-096`)."""
    return {"judged_by": {name: digest(CONFIGS / f"{name}.json") for name in ("eval", "limits")}, "weights_before": fingerprint(own)}


def network(shape: Json, checkpoint: Path | None) -> models.CadDecoder:
    own = models.CadDecoder(models.Shape(**shape))
    if checkpoint is not None:
        own.load_state_dict(torch.load(checkpoint, weights_only=True, map_location="cpu")["network"])
    return own


def loss_of(scores: Tensor, wanted: Tensor, taught: Tensor | None) -> Tensor:
    """The loss of the next tokens. A token that the grammar bars costs nothing extra here, since decoding masks it."""
    scores, flat = scores.float().flatten(0, 1), wanted.flatten()
    loss = torch.nn.functional.cross_entropy(scores, flat, ignore_index=data.PAD)
    if taught is None:
        return loss
    real = flat != data.PAD
    followed = torch.nn.functional.kl_div(torch.log_softmax(scores[real], -1), torch.log_softmax(taught.float().flatten(0, 1)[real], -1), reduction="batchmean", log_target=True)
    return (1 - FOLLOWED) * loss + FOLLOWED * followed


@torch.no_grad()
def held_out(own: models.CadDecoder, jobs: DataLoader[Any], device: str) -> float:
    """The mean loss for each token of the held-out jobs, under a light that never changes."""
    own.eval()
    total, count = 0.0, 0
    for images, present, tokens, photographed in jobs:
        images, present, tokens = images.to(device), present.to(device), tokens.to(device)
        with narrowed(device):
            scores = own(data.appearance(images, photographed.to(device), still=True), present, tokens[:, :-1])
        total += float(torch.nn.functional.cross_entropy(scores.float().flatten(0, 1), tokens[:, 1:].flatten(), ignore_index=data.PAD, reduction="sum"))
        count += int((tokens[:, 1:] != data.PAD).sum())
    own.train()
    return total / count


def rate(step: int, steps: int, highest: float) -> float:
    warm = min(1000, steps // 10 + 1)
    return highest * min((step + 1) / warm, 0.5 * (1 + math.cos(math.pi * min(step / steps, 1))) + 0.01)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path, help="the JSON file of the run")
    parser.add_argument("run", type=Path, help="the folder of the run, which continues where it holds a checkpoint")
    given = parser.parse_args()
    config: Json = json.loads(given.config.read_text(encoding="utf-8"))
    run: Path = given.run
    run.mkdir(parents=True, exist_ok=True)
    device = "cuda" if torch.cuda.is_available() else "cpu"
    # cuDNN compiles its attention again for every new length of a batch, and the lengths of parts vary.
    torch.backends.cuda.enable_cudnn_sdp(False)
    torch.manual_seed(config["seed"])
    longest = config["shape"]["longest"]
    barred = set(config["held_out"])
    folder = Path(config["data"])

    def packs(patterns: list[str]) -> list[Pack]:
        return [pack for pattern in patterns for pack in packed(folder, pattern, barred)]

    rendered, photographs = packs(config["rendered"]), packs(config["photographs"])
    sets: list[Dataset[Any]] = [data.Parts(rendered, longest)]
    if photographs:
        # Photographs are few, so each is taken often enough to be the stated share of the jobs.
        few = data.Parts(photographs, longest)
        sets.append(data.Parts(photographs, longest, repeat=max(1, round(len(sets[0]) * config["photograph_share"] / len(few)))))  # type: ignore[arg-type]
    whole: Dataset[Any] = ConcatDataset(sets)
    # The held-out loss is that of rendered parts that no pack of training holds, so that it says nothing about the real-photo splits before they are judged.
    checked = packs(config["checked"])
    taught_keys = {row["key"] for pack in rendered + photographs for row in pack.rows}
    for pack in checked:
        pack.rows = [row for row in pack.rows if row["key"] not in taught_keys][: config["checked_parts"]]
    test = DataLoader(data.Parts(checked, longest, views=1, seed=1), batch_size=config["batch"], num_workers=2)

    base, teacher = config.get("base"), config.get("teacher")
    own = network(config["shape"], None)
    if config["shape"]["encoder"] == "dino" and base:
        own.eyes.encoder.load(torch.load(base, weights_only=True, map_location="cpu"))
    own = own.to(device)
    guide = network(teacher["shape"], Path(teacher["checkpoint"])).to(device).eval() if teacher else None
    slow = {id(one) for one in own.eyes.encoder.parameters()} if base else set()
    groups = [{"params": [one for one in own.parameters() if (id(one) in slow) == kind], "scale": scale} for kind, scale in ((False, 1.0), (True, 0.1))]
    optimiser = torch.optim.AdamW([group for group in groups if group["params"]], lr=config["rate"], weight_decay=0.02)
    stored, log = run / "last.pt", run / "log.json"
    step = 0
    opened = {pack.path for pack in rendered + photographs + checked} | {pack.path.with_suffix(".json") for pack in rendered + photographs + checked}
    opened |= {Path(one) for one in (base, teacher and teacher["checkpoint"]) if one}
    if stored.exists():
        last = torch.load(stored, weights_only=True, map_location=device)
        own.load_state_dict(last["network"])
        optimiser.load_state_dict(last["optimiser"])
        step, told = last["step"], json.loads(log.read_text(encoding="utf-8"))
    else:
        told = {"config": config, "opened": {}, "parts": len(sets[0]), **begun(own), "before": held_out(own, test, device), "lines": []}  # type: ignore[arg-type]
    # More packs may have come since the run was last stopped.
    told["opened"] |= {path.name: digest(path) for path in sorted(opened) if path.name not in told["opened"]}

    def store() -> None:
        torch.save({"network": own.state_dict(), "optimiser": optimiser.state_dict(), "step": step}, run / "last.part")
        (run / "last.part").rename(stored)
        log.write_text(json.dumps(told, indent=1) + "\n", encoding="utf-8")

    stopping = False

    def stop(*_: Any) -> None:
        nonlocal stopping
        stopping = True

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGUSR1, stop)
    steps, mean = config["steps"], 0.0
    while step < steps and not stopping:
        for images, present, tokens, photographed in DataLoader(whole, config["batch"], sampler=RandomSampler(whole, replacement=True, num_samples=config["batch"] * (steps - step)), num_workers=config["workers"], pin_memory=True, drop_last=True):  # type: ignore[arg-type]
            images, present, tokens, photographed = (one.to(device, non_blocking=True) for one in (images, present, tokens, photographed))
            # The rest of a batch beyond its longest part says nothing.
            tokens = tokens[:, : int((tokens != data.PAD).sum(1).max())]
            seen = data.appearance(images, photographed)
            for group in optimiser.param_groups:
                group["lr"] = rate(step, steps, config["rate"]) * group["scale"]
            with narrowed(device):
                taught = None
                if guide is not None:
                    with torch.no_grad():
                        taught = guide(seen, present, tokens[:, :-1])
                scores = own(seen, present, tokens[:, :-1])
            loss = loss_of(scores, tokens[:, 1:], taught)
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
            if stopping or step >= steps:
                break
    if step >= steps:
        told |= {"after": held_out(own, test, device), "weights_after": fingerprint(own)}
        torch.save({"network": own.state_dict(), "shape": config["shape"]}, run / "final.pt")
    store()
    print(json.dumps({"step": step, "before": told["before"], "after": told.get("after"), "vocabulary": parts.VOCABULARY}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
