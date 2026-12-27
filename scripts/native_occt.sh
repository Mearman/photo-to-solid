#!/usr/bin/env bash
# The suite `occt` of T-007: builds the pinned release of OCCT with the shim of crates/occt-adapter, and once more with a marker as a user could, and runs the exact fixtures against both.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. The build is kept in PHOTO_TO_SOLID_OCCT_BUILD, by default target/occt, and its libraries are built once for each release. A mobile host that the environment has fails the suite as long as this script cannot build for it.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ $# -gt 0 ]; then
  sed -n '2,/^set /{/^#/s/^# \{0,1\}//p;}' scripts/native_occt.sh >&2
  case $1 in -h | --help) exit 0 ;; *) exit 2 ;; esac
fi
for tool in cmake c++ curl cargo; do
  if ! command -v "$tool" >/dev/null; then
    echo "$tool is not installed, and OCCT cannot be built without it" >&2
    exit 1
  fi
done

release=8_0_2
sha256=4b3ecaa559cd4f772a8a763668ca692bf79a36b05c41e8871139eb8d4625de9c
build=${PHOTO_TO_SOLID_OCCT_BUILD:-$PWD/target/occt}
libraries=$build/$release/installed
jobs=${CARGO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN)}
# What the shim calls. OCCT's build adds what these need.
toolkits="TKDESTEP;TKFillet;TKMesh;TKBO;TKPrim;TKShHealing"

checked() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | grep -q "^$sha256 "
}

occt() {
  if [ -e "$libraries/complete" ]; then return; fi
  local archive=$build/occt-$release.tar.gz source=$build/$release/source
  mkdir -p "$source"
  if ! [ -f "$archive" ] || ! checked "$archive"; then
    curl --fail --silent --show-error --location --output "$archive" "https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/V$release.tar.gz"
  fi
  if ! checked "$archive"; then
    echo "the archive of OCCT $release has not its pinned digest" >&2
    return 1
  fi
  tar -xzf "$archive" -C "$source" --strip-components 1
  local modules=()
  for module in FoundationClasses ModelingData ModelingAlgorithms Visualization ApplicationFramework DataExchange Draw DETools; do modules+=("-DBUILD_MODULE_$module=OFF"); done
  # Every optional library of others stays out, as A-063 asks.
  cmake -S "$source" -B "$build/$release/objects" -DCMAKE_BUILD_TYPE=Release -DBUILD_LIBRARY_TYPE=Shared "-DCMAKE_INSTALL_PREFIX=$libraries" "${modules[@]}" "-DBUILD_ADDITIONAL_TOOLKITS=$toolkits" \
    -DUSE_FREETYPE=OFF -DUSE_TK=OFF -DUSE_OPENGL=OFF -DUSE_GLES2=OFF -DUSE_XLIB=OFF -DUSE_EIGEN=OFF -DUSE_TBB=OFF -DUSE_FREEIMAGE=OFF -DUSE_RAPIDJSON=OFF -DUSE_DRACO=OFF -DBUILD_GTEST=OFF >&2
  cmake --build "$build/$release/objects" --parallel "$jobs" >&2
  cmake --install "$build/$release/objects" >&2
  touch "$libraries/complete"
}

# Puts OCCT's libraries and the shim with the marker $2 into the folder $1.
shim() {
  local folder=$1 marker=$2 suffix=so origin='$ORIGIN' links=()
  if [ "$(uname)" = Darwin ]; then suffix=dylib origin=@loader_path; fi
  rm -rf "$folder"
  mkdir -p "$folder"
  cp -a "$libraries"/lib*/libTK*."$suffix"* "$folder/" 2>/dev/null || cp -a "$libraries"/lib*/libTK*"$suffix" "$folder/"
  for library in "$folder"/libTK*."$suffix"; do
    library=$(basename "$library" ".$suffix")
    case $library in *.*) ;; *) links+=("-l${library#lib}") ;; esac
  done
  c++ -std=c++17 -O2 -fPIC -shared -fvisibility=hidden "-DPHOTO_TO_SOLID_MARKER=\"$marker\"" "-I$libraries/include/opencascade" crates/occt-adapter/shim/occt.cpp \
    "-L$folder" "${links[@]}" "-Wl,-rpath,$origin" -o "$folder/libphoto_to_solid_occt.$suffix"
}

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "${PHOTO_TO_SOLID_ONLY#occt::}"); fi
failed=0
occt
shim "$build/shipped" ""
shim "$build/marked" " marked by the user"
# OCCT keeps state for the whole process, so the tests run one after another.
# The libraries of OCCT find each other in their own folder.
if [ "$(uname)" = Linux ]; then export LD_LIBRARY_PATH="$build/shipped${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; fi
PHOTO_TO_SOLID_OCCT=$build/shipped PHOTO_TO_SOLID_OCCT_MARKED=$build/marked cargo test --locked -p occt-adapter --test occt -- --test-threads 1 ${only[@]+"${only[@]}"} || failed=1

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) device=android-emulator ;;
  macos-ci) device=ios-simulator ;;
  *) exit "$failed" ;;
esac
echo "test occt::conformance [$device] ... FAILED"
echo "this script does not build OCCT for the $device yet" >&2
exit 1
