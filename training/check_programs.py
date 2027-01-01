"""Compile converted programs and keep those that give the same solid: `check_programs.py COMPILER IN OUT REPORT`.

A feature that changes nothing, such as a cut beside the part, is left out, since the default compiler refuses it (`A-023`). OUT holds the parts that a decoder can learn. REPORT holds the count of every outcome.
"""

from __future__ import annotations

import argparse
import collections
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

import parts

# The seconds that the compiler may take, and those for each part.
PATIENCE, EACH = 10.0, 0.05
# The most tokens of a part, with its start and end.
LONGEST = 384
# How far the volume of a converted part may be from that of the program's own solid, as a share of it. Where only extents are published, how far each may be, in the units of the part.
VOLUME = 0.01
# The least overlap of a part whose numbers were rounded with the exact one.
OVERLAP = 0.85
Json = dict[str, Any]


def compiled(command: list[str], lines: list[Json]) -> list[Json]:
    """What the compiler says of each line, in order. A part that holds it up is refused, as a time limit refuses it in the application."""
    text = "".join(json.dumps(line) + "\n" for line in lines)
    with tempfile.TemporaryFile("w+") as told:
        running = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=told, text=True)
        try:
            running.communicate(text, timeout=PATIENCE + EACH * len(lines))
        except subprocess.TimeoutExpired:
            running.kill()
            running.wait()
        else:
            if running.returncode:
                raise SystemExit(f"{command[0]} ended with {running.returncode}")
        told.seek(0)
        # The last line of a compiler that was stopped may be cut short.
        found = [json.loads(line) for line in told.read().split("\n")[:-1]]
    answers = {int(answer["line"]): answer for answer in found}
    return [answers.get(at, {"valid": False, "reason": "too slow", "line": at}) for at in range(len(lines))]


def flat(own: Json) -> list[int]:
    return [parts.WORDS["start"], *(token for feature in own["tokens"] for token in feature), parts.WORDS["end"]]


def settled(compiler: str, rows: list[Json], given: str, count: collections.Counter[str]) -> list[Json]:
    """The rows that compile, without the features that change nothing."""
    done: list[Json] = []
    while rows:
        lines = [{"given": {given: flat(row) if given == "tokens" else row["part"]}, **({"reference": {"part": row["exact"]}} if "exact" in row else {})} for row in rows]
        again: list[Json] = []
        for row, answer in zip(rows, compiled([compiler], lines)):
            if answer["valid"]:
                done.append({**row, "answer": answer})
                continue
            lost = re.search(r"`feature-(\d+)` failed: it changes nothing", answer["reason"])
            if lost and len(row["part"]["features"]) > 1 and lost[1] != "1":
                at = int(lost[1]) - 1
                kept = [feature for index, feature in enumerate(row["part"]["features"]) if index != at]
                row["part"] = {"features": [{**feature, "name": f"feature-{index + 1}"} for index, feature in enumerate(kept)]}
                if "tokens" in row:
                    row["tokens"] = row["tokens"][:at] + row["tokens"][at + 1 :]
                again.append(row)
            else:
                count["refused: " + re.sub(r"-?\d+(\.\d+)?(e-?\d+)?", "N", answer["reason"])[-70:]] += 1
        rows = again
    return done


def agrees(row: Json) -> bool:
    """Whether the compiled part is the solid that its source tells of."""
    if "volume" in row:
        return bool(abs(row["answer"]["volume"] / row["volume"] - 1) <= VOLUME)
    found = [two - one for one, two in zip(row["answer"]["low"], row["answer"]["high"])]
    return all(abs(one - two) <= VOLUME for one, two in zip(found, row["extent"]))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", help="the built example compile_parts")
    parser.add_argument("source", help="what a conversion wrote")
    parser.add_argument("target", help="the parts that are kept")
    parser.add_argument("report", help="the count of every outcome")
    given = parser.parse_args()
    compiler, source, target, report = given.compiler, given.source, given.target, given.report
    rows = [json.loads(line) for line in Path(source).read_text(encoding="utf-8").splitlines()]
    count: collections.Counter[str] = collections.Counter()
    reasons: collections.Counter[str] = collections.Counter()
    for row in rows:
        for kind in ("unsupported", "unread", "broken", "unsuited"):
            if kind in row:
                count[kind] += 1
                reasons[f"{kind}: {row[kind]}"[:80]] += 1
    # A part that no decoder here can hold is not compiled, since a few of the longest take most of the time.
    held = [row for row in rows if "part" in row and ("tokens" not in row or len(flat(row)) <= LONGEST)]
    exact = settled(compiler, held, "part", reasons)
    same = [row for row in exact if agrees(row)]
    learnt = [{**row, "exact": row["part"]} for row in same if "tokens" in row]
    kept = [row for row in settled(compiler, learnt, "tokens", reasons) if "shared" in row["answer"] and row["answer"]["shared"] / row["answer"]["together"] >= OVERLAP]
    with Path(target).open("w", encoding="utf-8") as out:
        for row in kept:
            out.write(json.dumps({"uuid": row["uuid"], "tokens": flat(row), "extent": row["extent"]}) + "\n")
    found = {
        "programs": len(rows), "broken": count["broken"], "unsupported": count["unsupported"], "unread": count["unread"],
        "too_long": sum("part" in row for row in rows) - len(held), "compiled": len(exact), "same_solid": len(same), "beyond_tokens": count["unsuited"], "kept": len(kept), "reasons": dict(reasons.most_common(40)),
    }
    Path(report).write_text(json.dumps(found, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(found))
    return 0


if __name__ == "__main__":
    sys.exit(main())
