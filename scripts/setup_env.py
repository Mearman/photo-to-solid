#!/usr/bin/env python3
"""Install what one environment of PLAN.md needs, from pinned versions, and check it.

`setup_env.py ENVIRONMENT` installs into a prefix that the user owns, `~/.cache/photo-to-solid/ENVIRONMENT` unless PHOTO_TO_SOLID_PREFIX names another. `linux-ci`, where the user may use `sudo` without a password, and `windows-ci` also install system packages. Without `sudo`, `linux-ci` needs those packages to be there already, and `--check` fails if one is not. `--check` compares each tool that `tests/fixtures/setup/tools.json` lists for the environment with its pinned version. Python 3.9 can run this file, since a plain host may have nothing newer.
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path
from typing import Callable, Dict

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "tests/fixtures/setup/tools.json"
LOCKS = ROOT / "configs/setup"
WINDOWS = os.name == "nt"
SUFFIX = ".exe" if WINDOWS else ""
# The moment whose Ubuntu archive the system packages come from.
UBUNTU_SNAPSHOT = "20261215T000000Z"
UBUNTU_PACKAGES = ("xvfb", "mesa-vulkan-drivers", "libvulkan1", "vulkan-tools", "libwebkit2gtk-4.1-dev", "libgtk-3-dev", "librsvg2-dev", "libayatana-appindicator3-dev", "libxdo-dev", "webkitgtk-webdriver")
# The pauses in seconds before a download that its server or the connection failed is asked for again.
PAUSES = (5, 20, 60)
ANDROID_IMAGE = "system-images;android-36;google_apis;x86_64"

Variables = Dict[str, str]


def host_triple() -> str:
    """The Rust name of the machine that runs this."""
    machine = {"AMD64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}[platform.machine()]
    return machine + {"Linux": "-unknown-linux-gnu", "Darwin": "-apple-darwin", "Windows": "-pc-windows-msvc"}[platform.system()]


def pins(environment: str) -> dict[str, str]:
    """The pinned version of each tool that the environment needs."""
    listed: dict[str, dict[str, str]] = json.loads(TOOLS.read_text(encoding="utf-8"))
    return listed[environment]


def prefix_of(environment: str) -> Path:
    """The folder that everything is installed into."""
    chosen = os.environ.get("PHOTO_TO_SOLID_PREFIX")
    return Path(chosen) if chosen else Path.home() / ".cache/photo-to-solid" / environment


def activated(environment: str, variables: Variables) -> Variables:
    """`variables` with the environment's own tools put before all others."""
    prefix = prefix_of(environment)
    if not prefix.is_dir():
        return variables
    android = prefix / "android"
    folders = [
        prefix / "venv" / ("Scripts" if WINDOWS else "bin"),
        prefix / "cargo/bin",
        prefix / "bin",
        prefix / "node" / ("" if WINDOWS else "bin"),
        prefix / "npm/node_modules/.bin",
        prefix / "cmake/bin",
        prefix / "kotlin/bin",
        android / "platform-tools",
        android / "emulator",
        android / "cmdline-tools/latest/bin",
    ]
    result = {
        **variables,
        "PATH": os.pathsep.join([*map(str, folders), variables.get("PATH", "")]),
        "CARGO_HOME": str(prefix / "cargo"),
        "RUSTUP_HOME": str(prefix / "rustup"),
        "UV_PYTHON_INSTALL_DIR": str(prefix / "python"),
        "PLAYWRIGHT_BROWSERS_PATH": str(prefix / "browsers"),
        "APPIUM_HOME": str(prefix / "npm"),
        "NODE_PATH": str(prefix / "npm/node_modules"),
        "PHOTO_TO_SOLID_EMSCRIPTEN": str(prefix / "emscripten"),
    }
    # The tree's toolchain file would otherwise let an outer proxy choose another toolchain.
    result.pop("RUSTUP_TOOLCHAIN", None)
    if android.is_dir():
        result |= {"ANDROID_HOME": str(android), "ANDROID_SDK_ROOT": str(android), "ANDROID_AVD_HOME": str(prefix / "avd")}
        java = variables.get("JAVA_HOME_21_X64")
        if java:
            result |= {"JAVA_HOME": java, "PATH": str(Path(java, "bin")) + os.pathsep + result["PATH"]}
    if platform.system() == "Darwin" and "xcode" in pins(environment):
        version = pins(environment)["xcode"]
        for name in (f"Xcode_{version}.app", f"Xcode-{version}.0.app", f"Xcode-{version}.app"):
            if Path("/Applications", name).is_dir():
                result["DEVELOPER_DIR"] = f"/Applications/{name}/Contents/Developer"
    return result


def run(command: list[str], variables: Variables, **options: object) -> None:
    """Run an installer that must succeed."""
    print("+", " ".join(command), flush=True)
    program = shutil.which(command[0], path=variables.get("PATH")) or command[0]
    subprocess.run([program, *command[1:]], env=variables, check=True, **options)  # type: ignore[call-overload]


def asks(command: list[str], variables: Variables) -> str:
    """What a program prints when asked for its version."""
    program = shutil.which(command[0], path=variables.get("PATH"))
    if program is None:
        return f"{command[0]} is not installed"
    result = subprocess.run([program, *command[1:]], env=variables, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, cwd=ROOT)
    return result.stdout.decode("utf-8", "replace").strip()


# ---- Downloads

ARCHIVES: dict[str, dict[str, tuple[str, str]]] = {
    "rustup": {
        "x86_64-unknown-linux-gnu": ("https://static.rust-lang.org/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init", "b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55"),
        "aarch64-unknown-linux-gnu": ("https://static.rust-lang.org/rustup/archive/1.29.3/aarch64-unknown-linux-gnu/rustup-init", "9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282"),
        "aarch64-apple-darwin": ("https://static.rust-lang.org/rustup/archive/1.29.3/aarch64-apple-darwin/rustup-init", "63752a1919a3a4793173ec70f8f212621a7ce38ba6a246095984482f4de20f9f"),
        "x86_64-pc-windows-msvc": ("https://static.rust-lang.org/rustup/archive/1.29.3/x86_64-pc-windows-msvc/rustup-init.exe", "38027d51d69a5d05493627a0634dbea52d6cd793c8f072d2373d3f4163eec7db"),
    },
    "uv": {
        "x86_64-unknown-linux-gnu": ("https://github.com/astral-sh/uv/releases/download/0.13.7/uv-x86_64-unknown-linux-gnu.tar.gz", "c5221ff41b7892bfc223543883600125f6a47fe845093e0f5bdff4f359196d83"),
        "aarch64-unknown-linux-gnu": ("https://github.com/astral-sh/uv/releases/download/0.13.7/uv-aarch64-unknown-linux-gnu.tar.gz", "71279f8d3c67241e807b9d8db872d1bf541579fb9f08b7d1eb1682196d1e57dc"),
        "aarch64-apple-darwin": ("https://github.com/astral-sh/uv/releases/download/0.13.7/uv-aarch64-apple-darwin.tar.gz", "81b811b57e4624df7ed3aac148e0359100d9962f3d9dce00aec533dc2e086731"),
        "x86_64-pc-windows-msvc": ("https://github.com/astral-sh/uv/releases/download/0.13.7/uv-x86_64-pc-windows-msvc.zip", "0cdc5b38fe5a8168ed6a25814f5ba43c21d313dd3187314fccb37b7cec46e021"),
    },
    "node": {
        "x86_64-unknown-linux-gnu": ("https://nodejs.org/dist/v26.14.0/node-v26.14.0-linux-x64.tar.gz", "a7fa9204c3f21869de0e3e6658ad8fbd119ade99de373d5791c3b72a7f34341c"),
        "aarch64-apple-darwin": ("https://nodejs.org/dist/v26.14.0/node-v26.14.0-darwin-arm64.tar.gz", "1c65aaa7d4f1a86e3448f09c536ea45f6e23e2ef472390eee080e9a8deb9a1fe"),
        "x86_64-pc-windows-msvc": ("https://nodejs.org/dist/v26.14.0/node-v26.14.0-win-x64.zip", "3a86e25cddbf8d669289f91130c59ba6b0d4a0f4726a5a1d85f26ea50806920c"),
    },
    "cargo-deny": {
        "x86_64-unknown-linux-gnu": ("https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz", "f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c"),
    },
    "wasm-bindgen": {
        "x86_64-unknown-linux-gnu": ("https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.130/wasm-bindgen-0.2.130-x86_64-unknown-linux-musl.tar.gz", "9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f"),
        "aarch64-apple-darwin": ("https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.130/wasm-bindgen-0.2.130-aarch64-apple-darwin.tar.gz", "b90ddb9357f584b1af897d58ad77e4cce2b48fc17e2a967bc249a87f72809444"),
    },
    "cmake": {
        "x86_64-unknown-linux-gnu": ("https://github.com/Kitware/CMake/releases/download/v4.5.1/cmake-4.5.1-linux-x86_64.tar.gz", "83b71181fb62b4fe8f26067a9321448572e7a43bd04ff6c7f54a24c33698f16d"),
    },
    # The two releases that the browser modules of the geometry kernels were built with, each named by its commit.
    "emscripten-clipper2": {
        "x86_64-unknown-linux-gnu": ("https://storage.googleapis.com/webassembly/emscripten-releases-builds/linux/df7d4d811503e86e7728326e3eabbc383cb8042d/wasm-binaries.tar.xz", "38148e69fd718e81de6edc3bc03b1851da436b145caa3c90544f128279eaac75"),
    },
    "emscripten-manifold": {
        "x86_64-unknown-linux-gnu": ("https://storage.googleapis.com/webassembly/emscripten-releases-builds/linux/0a320d2395858e63288b3632b81535444ca2c59d/wasm-binaries.tar.xz", "e4982d48f5e7796526fbdeb719b2e437991cb41f7d658e6c29e333394d17a681"),
    },
    "kotlin": {
        "x86_64-unknown-linux-gnu": ("https://github.com/JetBrains/kotlin/releases/download/v2.5.0/kotlin-compiler-2.5.0.zip", "eed3e0c994d7588d27f74e80c5623a97118006d78ed2c5bb756af97903815a27"),
    },
    "android-emulator": {
        "x86_64-unknown-linux-gnu": ("https://dl.google.com/android/repository/emulator-linux_x64-16970787.zip", "a4405349d8a9c52136ab7861e5331dc40e85574bd91cb8889a298a2ff4c52e26"),
    },
    "adb": {
        "x86_64-unknown-linux-gnu": ("https://dl.google.com/android/repository/platform-tools_r37.0.4-linux.zip", "dc3b78d8707b2163a510bc6a4715315e7735df71282d5112544fceeb96ad9ec8"),
    },
    "sdkmanager": {
        "x86_64-unknown-linux-gnu": ("https://dl.google.com/android/repository/commandlinetools-linux-17093898_latest.zip", "c71a5ad028f8cd0ed744b0876beb0007f93d082a7ba3e215685bb2b6420da9d3"),
    },
    "windows-app-runtime": {
        "x86_64-pc-windows-msvc": ("https://download.microsoft.com/download/81f35163-9c63-4b4d-a293-6dcf1b32320a/WindowsAppRuntimeInstall-x64.exe", "908e9a8ed8ad2ac765d6679543b0758812437e3ad6e3223f08d1730635cec8ec"),
    },
}


def download(tool: str, folder: Path) -> Path:
    """Fetch a tool's archive for this machine and check its digest."""
    url, digest = ARCHIVES[tool][host_triple()]
    path = folder / url.rsplit("/", 1)[1]
    print("+ fetch", url, flush=True)
    for pause in (*PAUSES, None):
        try:
            with urllib.request.urlopen(url) as response, path.open("wb") as file:
                shutil.copyfileobj(response, file)
                # A connection that closes early ends the copy like a whole answer, with some of it still to come.
                if response.length:
                    raise http.client.IncompleteRead(b"", response.length)
            break
        except (urllib.error.URLError, ConnectionError, http.client.IncompleteRead) as error:
            # An answer that is no failure of the server's own stays the same when it is asked again.
            if pause is None or (isinstance(error, urllib.error.HTTPError) and error.code < 500):
                raise
            print(f"{url}: {error}, again in {pause} seconds", flush=True)
            time.sleep(pause)
    found = hashlib.sha256(path.read_bytes()).hexdigest()
    if found != digest:
        raise SystemExit(f"{url} has digest {found} and not {digest}")
    return path


def unpack(archive: Path, target: Path, inner: bool = True) -> None:
    """Unpack an archive to `target`, without its single outer folder where it has one and `inner` is set."""
    with tempfile.TemporaryDirectory(dir=target.parent) as name:
        folder = Path(name)
        if archive.suffix == ".zip":
            with zipfile.ZipFile(archive) as bundle:
                for item in bundle.infolist():
                    path = Path(bundle.extract(item, folder))
                    mode = item.external_attr >> 16
                    if mode and not item.is_dir():
                        path.chmod(mode & 0o777)
        else:
            with tarfile.open(archive) as bundle:
                bundle.extractall(folder, filter="data")
        contents = list(folder.iterdir())
        source = contents[0] if inner and len(contents) == 1 and contents[0].is_dir() else folder
        if target.exists():
            shutil.rmtree(target)
        shutil.copytree(source, target, symlinks=True)


# ---- Installers. Each leaves an installation that is already right as it is.


def install_rust(environment: str, prefix: Path, variables: Variables, scratch: Path) -> None:
    version = pins(environment)["rustc"]
    if not (prefix / f"cargo/bin/rustup{SUFFIX}").exists():
        installer = download("rustup", scratch)
        installer.chmod(0o755)
        run([str(installer), "-y", "--no-modify-path", "--profile", "minimal", "--default-toolchain", "none"], {**variables, "RUSTUP_INIT_SKIP_PATH_CHECK": "yes"})
    toolchain = (ROOT / "rust-toolchain.toml").read_text(encoding="utf-8")
    if f'channel = "{version}"' not in toolchain:
        raise SystemExit("rust-toolchain.toml pins another version than the tool list")
    # With no argument it installs the toolchain, components, and targets that the tree's toolchain file names.
    run(["rustup", "toolchain", "install", "--no-self-update"], variables, cwd=ROOT)


def install_binary(tool: str, prefix: Path, scratch: Path) -> None:
    """Install the programs of an archive into the prefix's `bin`."""
    unpack(download(tool, scratch), scratch / tool)
    (prefix / "bin").mkdir(exist_ok=True)
    for path in (scratch / tool).iterdir():
        if os.access(path, os.X_OK) and path.is_file():
            shutil.copy(path, prefix / "bin" / path.name)


def install_python(environment: str, prefix: Path, variables: Variables, scratch: Path) -> None:
    version = pins(environment)["python"]
    install_binary("uv", prefix, scratch)
    run(["uv", "python", "install", "--quiet", version], variables)
    venv = prefix / "venv"
    run(["uv", "venv", "--quiet", "--allow-existing", "--python", version, "--managed-python", str(venv)], variables)
    if WINDOWS:
        # Every suite calls `python3`, which a Windows installation does not have.
        shutil.copy(venv / "Scripts/python.exe", venv / "Scripts/python3.exe")
    lock = LOCKS / f"python-{environment}.txt"
    if lock.exists():
        indexes = ["--index-strategy", "unsafe-best-match"]
        for index in re.findall(r"^torch==\S+\+(\w+)", lock.read_text(encoding="utf-8"), re.M):
            indexes += ["--extra-index-url", f"https://download.pytorch.org/whl/{index}"]
        run(["uv", "pip", "sync", "--quiet", "--require-hashes", *indexes, "--python", str(venv), str(lock)], variables)


def install_emscripten(environment: str, tool: str, prefix: Path, scratch: Path) -> None:
    """Install one release of Emscripten beside the others, with a configuration that names its own programs. Node is the one that the environment puts first, which may be the machine's own."""
    home = prefix / "emscripten" / pins(environment)[tool]
    home.parent.mkdir(exist_ok=True)
    unpack(download(tool, scratch), home)
    settings = {"LLVM_ROOT": home / "bin", "BINARYEN_ROOT": home, "NODE_JS": "node"}
    (home / "emscripten/.emscripten").write_text("".join(f"{name} = {str(path)!r}\n" for name, path in settings.items()), encoding="utf-8")


def may_use_sudo(variables: Variables) -> bool:
    """Whether this user may run a command as root without being asked for a password."""
    program = shutil.which("sudo", path=variables.get("PATH"))
    return program is not None and subprocess.run([program, "-n", "true"], env=variables, capture_output=True).returncode == 0


def install_packages(environment: str, prefix: Path, variables: Variables) -> None:
    """Install the npm packages of the environment's lock, and the browsers that it lists."""
    packages = prefix / "npm"
    packages.mkdir(exist_ok=True)
    for name in ("package.json", "package-lock.json"):
        shutil.copy(LOCKS / "npm" / name, packages / name)
    # The lock pins each package by digest. Drivers run no install script: Playwright's browsers follow, and Appium finds its drivers beside itself.
    run(["npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund"], variables, cwd=packages)
    browsers = [name for name in ("chromium", "firefox", "webkit") if name in pins(environment)]
    if browsers:
        # Without `sudo` the machine must have the browsers' libraries already. `--check` starts each browser, which fails without them.
        system = ["--with-deps"] if environment == "linux-ci" and may_use_sudo(variables) else []
        run(["playwright", "install", *system, *browsers], variables, cwd=packages)


def install_android(environment: str, prefix: Path, variables: Variables, scratch: Path) -> None:
    android = prefix / "android"
    (android / "cmdline-tools").mkdir(parents=True, exist_ok=True)
    unpack(download("sdkmanager", scratch), android / "cmdline-tools/latest")
    unpack(download("adb", scratch), android / "platform-tools")
    unpack(download("android-emulator", scratch), android / "emulator")
    variables = activated(environment, variables)
    pinned = pins(environment)
    packages = [ANDROID_IMAGE, f"platforms;android-{pinned['android-platform']}", f"build-tools;{pinned['android-build-tools']}", f"ndk;{pinned['android-ndk']}"]
    accept = ("y\n" * 50).encode()
    run(["sdkmanager", "--licenses"], variables, input=accept, stdout=subprocess.DEVNULL)
    for pause in (*PAUSES, None):
        try:
            run(["sdkmanager", "--install", *packages], variables, input=accept, stdout=subprocess.DEVNULL)
            break
        except subprocess.CalledProcessError as error:
            # It ends with the same status whatever went wrong, a closed connection included.
            if pause is None:
                raise
            print(f"{error}, again in {pause} seconds", flush=True)
            time.sleep(pause)


def install_ubuntu(variables: Variables) -> None:
    """Install the pinned system packages."""
    quiet = {**variables, "DEBIAN_FRONTEND": "noninteractive"}
    for pause in (*PAUSES, None):
        try:
            # An update reports a server that fails only when asked to, and the install after it then finds no package.
            run(["sudo", "apt-get", "update", "--quiet", "--error-on=any", "--snapshot", UBUNTU_SNAPSHOT], quiet)
            run(["sudo", "apt-get", "install", "--quiet", "--yes", "--allow-downgrades", "--no-install-recommends", "--snapshot", UBUNTU_SNAPSHOT, *UBUNTU_PACKAGES], quiet)
            break
        except subprocess.CalledProcessError as error:
            if pause is None:
                raise
            print(f"{error}, again in {pause} seconds", flush=True)
            time.sleep(pause)


def grant_kvm(variables: Variables) -> None:
    """Let every user of the machine open its KVM device."""
    rule = 'KERNEL=="kvm", GROUP="kvm", MODE="0666", OPTIONS+="static_node=kvm"\n'
    run(["sudo", "tee", "/etc/udev/rules.d/99-kvm.rules"], variables, input=rule.encode(), stdout=subprocess.DEVNULL)
    run(["sudo", "udevadm", "control", "--reload-rules"], variables)
    run(["sudo", "udevadm", "trigger", "--name-match=kvm", "--settle"], variables)


def install(environment: str, only: list[str]) -> None:
    """Install every tool of the environment's list, or of `only` where that names some, that does not report its pinned version already, the host's own aside."""
    if unknown := set(only) - pins(environment).keys():
        raise SystemExit(f"{environment} has no tool {', '.join(sorted(unknown))}")
    prefix = prefix_of(environment)
    prefix.mkdir(parents=True, exist_ok=True)
    missing = set(wrong_versions(environment, only))
    variables = activated(environment, dict(os.environ))
    with tempfile.TemporaryDirectory(dir=prefix) as name:
        scratch = Path(name)
        if missing & {"xvfb", "lavapipe", "vulkan-loader"}:
            install_ubuntu(variables)
        if "kvm" in missing:
            grant_kvm(variables)
        if missing & {"rustc", "cargo", "clippy"}:
            install_rust(environment, prefix, variables, scratch)
        if missing & {"uv", "python", "torch", "onnxruntime", "openvino", "opencv", "apriltag"}:
            install_python(environment, prefix, variables, scratch)
        if "cargo-deny" in missing:
            install_binary("cargo-deny", prefix, scratch)
        if "wasm-bindgen" in missing:
            install_binary("wasm-bindgen", prefix, scratch)
        if "node" in missing:
            unpack(download("node", scratch), prefix / "node")
        if "cmake" in missing:
            unpack(download("cmake", scratch), prefix / "cmake")
        if "kotlin" in missing:
            unpack(download("kotlin", scratch), prefix / "kotlin")
            (prefix / "kotlin/bin/kotlinc").chmod(0o755)
        if "diplomat-tool" in missing:
            # The lock in the package pins every crate by digest.
            run(["cargo", "install", "--quiet", "--locked", f"diplomat-tool@{pins(environment)['diplomat-tool']}"], variables)
        for tool in sorted(missing & {"emscripten-clipper2", "emscripten-manifold"}):
            install_emscripten(environment, tool, prefix, scratch)
        if missing & {"playwright", "chromium", "firefox", "webkit", "webdriverio", "appium", "appium-uiautomator2-driver", "appium-xcuitest-driver"}:
            install_packages(environment, prefix, variables)
        if missing & {"adb", "android-emulator", "android-system-image", "android-platform", "android-build-tools", "android-ndk"}:
            install_android(environment, prefix, dict(os.environ), scratch)
        if "windows-app-runtime" in missing:
            run([str(download("windows-app-runtime", scratch)), "--quiet"], variables)


# ---- Reports


def first(pattern: str, text: str) -> str:
    """The first group of `pattern` in what a program printed, or the text itself, so that a mismatch shows it."""
    match = re.search(pattern, text)
    return match[1] if match else text[:200]


def package_version(package: str, prefix: Path) -> str:
    """The version of an installed npm package."""
    path = prefix / "npm/node_modules" / package / "package.json"
    return str(json.loads(path.read_text(encoding="utf-8"))["version"]) if path.is_file() else f"{package} is not installed"


def browser_version(browser: str, prefix: Path) -> str:
    """The version that the browser states once Playwright has started it, which shows that the machine has the libraries it needs."""
    core = prefix / "npm/node_modules/playwright-core"
    script = f"require({json.dumps(str(core))}).{browser}.launch().then(async (it) => {{ console.log(it.version()); await it.close(); }})"
    return asks(["node", "-e", script], activated_here)


def android_revision(package: str, prefix: Path) -> str:
    """The revision of an installed Android package."""
    path = prefix / "android" / package.replace(";", "/") / "source.properties"
    return first(r"Pkg\.Revision\s*=\s*(\S+)", path.read_text(encoding="utf-8")) if path.is_file() else f"{package} is not installed"


def ubuntu_version(package: str) -> str:
    """The version of an installed Ubuntu package."""
    return asks(["dpkg-query", "--show", "--showformat=${Version}", package], activated_here)


def kvm_version() -> str:
    """The version of the KVM interface, asked of the device itself, which shows that this user may open it."""
    import fcntl

    kvm_get_api_version = 0xAE00
    try:
        with open("/dev/kvm", "rb+", buffering=0) as device:
            return str(fcntl.ioctl(device, kvm_get_api_version))
    except OSError as error:
        return str(error)


def python_package(package: str) -> str:
    """The version of a Python package in the environment's own interpreter, which must import its library."""
    modules = {"opencv-python-headless": "cv2", "pupil-apriltags": "pupil_apriltags"}
    script = f"import importlib.metadata as m, {modules.get(package, package)}; print(m.version('{package}'))"
    return asks(["python3", "-c", script], activated_here).splitlines()[-1]


def visual_studio() -> str:
    """The version of the Visual Studio whose linker Rust uses."""
    locator = Path(os.environ.get("ProgramFiles(x86)", ""), "Microsoft Visual Studio/Installer/vswhere.exe")
    return asks([str(locator), "-latest", "-products", "*", "-property", "installationVersion"], activated_here)


def ios_runtime() -> str:
    """The pinned iOS Simulator runtime, or all that are there."""
    listed = json.loads(asks(["xcrun", "simctl", "list", "runtimes", "--json"], activated_here))["runtimes"]
    versions = [item["version"] for item in listed if item["platform"] == "iOS" and item["isAvailable"]]
    wanted = pins(chosen_environment)["ios-simulator"]
    return wanted if wanted in versions else ", ".join(versions) or "no iOS runtime"


# The environment whose tools the reports ask, set once by `check`.
activated_here: Variables = {}
chosen_environment = ""


def reports(prefix: Path) -> dict[str, Callable[[], str]]:
    """How each tool states its version."""

    def program(pattern: str, *command: str) -> Callable[[], str]:
        return lambda: first(pattern, asks(list(command), activated_here))

    def emscripten(tool: str) -> Callable[[], str]:
        return lambda: first(r"\) ([\d.]+)", asks([str(prefix / "emscripten" / pins(chosen_environment)[tool] / "emscripten/emcc"), "--version"], activated_here))

    return {
        "bash": program(r"version ([\d.]+)", "bash", "--version"),
        "git": program(r"version ([\d.]+\d)", "git", "--version"),
        "rustc": program(r"rustc ([\d.]+)", "rustc", "--version"),
        "cargo": program(r"cargo ([\d.]+)", "cargo", "--version"),
        "clippy": program(r"clippy ([\d.]+)", "cargo", "clippy", "--version"),
        "cargo-deny": program(r"cargo-deny ([\d.]+)", "cargo", "deny", "--version"),
        "cmake": program(r"version ([\d.]+)", "cmake", "--version"),
        **{tool: emscripten(tool) for tool in ("emscripten-clipper2", "emscripten-manifold")},
        "wasm-bindgen": program(r"wasm-bindgen ([\d.]+)", "wasm-bindgen", "--version"),
        "uv": program(r"uv ([\d.]+)", "uv", "--version"),
        "python": program(r"Python ([\d.]+)", "python3", "--version"),
        "node": program(r"v([\d.]+)", "node", "--version"),
        "playwright": program(r"Version ([\d.]+)", "playwright", "--version"),
        "chromium": lambda: browser_version("chromium", prefix),
        "firefox": lambda: browser_version("firefox", prefix),
        "webkit": lambda: browser_version("webkit", prefix),
        "webdriverio": lambda: package_version("webdriverio", prefix),
        # Appium also prints lines about its cache, whose path can hold dots, so only a line that is a version counts.
        "appium": program(r"(?m)^([\d.]+)$", "node", str(prefix / "npm/node_modules/appium/index.js"), "--version"),
        "appium-uiautomator2-driver": lambda: package_version("appium-uiautomator2-driver", prefix),
        "appium-xcuitest-driver": lambda: package_version("appium-xcuitest-driver", prefix),
        "java": program(r'version "([\d.]+)', "java", "-version"),
        "kotlin": lambda: first(r"^([\d.]+)", (prefix / "kotlin/build.txt").read_text(encoding="utf-8")),
        "diplomat-tool": program(r"(?m)^diplomat-tool v([\d.]+)", "cargo", "install", "--list"),
        "adb": program(r"Version ([\d.]+)", "adb", "version"),
        "android-emulator": program(r"version ([\d.]+\d)", "emulator", "-version"),
        "android-system-image": lambda: android_revision(ANDROID_IMAGE, prefix),
        "android-platform": lambda: first(r"android-([\d.]+)", ", ".join(path.name for path in (prefix / "android/platforms").glob("*"))),
        "android-build-tools": lambda: android_revision(f"build-tools;{pins(chosen_environment)['android-build-tools']}", prefix),
        "android-ndk": lambda: android_revision(f"ndk;{pins(chosen_environment)['android-ndk']}", prefix),
        "kvm": kvm_version,
        "xvfb": lambda: ubuntu_version("xvfb"),
        "lavapipe": lambda: ubuntu_version("mesa-vulkan-drivers"),
        "vulkan-loader": lambda: ubuntu_version("libvulkan1"),
        "openvino": lambda: python_package("openvino"),
        "onnxruntime": lambda: python_package("onnxruntime"),
        "torch": lambda: python_package("torch"),
        "opencv": lambda: python_package("opencv-python-headless"),
        "apriltag": lambda: python_package("pupil-apriltags"),
        "visual-studio": visual_studio,
        "windows-app-runtime": program(r"([\d.]+)", "powershell", "-NoProfile", "-Command", "(Get-AppxPackage -Name 'Microsoft.WindowsAppRuntime.2*' | Sort-Object Version | Select-Object -Last 1).Version"),
        "xcode": program(r"Xcode ([\d.]+)", "xcodebuild", "-version"),
        "ios-simulator": ios_runtime,
        "nvidia-driver": program(r"([\d.]+)", "nvidia-smi", "--query-gpu=driver_version", "--format=csv,noheader"),
        "slurm": program(r"slurm ([\d.]+)", "sbatch", "--version"),
    }


def wrong_versions(environment: str, only: list[str]) -> dict[str, str]:
    """What each tool, or each of `only` where that names some, reports that does not report its pinned version. A pin of fewer parts than the report fixes only those parts."""
    global activated_here, chosen_environment
    activated_here, chosen_environment = activated(environment, dict(os.environ)), environment
    known = reports(prefix_of(environment))
    wrong = {}
    for tool, pinned in pins(environment).items():
        if only and tool not in only:
            continue
        try:
            reported = known[tool]()
        except (LookupError, OSError, ValueError) as error:
            reported = f"no version: {error!r}"
        if reported != pinned and not reported.startswith(f"{pinned}."):
            # An error can run over many lines, of which the first words name the cause.
            wrong[tool] = " ".join(reported.split())[:160]
    return wrong


# The programs that a suite's commands start, by the tool that supplies them. A script starts under Bash.
PROGRAMS = {"cargo": "cargo", "node": "node", "playwright": "playwright", "wdio": "webdriverio", "python3": "python", "bash": "bash"}
# The test tools that PLAN.md names for an environment: the words in its text, the tool, and the environments.
NAMED_TOOLS = (
    ("Playwright Chromium", "chromium", ("linux-ci", "windows-ci", "mac-local")),
    ("Firefox", "firefox", ("linux-ci", "windows-ci", "mac-local")),
    ("WebKit", "webkit", ("linux-ci", "macos-ci", "mac-local")),
    ("`playwright test", "playwright", ("linux-ci", "windows-ci", "macos-ci", "mac-local")),
    ("`wdio tests", "webdriverio", ("linux-ci", "macos-ci")),
    ("Mobile Safari through WebDriver", "appium-xcuitest-driver", ("macos-ci",)),
    ("Chrome on the Android Emulator", "appium-uiautomator2-driver", ("linux-ci",)),
    ("Android Emulator", "android-emulator", ("linux-ci",)),
    ("root shell on the Android Emulator", "adb", ("linux-ci",)),
    ("access to KVM", "kvm", ("linux-ci",)),
    ("xvfb-run", "xvfb", ("linux-ci",)),
    ("software Vulkan adapter", "lavapipe", ("linux-ci",)),
    ("cargo-deny", "cargo-deny", ("linux-ci",)),
    ("`wasm-bindgen`", "wasm-bindgen", ("linux-ci", "macos-ci")),
    ("CMake", "cmake", ("linux-ci",)),
    ("Kotlin", "kotlin", ("linux-ci",)),
    ("`diplomat`", "diplomat-tool", ("linux-ci",)),
    ("Emscripten releases", "emscripten-clipper2", ("linux-ci",)),
    ("Emscripten releases", "emscripten-manifold", ("linux-ci",)),
    ("OpenVINO CPU device", "openvino", ("linux-ci",)),
    ("pinned PyTorch", "torch", ("linux-ci",)),
    ("Training, quantisation, and model evaluation", "torch", ("slurm-gpu",)),
    ("ONNX Runtime or PyTorch", "onnxruntime", ("linux-ci",)),
    ("OpenCV", "opencv", ("linux-ci",)),
    ("AprilTag C library", "apriltag", ("linux-ci",)),
    ("Windows ML on its CPU device", "windows-app-runtime", ("windows-ci",)),
    ("iOS Simulator", "ios-simulator", ("macos-ci",)),
    ("Xcode", "xcode", ("macos-ci", "mac-local")),
    ("SLURM cluster", "slurm", ("slurm-gpu",)),
    ("CUDA and Vulkan on real hardware", "nvidia-driver", ("slurm-gpu",)),
)


def unlisted(environment: str) -> list[str]:
    """The tools that the plan needs in this environment and the list lacks."""
    text = (ROOT / "PLAN.md").read_text(encoding="utf-8")
    needed = {}
    for suites in json.loads((ROOT / "configs/suites.json").read_text(encoding="utf-8")).values():
        for name, suite in suites.items():
            for step in suite["steps"] if environment in suite["environments"] else []:
                program = step.split()[0]
                needed[PROGRAMS["bash" if program.startswith("scripts/") else program]] = f"the suite {name}"
    for words, tool, environments in NAMED_TOOLS:
        if words not in text:
            raise SystemExit(f"PLAN.md no longer names '{words}'")
        if environment in environments:
            needed[tool] = f"'{words}'"
    return [f"{tool} is not listed, although {reason} needs it" for tool, reason in sorted(needed.items()) if tool not in pins(environment)]


def check(environment: str) -> list[str]:
    """Everything that is wrong with the environment's tools or with their list."""
    if not prefix_of(environment).is_dir():
        return [f"nothing is installed at {prefix_of(environment)}: run scripts/setup_env.sh {environment}", *unlisted(environment)]
    wrong = wrong_versions(environment, [])
    return [*(f"{tool} reports {reported} and not {pins(environment)[tool]}" for tool, reported in wrong.items()), *unlisted(environment)]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("environment", choices=json.loads(TOOLS.read_text(encoding="utf-8")))
    parser.add_argument("--check", action="store_true", help="only compare the installed tools with their pins")
    parser.add_argument("--only", nargs="+", default=[], metavar="TOOL", help="install these tools of the environment's list and no others")
    arguments = parser.parse_args()
    if arguments.check and arguments.only:
        parser.error("--check compares every tool, so it takes no --only")
    if not arguments.check:
        install(arguments.environment, arguments.only)
        return 0
    wrong = check(arguments.environment)
    for problem in wrong:
        print(f"  pinned_versions: {problem}")
    print(f"test setup::pinned_versions ... {'FAILED' if wrong else 'ok'}")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
