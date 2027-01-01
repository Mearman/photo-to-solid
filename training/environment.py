"""The Python environments of the training code, built from its lockfiles: `environment.py prepare|train` prints the interpreter.

An environment stands on the packages of the interpreter that builds it, so that the PyTorch that a machine already has, of the pinned release and for its own hardware, is not fetched again. It is built again when its lockfile changes.
"""

from __future__ import annotations

import hashlib
import importlib.metadata
import re
import shutil
import subprocess
import sys
import tempfile
import venv
from pathlib import Path

HERE = Path(__file__).resolve().parent
FOLDER = HERE.parent / "target/training-python"
TORCH = "https://download.pytorch.org/whl/cu134"


def missing(lock: str) -> str:
    """The entries of a lockfile whose release this interpreter lacks. A build of the pinned release for other hardware counts."""
    wanted = []
    for entry in re.split(r"\n(?=[A-Za-z0-9])", "\n" + re.sub(r"^\s*#.*\n", "", lock, flags=re.MULTILINE)):
        pin = re.match(r"\s*([A-Za-z0-9._-]+)==([^\s;+]+)", entry)
        if pin is None:
            continue
        try:
            here = importlib.metadata.version(pin[1]).partition("+")[0]
        except importlib.metadata.PackageNotFoundError:
            here = ""
        if here != pin[2]:
            wanted.append(entry.strip())
    names = {re.split("==", entry)[0].lower() for entry in wanted}
    if "torch" not in names:
        # What only another build of PyTorch depends on.
        wanted = [entry for entry in wanted if not re.match(r"nvidia-|cuda-|cupti-|triton|pyelftools", entry)]
    return "\n".join(wanted) + "\n"


def interpreter(name: str) -> Path:
    """The interpreter of an environment, which is built where it is not there yet."""
    lock = (HERE / f"requirements-{name}.txt").read_text(encoding="utf-8")
    folder = FOLDER / f"{name}-{hashlib.sha256((lock + sys.version + sys.prefix).encode()).hexdigest()[:12]}"
    python = folder / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
    if (folder / "whole").exists():
        return python
    shutil.rmtree(folder, ignore_errors=True)
    venv.create(folder, system_site_packages=True, with_pip=True)
    # A virtual environment inherits the packages of the installation and not those of another one round it.
    inherited = [path for path in sys.path if path.endswith("site-packages")]
    site = subprocess.run([str(python), "-c", "import sysconfig; print(sysconfig.get_path('purelib'))"], check=True, capture_output=True, text=True).stdout.strip()
    Path(site, "inherited.pth").write_text("\n".join(inherited) + "\n", encoding="utf-8")
    with tempfile.NamedTemporaryFile("w", suffix=".txt", encoding="utf-8") as listed:
        listed.write(missing(lock))
        listed.flush()
        subprocess.run([str(python), "-m", "pip", "install", "--quiet", "--disable-pip-version-check", "--no-deps", "--require-hashes", "--extra-index-url", TORCH, "-r", listed.name], check=True, stdout=sys.stderr)
    (folder / "whole").touch()
    return python


if __name__ == "__main__":
    print(interpreter(sys.argv[1]))
