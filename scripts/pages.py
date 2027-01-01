#!/usr/bin/env python3
"""Builds the site that GitHub Pages serves and proves that a site renders the application and registers its service worker.

`pages.py build SITE` builds the web bundle, passes it through the licence gate, and writes `SITE`: the bundle without its build evidence, which is not shipped, with a page at its root that leads to the application. It then checks `SITE` beneath a path, served without a header for isolation.
`pages.py check URL` checks the application that is served at `URL`.
"""

import functools
import http.server
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))

import setup_env  # noqa: E402

ENVIRONMENT = "linux-ci"
BUNDLE = ROOT / "dist/pwa"
# The repository's name, beneath which Pages serves a project's site.
PREFIX = "photo-to-solid"
START = '<!doctype html>\n<meta charset="utf-8">\n<title>Photo to solid</title>\n<meta http-equiv="refresh" content="0; url=photo-to-solid/web/">\n<a href="photo-to-solid/web/">Photo to solid</a>\n'


def run(*command: str) -> None:
    subprocess.run(command, cwd=ROOT, env=setup_env.activated(ENVIRONMENT, dict(os.environ)), check=True)


def check(address: str) -> None:
    run("node", str(ROOT / "scripts/check_pages.cjs"), address)


def build(site: Path) -> None:
    run(sys.executable, "scripts/build_dist.py", "pwa")
    run(sys.executable, "scripts/check_licences.py", "--manifest", "manifests/deps.json", "--bundle", str(BUNDLE))
    shutil.copytree(BUNDLE, site, ignore=lambda folder, _: {"evidence"} if Path(folder) == BUNDLE else set())
    (site / "index.html").write_text(START, encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="served-") as served:
        Path(served, PREFIX).symlink_to(site.resolve(), target_is_directory=True)
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=served)
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                check(f"http://127.0.0.1:{server.server_address[1]}/{PREFIX}/")
            finally:
                server.shutdown()


def main(arguments: list[str]) -> None:
    match arguments:
        case ["build", site]:
            build(Path(site))
        case ["check", address]:
            check(address)
        case _:
            raise SystemExit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
