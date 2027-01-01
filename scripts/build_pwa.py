#!/usr/bin/env python3
"""The parts of the Progressive Web App that `scripts/build_dist.py` puts into its bundle: the module of `crates/application-web`, bound for the browser with `wasm-bindgen`, the shared page of `apps/ui`, the workers of `apps/pwa`, and the list of files that the service worker keeps."""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def run(*command: str, cwd: Path = ROOT) -> None:
    subprocess.run(command, cwd=cwd, check=True)


# The scripts that the page or a new worker starts with.
STARTED = ("main.js", "service-worker.js", "transport.js", "worker.js")


def pins(kernel: str) -> dict[str, object]:
    """Where the exact kernel lies beneath the address `kernel`, which the browser resolves from the folder of the application, with the digests that the bridge checks."""
    entries = json.loads((ROOT / "manifests/deps.json").read_text(encoding="utf-8"))["entries"]
    entry = next(item for item in entries if item["name"] == "replicad-opencascadejs")
    found = {}
    for part, end in (("module", ".wasm"), ("loader", ".js")):
        pinned = next(item for item in entry["files"] if item["path"].endswith(end))
        found[part] = {"url": f"{kernel}/{Path(pinned['path']).name}", "sha256": pinned["sha256"], "bytes": pinned["bytes"]}
    return found


def shell(folder: Path, manifold: str, bridge: str, kernel: str, licences: str, tables: list[str]) -> None:
    """The page, its scripts, and what makes it installable, for a layout in which the modules of the stages lie at `manifold`, `bridge`, and beneath `kernel`, the list of licences at `licences`, and the two tables of the weights at `tables`."""
    folder.mkdir(parents=True, exist_ok=True)
    for name in ("style.css", "main.js"):
        shutil.copyfile(ROOT / "apps/ui" / name, folder / name)
    for name in ("transport.js", "worker.js", "service-worker.js", "manifest.webmanifest"):
        shutil.copyfile(ROOT / "apps/pwa" / name, folder / name)
    shutil.copyfile(ROOT / "apps/desktop/icons/icon.png", folder / "icon.png")
    # The page of the web application loads its transport before the shared script, and states what makes it installable.
    page = (ROOT / "apps/ui/index.html").read_text(encoding="utf-8")
    added = '<link rel="manifest" href="manifest.webmanifest">\n  <script type="module" src="transport.js"></script>\n</head>'
    (folder / "index.html").write_text(page.replace("</head>", added), encoding="utf-8")
    (folder / "modules.js").write_text(f"export {{ default as Module }} from '{manifold}';\nexport const bridge = () => import('{bridge}');\nexport const licences = '{licences}';\nexport const tables = {json.dumps(tables)};\n", encoding="utf-8")
    (folder / "pins.json").write_text(json.dumps(pins(kernel)) + "\n", encoding="utf-8")


def keep_offline(folder: Path, beside: list[str], on_demand: list[str]) -> None:
    """Write into the service worker what it keeps: at its installation the files of the folder and those at the addresses `beside` it, and at their first use those at the addresses `on_demand`."""
    listed = sorted(path.relative_to(folder).as_posix() for path in folder.rglob("*") if path.is_file() and path.name != "service-worker.js" and path.relative_to(folder).parts[0] != "kernel")
    worker = folder / "service-worker.js"
    text = worker.read_text(encoding="utf-8")
    for empty, filled in (("precacheAndRoute([]);", f"precacheAndRoute({json.dumps([{'url': url} for url in ['.', *listed, *beside]])});"), ("const ON_DEMAND = [];", f"const ON_DEMAND = {json.dumps(on_demand)};")):
        if text.count(empty) != 1:
            raise SystemExit(f"the service worker has not one `{empty}`")
        text = text.replace(empty, filled)
    worker.write_text(text, encoding="utf-8")


def bind(wasm: Path, folder: Path) -> None:
    """Bind the compiled application for the browser."""
    run("wasm-bindgen", "--target", "web", "--out-dir", str(folder), "--out-name", "application_web", str(wasm))
