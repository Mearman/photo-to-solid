#!/usr/bin/env python3
"""Builds the Progressive Web App into a folder that any static server serves.

`build_pwa.py FOLDER` compiles `crates/application-web`, binds it for the browser with `wasm-bindgen`, and puts the shared page of `apps/ui`, the workers of `apps/pwa`, the modules that the stages load, and the list of files that the service worker keeps beside it.
"""

from __future__ import annotations

import hashlib
import json
import shutil
import subprocess
import sys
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


def shell(folder: Path, manifold: str, bridge: str, kernel: str) -> None:
    """The page, its scripts, and what makes it installable, for a layout in which the modules of the stages lie at `manifold`, `bridge`, and beneath `kernel`."""
    folder.mkdir(parents=True, exist_ok=True)
    for name in ("style.css", "main.js"):
        shutil.copyfile(ROOT / "apps/ui" / name, folder / name)
    for name in ("transport.js", "worker.js", "service-worker.js", "manifest.webmanifest"):
        shutil.copyfile(ROOT / "apps/pwa" / name, folder / name)
    shutil.copyfile(ROOT / "apps/desktop/icons/icon.png", folder / "icon.png")
    # The page of the web application loads its transport before the shared script, and states what makes it installable.
    page = (ROOT / "apps/ui/index.html").read_text(encoding="utf-8")
    added = '<link rel="manifest" href="manifest.webmanifest">\n  <script type="module" src="transport.js"></script>\n  <script type="module">navigator.serviceWorker.register(\'service-worker.js\');</script>\n</head>'
    (folder / "index.html").write_text(page.replace("</head>", added), encoding="utf-8")
    (folder / "modules.js").write_text(f"export {{ default as Module }} from '{manifold}';\nexport const bridge = () => import('{bridge}');\n", encoding="utf-8")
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


def build(folder: Path) -> None:
    """The application in one flat folder, which any static server serves."""
    folder.mkdir(parents=True, exist_ok=True)
    run("cargo", "build", "--release", "--locked", "-p", "application-web", "--target", "wasm32-unknown-unknown")
    bind(ROOT / "target/wasm32-unknown-unknown/release/application_web.wasm", folder)
    manifold = ROOT / "crates/manifold-adapter"
    run("npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund", cwd=manifold)
    for name in ("manifold.js", "manifold.wasm"):
        shutil.copyfile(manifold / "node_modules/manifold-3d" / name, folder / name)
    exact_kernel(folder)
    shell(folder, "./manifold.js", "./bridge.js", "kernel")
    keep_offline(folder, [], [part["url"] for part in pins("kernel").values()])


def exact_kernel(folder: Path) -> None:
    """The exact worker's bridge in one file, and under `kernel/` the kernel that it loads when a part is first exported, checked against its pinned digests."""
    package = ROOT / "packages/brep-worker"
    run("npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund", cwd=package)
    run("esbuild", "packages/brep-worker/src/index.js", "--bundle", "--format=esm", "--target=es2022", "--log-level=warning", f"--outfile={folder / 'bridge.js'}")
    (folder / "kernel").mkdir(exist_ok=True)
    for pinned in pins("kernel").values():
        source = package / "node_modules/replicad-opencascadejs/dist" / Path(pinned["url"]).name
        if hashlib.sha256(source.read_bytes()).hexdigest() != pinned["sha256"]:
            raise SystemExit(f"{source} does not have its pinned digest")
        shutil.copyfile(source, folder / "kernel" / source.name)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: build_pwa.py FOLDER")
    build(Path(sys.argv[1]).resolve())
