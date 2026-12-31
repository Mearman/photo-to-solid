"""The parts of the Android application that Cargo does not build: the bindings that diplomat generates, the bytecode, the resources, and JNA's native library. `scripts/build_dist.py` calls it and packs the result.

Every library comes from the address and digest that its entry of the manifest pins, and what went into the bytecode is kept for the licence gate.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import xml.etree.ElementTree as ElementTree
import zipfile
from collections.abc import Callable
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HOME = ROOT / "apps/android"
# Where diplomat and aapt2 write source, which the manifest attributes by this path.
GENERATED = HOME / "bindings/generated"
LOWEST_SYSTEM = "35"
ABI = "arm64-v8a"
JNI_FOLDER = f"jni/{ABI}"
NAMESPACE = "{http://schemas.android.com/apk/res/android}"
# The entries whose classes the application holds beside its own, each an archive of classes or an Android library.
LIBRARIES = ("kotlin-stdlib", "jna", "arcore")
# What libffi compiles for this processor, by its Makefile.am.
LIBFFI_SOURCES = ("prep_cif.c", "types.c", "raw_api.c", "java_raw_api.c", "closures.c", "tramp.c", "aarch64/ffi.c", "aarch64/sysv.S")
# JNA's own settings for Android, by its Makefile.
JNA_DEFINES = ("-DFFI_STATIC_BUILD", "-DNO_JAWT", "-DNO_WEAK_GLOBALS", "-DFFI_MMAP_EXEC_WRIT=1", "-DFFI_MMAP_EXEC_SELINUX=0", "-Dmalloc_getpagesize=getpagesize()", "-D_REENTRANT")

Entry = dict[str, object]
Fetch = Callable[[str, str], bytes]


def run(command: list[str | Path], folder: Path = ROOT, **variables: str) -> None:
    subprocess.run([str(word) for word in command], cwd=folder, env={**os.environ, **variables}, check=True)


def program(name: str) -> str:
    """A program that has to be on the path."""
    found = shutil.which(name)
    if found is None:
        raise RuntimeError(f"{name} is not installed, and the Android application cannot be built without it")
    return found


def pinned_file(entry: Entry, fetch: Fetch) -> bytes:
    """The file that an entry names as its source, whose digest it pins."""
    source, files = str(entry["source"]), entry["files"]
    assert isinstance(files, list)
    return fetch(source, next(file["sha256"] for file in files if file["path"] == source.rsplit("/", 1)[1]))


def unpack_library(entry: Entry, fetch: Fetch, folder: Path) -> Path:
    """Unpack an Android library, or put an archive of classes into `folder` as an Android library holds it, and return the archive of its classes."""
    folder.mkdir(parents=True)
    packed = folder.parent / f"{entry['name']}{Path(str(entry['source'])).suffix}"
    packed.write_bytes(pinned_file(entry, fetch))
    if packed.suffix == ".aar":
        with zipfile.ZipFile(packed) as library:
            library.extractall(folder)
    else:
        shutil.copy(packed, folder / "classes.jar")
    return folder / "classes.jar"


def merged(manifest: Path, library: Path) -> list[str]:
    """What the manifest of a library declares and that of the application lacks. `aapt2` does not merge them, so the application's own has to state it all."""
    held = {described(item) for item in ElementTree.parse(manifest).getroot().iter()}
    root = ElementTree.parse(library).getroot()
    asked = [item for part in ("queries", "application") for found in root.iter(part) for item in found.iter() if item is not found]
    asked += [item for item in root if item.tag.startswith("uses-permission")]
    return [f"{item.tag} {item.get(f'{NAMESPACE}name', '')}".strip() for item in asked if described(item) not in held]


def described(item: ElementTree.Element) -> tuple[str, tuple[tuple[str, str], ...]]:
    return item.tag, tuple(sorted(item.items()))


def bindings() -> list[Path]:
    """Generate the Kotlin side of the bindings, and return its sources."""
    if GENERATED.exists():
        shutil.rmtree(GENERATED)
    run([program("diplomat-tool"), "kotlin", GENERATED / "kotlin", "--entry", "src/lib.rs", "--config-file", "config.toml", "--silent"], HOME / "bindings")
    sources = sorted((GENERATED / "kotlin").rglob("*.kt"))
    if not sources:
        raise RuntimeError("diplomat-tool wrote no Kotlin")
    return sources


def bytecode(libraries: dict[str, tuple[Path, Path]], newest: Callable[[str], str], folder: Path, evidence: Path) -> tuple[Path, Path]:
    """Compile the application's sources and those that are generated, and turn their classes and the ones of the `libraries` into bytecode for Android. Return it and the package of resources that it goes into.

    `libraries` gives, by the name of an entry, its archive of classes and the folder of its other files. `evidence` takes each archive of classes, and the application's sources as a compiler's dependency file names them.
    """
    platform, tools = newest("platforms/*/android.jar"), str(Path(newest("build-tools/*/aapt2*")).parent)
    sources = [*bindings(), *sorted((HOME / "src").rglob("*.kt"))]
    java, resources, linked = [], [], []
    for name, (_, rest) in libraries.items():
        manifest = rest / "AndroidManifest.xml"
        if manifest.is_file() and (missing := merged(HOME / "AndroidManifest.xml", manifest)):
            raise RuntimeError(f"apps/android/AndroidManifest.xml lacks what {name} declares: {', '.join(missing)}")
        if manifest.is_file() and (rest / "R.txt").read_text(encoding="utf-8").strip():
            made = folder / f"{name}.zip"
            run([Path(tools, "aapt2"), "compile", "--dir", rest / "res", "-o", made])
            resources += [made]
            linked += ["--extra-packages", ElementTree.parse(manifest).getroot().attrib["package"]]
    package = folder / "resources.apk"
    run([Path(tools, "aapt2"), "link", "--manifest", HOME / "AndroidManifest.xml", "-I", platform, "--java", GENERATED / "java", *linked, "-o", package, *resources])
    java = sorted((GENERATED / "java").rglob("*.java"))
    classes, own = folder / "java", folder / "photo-to-solid.jar"
    archives = [archive for archive, _ in libraries.values()]
    if java:
        run([program("javac"), "-nowarn", "-source", "17", "-target", "17", "-Xlint:-options", "-bootclasspath", platform, "-d", classes, *java], JAVA_TOOL_OPTIONS="")
    compiler = Path(program("kotlinc")).resolve().parent.parent / "lib/kotlin-compiler.jar"
    path = os.pathsep.join(map(str, [platform, *archives, classes]))
    run([program("java"), "-cp", compiler, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler", "-no-stdlib", "-no-reflect", "-no-jdk", "-jvm-target", "17", "-module-name", "photo-to-solid", "-classpath", path, "-d", own, *sources])
    with zipfile.ZipFile(own, "a", zipfile.ZIP_DEFLATED) as packed:
        for path_of in sorted(classes.rglob("*.class")):
            packed.write(path_of, path_of.relative_to(classes).as_posix())
    made = folder / "dex"
    made.mkdir()
    run([program("java"), "-cp", Path(tools, "lib/d8.jar"), "com.android.tools.r8.D8", "--release", "--min-api", LOWEST_SYSTEM, "--lib", platform, "--output", made, own, *archives])
    found = sorted(path.name for path in made.iterdir())
    if found != ["classes.dex"]:
        raise RuntimeError(f"the bytecode is in {found}, and only one file of it is packed")
    kept = evidence / "dexed"
    kept.mkdir(parents=True)
    shutil.copy(own, kept / "photo-to-solid.jar")
    for name, archive in zip(libraries, archives, strict=True):
        shutil.copy(archive, kept / f"{name}.jar")
    told = folder / "classes.d"
    told.write_text(f"classes.dex: {' '.join(str(source).replace(' ', chr(92) + ' ') for source in [*sources, *java])}\n", encoding="utf-8")
    return made / "classes.dex", package


def bridge(jna: Entry, libffi: Entry, compiler: Path, fetch: Fetch, folder: Path) -> tuple[Path, Path, list[Path]]:
    """Build JNA's native library from its own pinned source, with its copy of libffi. Return it, the linker's map, and the compiler's dependency files.

    That copy has no `configure`, which the release of libffi that it was taken from supplies along with the headers that it writes.
    """
    for entry, name in ((jna, "jna"), (libffi, "libffi")):
        prebuilt = entry["files"]
        assert isinstance(prebuilt, list)
        address = next(file for file in prebuilt if file["path"].startswith("https://github.com/"))
        archive = folder / f"{name}.tar.gz"
        archive.write_bytes(fetch(address["path"], address["sha256"]))
        with tarfile.open(archive) as packed:
            packed.extractall(folder, filter="data")
    source = folder / f"jna-{jna['version']}"
    release = folder / f"libffi-{libffi['version']}"
    archiver = compiler.parent / "llvm-ar"
    run(["bash", "./configure", "--host=aarch64-linux-android", "--enable-static", "--disable-shared", "--disable-docs", "--quiet"], release, CC=str(compiler), AR=str(archiver), RANLIB=str(compiler.parent / "llvm-ranlib"), CFLAGS="-O2 -fPIC")
    configured = next(path.parent for path in release.rglob("fficonfig.h"))
    settings = (source / "common.xml").read_text(encoding="utf-8")
    stated = dict(re.findall(r'<property name="jni\.(\w+)" value="([^"]+)"', settings))
    version = ".".join(stated[part] for part in ("major", "minor", "revision"))
    headers = folder / "headers"
    run([program("javac"), "-nowarn", "-proc:none", "-h", headers, "-d", folder / "unused", *sorted((source / "src/com/sun/jna").rglob("*.java"))])
    native = source / "native"
    options = ["-O2", "-fno-omit-frame-pointer", "-fno-strict-aliasing", "-fPIC", "-ffunction-sections", "-funwind-tables", "-Wno-implicit-function-declaration", *JNA_DEFINES]
    folders = [headers, configured, configured / "include", native / "libffi/include", native / "libffi/src/aarch64", native / "libffi/src", native]
    objects = []
    for part in [native / "dispatch.c", native / "callback.c", *(native / "libffi/src" / name for name in LIBFFI_SOURCES)]:
        objects.append(part.with_name(part.name + ".o"))
        run([compiler, *options, f'-DJNA_JNI_VERSION="{version}"', f'-DCHECKSUM="{stated["md5"]}"', *(f"-I{path}" for path in folders), "-MD", "-MF", part.with_name(part.name + ".d"), "-c", part, "-o", objects[-1]])
    made, told = folder / "libjnidispatch.so", folder / "libjnidispatch.map"
    run([compiler, "-shared", "-Wl,-Bsymbolic", "-Wl,-z,max-page-size=16384", "-Wl,-soname,libjnidispatch.so", f"-Wl,-Map={told}", "-Wl,--strip-debug", "-o", made, *objects, "-llog", "-ldl", "-lm"])
    return made, told, [item.with_suffix(".d") for item in objects]


def workspace() -> tempfile.TemporaryDirectory[str]:
    return tempfile.TemporaryDirectory(prefix="android-")
