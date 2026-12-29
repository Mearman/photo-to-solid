#!/usr/bin/env bash
# Builds the browser's exact kernel, `replicad-opencascadejs` 1.2.1, again from its pinned configuration, in the image of `taucad/opencascade.js` 3.1.0 that its maker used. The module and the loader come out byte for byte as they ship.
#
#   rebuild_exact_module.sh FOLDER                 puts replicad_single.js and replicad_single.wasm into FOLDER
#   rebuild_exact_module.sh --marker TEXT FOLDER   as a user could who changes the kernel: every export then names TEXT, and the names inside are others
#   rebuild_exact_module.sh --evidence FOLDER      also gives the linker's map, a dependency file for each source that went in, those sources below image/, and the scripts that made the loader, for scripts/check_licences.py
#
# It needs Docker, Podman, or Apptainer, and about 12 GB of disk. A change to the sources of OCCT goes into the image's folder /occt, after which `build-wasm.sh` compiles what depends on it. A finished build is kept in PHOTO_TO_SOLID_KERNEL_BUILDS, by default ~/.cache/photo-to-solid/exact-module, and used again for the same request.
set -euo pipefail

usage() { sed -n '2,/^set /{/^#/s/^# \{0,1\}//p;}' "$0"; }
marker="" evidence=""
while [ $# -gt 0 ]; do
  case $1 in
    -h | --help) usage; exit 0 ;;
    --marker) marker=${2:?--marker needs a text}; shift 2 ;;
    --evidence) evidence=1; shift ;;
    -*) usage >&2; exit 2 ;;
    *) break ;;
  esac
done
if [ $# -ne 1 ]; then usage >&2; exit 2; fi
case $marker in *[!A-Za-z0-9\ ._-]*) echo "the marker may hold only letters, digits, blanks, and . _ -" >&2; exit 2 ;; esac
mkdir -p "$1"
target=$(cd "$1" && pwd)

image=ghcr.io/taucad/opencascade.js@sha256:d7bf97ada840afb0f0e0f6bba04b1b55dd0d276e1679a3e40c1431a2cf44900b
configuration=https://github.com/sgenoud/replicad/archive/5e4ad9bb5a35bb9ae0571e91c25fa1897ba0570c.tar.gz
sha256=bc41a9a06fa1e709d1f9ce20c3f8907fb19ce51f2cda6542280575f5786827d4
digest() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi | cut -d ' ' -f 1; }

builds=${PHOTO_TO_SOLID_KERNEL_BUILDS:-$HOME/.cache/photo-to-solid/exact-module}
request=$(printf '%s|%s|%s' "$(digest "$0")" "$marker" "$evidence" | digest)
kept=$builds/$request
give() {
  cp -R "$kept/." "$target/"
  if [ -n "$evidence" ] && [ -n "${PHOTO_TO_SOLID_READS:-}" ]; then
    # The gate records what each script read. The programs in the image cannot write to its list.
    sed "s#^#$target/image#" "$target/reads" >>"$PHOTO_TO_SOLID_READS"
  fi
}
if [ -e "$kept/replicad_single.wasm" ]; then give; exit; fi

engine=""
for name in docker podman apptainer; do
  if [ -z "$engine" ] && command -v "$name" >/dev/null && { [ "$name" != docker ] || docker info >/dev/null 2>&1; }; then engine=$name; fi
done
if [ -z "$engine" ]; then
  echo "neither Docker, Podman, nor Apptainer can be used here, and the exact kernel is built in a pinned image" >&2
  exit 1
fi

mkdir -p "$builds"
work=$(mktemp -d "$builds/work-XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/src" "$work/home" "$work/out"
archive=$builds/configuration-$sha256.tar.gz
if ! [ -f "$archive" ] || [ "$(digest "$archive")" != "$sha256" ]; then curl --fail --retry 5 --silent --show-error --location --output "$archive" "$configuration"; fi
if [ "$(digest "$archive")" != "$sha256" ]; then
  echo "the kernel's configuration has not its pinned digest" >&2
  exit 1
fi
tar -xzf "$archive" -C "$work" "replicad-5e4ad9bb5a35bb9ae0571e91c25fa1897ba0570c/packages/replicad-opencascadejs/build-config"
mv "$work"/replicad-*/packages/replicad-opencascadejs/build-config/* "$work/src/"

variables=(OCJS_CONFIG=single-threaded OCJS_OUTPUT_DIR=/src)
if [ -n "$marker" ]; then
  printf '#include <emscripten/bind.h>\n#include <string>\n\nEMSCRIPTEN_BINDINGS(photo_to_solid_marker) { emscripten::constant("photoToSolidMarker", std::string("%s")); }\n' "$marker" >"$work/src/wrappers/marker.cpp"
  printf -- '- wrappers/marker.cpp\n' >>"$work/src/custom_build_single.yml"
  # A user's own build need not be the smallest.
  variables+=(OCJS_CONVERGE=false OCJS_WASM_OPT_LEVEL=-O1)
fi
if [ -n "$evidence" ]; then
  sed 's#^  - -sEVAL_CTORS=2$#&\n  - -Wl,-Map=/src/module.map#' "$work/src/custom_build_single.yml" >"$work/with-map" && mv "$work/with-map" "$work/src/custom_build_single.yml"
  cp "$(dirname "$0")/record_reads.mjs" "$work/src/"
fi

cat >"$work/src/build.sh" <<'IN'
set -euo pipefail
export PATH=/opencascade.js/.venv/bin:/emsdk:/emsdk/upstream/emscripten:/usr/local/bin:/usr/bin:/bin
cd /opencascade.js
if [ -e /src/record_reads.mjs ]; then export NODE_OPTIONS=--import=file:///src/record_reads.mjs PHOTO_TO_SOLID_READS=/src/reads; fi
./build-wasm.sh link /src/custom_build_single.yml
unset NODE_OPTIONS
if ! [ -e /src/module.map ]; then exit; fi
# The image holds the objects of the bindings and not their sources, which its own generator writes again from the headers of OCCT.
./build-wasm.sh generate
# What went in: each binding by its own source, and each static library by the sources of its toolkit. The compiler lists what it opens for each, with the settings of the maker's build.
python3 - <<'P'
import concurrent.futures, os, re, shutil, subprocess, sys
from pathlib import Path

root, out = Path("/opencascade.js"), Path("/src/evidence")
sys.path[:0] = [str(root / "src")]
os.environ["OCJS_ROOT"] = str(root)
from ocjs_bindgen.config.paths import getFlatIncludePaths  # noqa: E402

mapped = Path("/src/module.map").read_text(encoding="utf-8", errors="replace")
units = set()
for name in set(re.findall(r"(/opencascade\.js/build/[^\s(]+?\.cpp)\.o\b", mapped)):
    source = Path(name.replace("/compiled-bindings/", "/bindings/", 1)) if "/link-work/" not in name else Path(name)
    if not source.is_file():
        found = [path for path in (Path(name), *root.glob(f"build/link-work/*/**/{Path(name).name}"), *root.glob(f"build/bindings/**/{Path(name).name}")) if path.is_file()]
        if not found:
            sys.exit(f"no source of {name} is left")
        source = found[0]
    units.add(source)
for toolkit in set(re.findall(r"/occt-libraries/lib(TK\w+)\.a", mapped)):
    folders = list((root / "deps/OCCT/src").glob(f"*/{toolkit}"))
    if len(folders) != 1:
        sys.exit(f"{toolkit} has {len(folders)} folders of sources")
    members = subprocess.run(["emar", "t", str(root / f"build/occt-libraries/lib{toolkit}.a")], capture_output=True, text=True, check=True).stdout.split()
    found = {path for path in folders[0].rglob("*") if f"{path.name}.o" in members and "GTests" not in path.parts}
    if missing := set(members) - {f"{path.name}.o" for path in found}:
        sys.exit(f"{toolkit} holds objects without a source: {sorted(missing)[:5]}")
    units |= found
flags = ["-std=c++17", "-fwasm-exceptions", "-msimd128", "-DOCJS_EXCEPTIONS_ENABLED=1", "-DOCCT_NO_DUMP", "-UOCC_CONVERT_SIGNALS", "-DIGNORE_NO_ATOMICS=1", "-DOCCT_NO_PLUGINS", "-DHAVE_RAPIDJSON", "-frtti", "-O3"]
includes = [f"-I{folder}" for folder in [*getFlatIncludePaths(), "/src", "/src/wrappers", str(root / "src"), "/rapidjson/include", "/freetype/include"]]


def listed(source: Path) -> set[Path]:
    language = [flag for flag in flags if source.suffix != ".c" or not flag.startswith(("-std", "-frtti", "-fwasm"))]
    command = ["emcc", *language, *includes, f"-I{source.parent}", "-M", str(source)]
    ended = subprocess.run(command, capture_output=True, text=True)
    if ended.returncode:
        sys.exit(f"the compiler cannot list what {source} opens: {ended.stderr[-600:]}")
    names = re.split(r"(?<!\\)\s+", ended.stdout.replace("\\\n", " ").split(": ", 1)[1].strip())
    opened = {(source.parent / name.replace("\\ ", " ")).resolve() for name in names if name}
    unit = out / "depfiles" / (str(source).strip("/").replace("/", "__") + ".d")
    unit.write_text("object: " + " ".join(f"image{path}".replace(" ", "\\ ") for path in sorted(opened)) + "\n", encoding="utf-8")
    return opened


(out / "depfiles").mkdir(parents=True)
with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
    opened = set().union(*pool.map(listed, sorted(units)))
reads = Path("/src/reads")
scripts = {Path(line).resolve() for line in reads.read_text(encoding="utf-8").splitlines() if line}
# What the build itself wrote on the way is no source, and most of it is gone.
# npm only starts the programs, and puts nothing into what they write.
scripts = {path for path in scripts if path.is_file() and not path.is_relative_to("/tmp") and "/node_modules/npm/" not in str(path)}
reads.write_text("".join(f"{path}\n" for path in sorted(scripts)), encoding="utf-8")
for path in opened | scripts:
    copy = out / "image" / path.relative_to("/")
    copy.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(path, copy)
print(f"{len(units)} sources open {len(opened)} files")
P
IN

echo "building the exact kernel with $engine, which takes a while" >&2
if [ "$engine" = apptainer ]; then
  # The image is unpacked, since the build writes into its own folders.
  box=$builds/image-${image##*:}
  if ! [ -e "$box/complete" ]; then
    rm -rf "$box"
    APPTAINER_CACHEDIR=${APPTAINER_CACHEDIR:-$builds/apptainer} apptainer build --sandbox "$box" "docker://$image" >&2
    touch "$box/complete"
  fi
  apptainer exec --writable --no-home --home "$work/home" --bind "$work/src:/src" --pwd /src "$box" env "${variables[@]}" bash /src/build.sh >&2
else
  given=()
  for variable in "${variables[@]}"; do given+=(--env "$variable"); done
  "$engine" run --rm --volume "$work/src:/src" "${given[@]}" --env "OWNER=$(id -u):$(id -g)" --entrypoint bash "$image" -c 'bash /src/build.sh; status=$?; chown -R "$OWNER" /src; exit "$status"' >&2
fi
mv "$work/src/replicad_single.js" "$work/src/replicad_single.wasm" "$work/out/"
if [ -n "$evidence" ]; then mv "$work/src/module.map" "$work/src/reads" "$work/src/evidence/depfiles" "$work/src/evidence/image" "$work/out/"; fi
mv "$work/out" "$kept"
give
