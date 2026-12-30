"""Pack the photographs whose cameras were found as training reads them: `pack_photographs.py PHOTOGRAPHS PARTS OUT`.

A part is left out unless all four of its cameras were found, since its frame is that of the primary view.
"""

from __future__ import annotations

import argparse
import io
import json
import sys
import tarfile
import zlib
from pathlib import Path

import numpy as np
from PIL import Image

import turning
from packs import Writer

SIDE = 256


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", help="what photographs.py wrote")
    parser.add_argument("parts", help="a file of kept parts")
    parser.add_argument("out", help="the name of the pack, without an ending")
    given = parser.parse_args()
    archive, listed, out = given.archive, given.parts, given.out
    rows = [json.loads(line) for line in Path(listed).read_text(encoding="utf-8").splitlines()]
    target = Writer(Path(out))
    with tarfile.open(archive) as source:
        told = source.extractfile("poses.json")
        assert told is not None
        poses = json.load(told)
        for row in rows:
            views = poses["parts"].get(row["uuid"], {"views": []})["views"]
            if len(views) != 4 or min(view["fit"] for view in views) < poses["fit"]:
                continue
            contents = {}
            for at, view in enumerate(views):
                photo = source.extractfile(f"{row['uuid']}/{view['view']}.png")
                assert photo is not None
                image = np.asarray(Image.open(io.BytesIO(photo.read())).resize((SIDE, SIDE), Image.Resampling.BOX))
                contents[f"image-{at}"] = zlib.compress(image.tobytes(), 6)
            target.add({"uuid": row["uuid"], "key": turning.key(row["tokens"]), "tokens": row["tokens"], "turns": [view["rotation"] for view in views], "photographs": True}, contents)
    target.close()
    print(json.dumps({"parts": len(target.rows)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
