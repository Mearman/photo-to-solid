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


def exact_kernel(folder: Path) -> None:
    """The exact worker's bridge in one file, and the kernel that it loads when a part is first exported, under `kernel/` with the digests that the bridge checks."""
    package = ROOT / "packages/brep-worker"
    run("npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund", cwd=package)
    run("npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund")
    run("node", str(ROOT / "node_modules/esbuild/bin/esbuild"), "packages/brep-worker/src/index.js", "--bundle", "--format=esm", "--target=es2022", "--log-level=warning", f"--outfile={folder / 'bridge.js'}")
    entries = json.loads((ROOT / "manifests/deps.json").read_text(encoding="utf-8"))["entries"]
    entry = next(item for item in entries if item["name"] == "replicad-opencascadejs")
    (folder / "kernel").mkdir(exist_ok=True)
    pins = {}
    for part, end in (("module", ".wasm"), ("loader", ".js")):
        pinned = next(item for item in entry["files"] if item["path"].endswith(end))
        source = package / "node_modules/replicad-opencascadejs" / pinned["path"]
        if hashlib.sha256(source.read_bytes()).hexdigest() != pinned["sha256"]:
            raise SystemExit(f"{source} does not have its pinned digest")
        shutil.copyfile(source, folder / "kernel" / source.name)
        # The browser resolves the address from the folder of the application.
        pins[part] = {"url": f"kernel/{source.name}", "sha256": pinned["sha256"], "bytes": pinned["bytes"]}
    (folder / "pins.json").write_text(json.dumps(pins) + "\n", encoding="utf-8")


def build(folder: Path) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    run("cargo", "build", "--release", "--locked", "-p", "application-web", "--target", "wasm32-unknown-unknown")
    run("wasm-bindgen", "--target", "web", "--out-dir", str(folder), "--out-name", "application_web", str(ROOT / "target/wasm32-unknown-unknown/release/application_web.wasm"))
    for name in ("style.css", "main.js"):
        shutil.copyfile(ROOT / "apps/ui" / name, folder / name)
    for name in ("transport.js", "worker.js", "service-worker.js", "manifest.webmanifest"):
        shutil.copyfile(ROOT / "apps/pwa" / name, folder / name)
    shutil.copyfile(ROOT / "apps/desktop/icons/icon.png", folder / "icon.png")
    # The page of the web application loads its transport before the shared script, and states what makes it installable.
    page = (ROOT / "apps/ui/index.html").read_text(encoding="utf-8")
    added = '<link rel="manifest" href="manifest.webmanifest">\n  <script type="module" src="transport.js"></script>\n  <script type="module">navigator.serviceWorker.register(\'service-worker.js\');</script>\n</head>'
    (folder / "index.html").write_text(page.replace("</head>", added), encoding="utf-8")
    manifold = ROOT / "crates/manifold-adapter"
    run("npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund", cwd=manifold)
    for name in ("manifold.js", "manifold.wasm"):
        shutil.copyfile(manifold / "node_modules/manifold-3d" / name, folder / name)
    exact_kernel(folder)
    listed = sorted(path.relative_to(folder).as_posix() for path in folder.rglob("*") if path.is_file() and path.name not in ("files.json", "service-worker.js"))
    (folder / "files.json").write_text(json.dumps([".", *listed]) + "\n", encoding="utf-8")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: build_pwa.py FOLDER")
    build(Path(sys.argv[1]).resolve())
