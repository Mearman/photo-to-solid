#!/usr/bin/env bash
# The suite `occt` of T-007: builds the pinned release of OCCT with the shim of crates/occt-adapter, and the shim once more with a marker as a user could, and runs the exact fixtures against both, on this machine and on the mobile host that the environment has.
#
#   scripts/native_occt.sh                       builds and tests
#   scripts/native_occt.sh --build PLACE FOLDER  only builds OCCT and the shim for PLACE and puts the libraries into FOLDER, for scripts/build_dist.py
#
# PLACE is `host`, `android-x86_64`, `android-arm64-v8a`, `ios`, or `ios-simulator`. scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. The build is kept in PHOTO_TO_SOLID_OCCT_BUILD, by default target/occt, and the libraries of OCCT are built once for each release and place. A mobile host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/ios_simulator.sh
. scripts/ios_simulator.sh
# shellcheck source=scripts/android_emulator.sh
. scripts/android_emulator.sh

usage() { sed -n '2,/^set /{/^#/s/^# \{0,1\}//p;}' scripts/native_occt.sh; }
case ${1:-} in
  "") ;;
  -h | --help) usage; exit 0 ;;
  --build) if [ $# -ne 3 ]; then usage >&2; exit 2; fi ;;
  *) usage >&2; exit 2 ;;
esac
python=$(command -v python3 || command -v python || true)
wanted=(cmake curl "${python:-python3}")
# Whoever only builds the kernel needs no Rust.
if [ "${1:-}" != --build ]; then wanted+=(cargo); fi
for tool in "${wanted[@]}"; do
  if ! command -v "$tool" >/dev/null; then
    echo "$tool is not installed, and OCCT cannot be built without it" >&2
    exit 1
  fi
done

release=8_0_2
sha256=4b3ecaa559cd4f772a8a763668ca692bf79a36b05c41e8871139eb8d4625de9c
build=${PHOTO_TO_SOLID_OCCT_BUILD:-$PWD/target/occt}
source=$build/$release/source
jobs=${CARGO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN)}
# What the shim calls. OCCT's build adds what these need.
toolkits="TKDESTEP;TKFillet;TKMesh;TKBO;TKPrim;TKShHealing"

checked() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | grep -q "^$sha256 "
}

unpack() {
  local archive=$build/occt-$release.tar.gz
  if [ -e "$source/complete" ]; then return; fi
  mkdir -p "$source"
  if ! [ -f "$archive" ] || ! checked "$archive"; then
    curl --fail --silent --show-error --location --output "$archive" "https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/V$release.tar.gz"
  fi
  if ! checked "$archive"; then
    echo "the archive of OCCT $release has not its pinned digest" >&2
    return 1
  fi
  # The archive comes in as input, because a tar of Windows reads the letter of a drive in its name as a host.
  tar -xzf - -C "$source" --strip-components 1 <"$archive"
  touch "$source/complete"
}

# The newest NDK that is installed.
ndk() { find "${ANDROID_HOME:?names no Android SDK}/ndk" -mindepth 1 -maxdepth 1 -type d | sort | tail -n 1; }

# Sets `place_options` to what CMake needs to know of a place.
options_of() {
  case $1 in
    host) place_options=() ;;
    # Android loads no library whose name ends in a version, which CMake leaves out there by itself.
    android-*) place_options=("-DCMAKE_TOOLCHAIN_FILE=$(ndk)/build/cmake/android.toolchain.cmake" "-DANDROID_ABI=${1#android-}" -DANDROID_PLATFORM=android-35 -DANDROID_STL=c++_shared) ;;
    # OCCT names UIKit alone, and takes classes of Foundation that UIKit does not pass on.
    ios) place_options=(-DCMAKE_SYSTEM_NAME=iOS "-DCMAKE_CXX_STANDARD_LIBRARIES=-framework Foundation" -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=17.0) ;;
    ios-simulator) place_options=(-DCMAKE_SYSTEM_NAME=iOS "-DCMAKE_CXX_STANDARD_LIBRARIES=-framework Foundation" -DCMAKE_OSX_SYSROOT=iphonesimulator -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=17.0) ;;
    *) echo "no place $1" >&2; return 2 ;;
  esac
}

# Sets `link_rule` to the way in which CMake links a library for a place, with the linker's map beside each one for the licence gate.
link_rule_of() {
  local start='<CMAKE_CXX_COMPILER>' flags='<LANGUAGE_COMPILE_FLAGS> <LINK_FLAGS> <CMAKE_SHARED_LIBRARY_CREATE_CXX_FLAGS>'
  # CMake gives Android's libraries no search path, and they lie in a folder that Android itself does not search.
  case $1 in android-*) flags="$flags -Wl,-rpath,'\$ORIGIN'" ;; esac
  link_rule=()
  case $1 in ios*) apple=1 ;; host) apple=$([ "$(uname)" = Darwin ] && echo 1 || true) ;; *) apple="" ;; esac
  case $(uname) in
    MINGW* | MSYS* | CYGWIN*)
      # Visual Studio's generator takes no rule, only the linker's options. A hyphen keeps the shell from taking one for a path.
      link_rule=("-DCMAKE_SHARED_LINKER_FLAGS_RELEASE=-INCREMENTAL:NO -MAP")
      return ;;
  esac
  if [ -n "$apple" ]; then
    # For Apple's systems CMake sets its own rule over one that it was given, and reads this file afterwards.
    mkdir -p "$build"
    echo "set(CMAKE_CXX_CREATE_SHARED_LIBRARY \"$start $flags -Wl,-map,<TARGET>.map -o <TARGET> <SONAME_FLAG> <TARGET_INSTALLNAME_DIR><TARGET_SONAME> <OBJECTS> <LINK_LIBRARIES>\")" >"$build/link_rule.cmake"
    link_rule=("-DCMAKE_USER_MAKE_RULES_OVERRIDE_CXX=$build/link_rule.cmake")
  else
    link_rule=("-DCMAKE_CXX_CREATE_SHARED_LIBRARY=$start <CMAKE_SHARED_LIBRARY_CXX_FLAGS> $flags -Wl,-Map=<TARGET>.map <SONAME_FLAG><TARGET_SONAME> -o <TARGET> <OBJECTS> <LINK_LIBRARIES>")
  fi
}

# Compiles what CMake has set up in the folder $1. Visual Studio's own record of what its compiler reads leaves out every file below the system's temporary folder, so the compiler writes a list for each source to `reads`. The compiler also defines the identifiers of Windows interfaces that a source names, which would otherwise come as an object of Microsoft's out of the SDK. MSBuild's processes would outlive the build and keep the output of this script open.
compile() {
  case $(uname) in
    MINGW* | MSYS* | CYGWIN*)
      mkdir -p "$1/reads"
      CL="-DINITGUID -sourceDependencies \"$(cygpath -am "$1/reads")\"" MSBUILDDISABLENODEREUSE=1 cmake --build "$1" --config Release --parallel "$jobs" >&2 ;;
    *) cmake --build "$1" --config Release --parallel "$jobs" >&2 ;;
  esac
}

# Builds the libraries of OCCT for a place. Every optional library of others stays out, as A-063 asks.
occt() {
  local place=$1 made=$build/$release/$1 beside='$ORIGIN' modules=() asked
  options_of "$place"
  link_rule_of "$place"
  case $place in ios* | host) if [ "$(uname)" = Darwin ]; then beside=@loader_path; fi ;; esac
  for module in FoundationClasses ModelingData ModelingAlgorithms Visualization ApplicationFramework DataExchange Draw DETools; do modules+=("-DBUILD_MODULE_$module=OFF"); done
  asked=(${place_options[@]+"${place_options[@]}"} ${link_rule[@]+"${link_rule[@]}"} "${modules[@]}" "-DBUILD_ADDITIONAL_TOOLKITS=$toolkits" -DCMAKE_BUILD_TYPE=Release -DBUILD_LIBRARY_TYPE=Shared "-DCMAKE_INSTALL_RPATH=$beside"
    -DUSE_FREETYPE=OFF -DUSE_TK=OFF -DUSE_OPENGL=OFF -DUSE_GLES2=OFF -DUSE_XLIB=OFF -DUSE_EIGEN=OFF -DUSE_TBB=OFF -DUSE_FREEIMAGE=OFF -DUSE_RAPIDJSON=OFF -DUSE_DRACO=OFF -DBUILD_GTEST=OFF)
  # Libraries that were built with other options are built again.
  if [ "$(cat "$made/installed/complete" 2>/dev/null)" = "${asked[*]}" ]; then return; fi
  unpack
  rm -f "$made/installed/complete"
  cmake -S "$source" -B "$made/objects" "-DCMAKE_INSTALL_PREFIX=$made/installed" "${asked[@]}" >&2
  compile "$made/objects"
  cmake --install "$made/objects" --config Release >&2
  printf %s "${asked[*]}" >"$made/installed/complete"
}

# Puts the libraries of OCCT for the place $1 and the shim with the marker $3 into the folder $2.
shim() {
  local place=$1 folder=$2 marker=$3 made=$build/$release/$1 objects library
  objects=$made/shim-${marker:+marked}
  options_of "$place"
  link_rule_of "$place"
  # Another copy of the workspace may have built it before, from files that are gone.
  rm -rf "$objects"
  cmake -S crates/occt-adapter/shim -B "$objects" ${place_options[@]+"${place_options[@]}"} ${link_rule[@]+"${link_rule[@]}"} -DCMAKE_BUILD_TYPE=Release "-DCMAKE_PREFIX_PATH=$made/installed" "-DPHOTO_TO_SOLID_MARKER=$marker" >&2
  compile "$objects"
  rm -rf "$folder"
  mkdir -p "$folder"
  # Only the names under which the libraries look for each other are needed, and none of them twice.
  while IFS= read -r library; do
    cp -L "$library" "$folder/$(soname "$library")"
  done < <(find -H "$made/installed" "$objects" \( -name 'libTK*.so*' -o -name 'libTK*.dylib' -o -name 'TK*.dll' -o -name 'libphoto_to_solid_occt.*' -o -name 'photo_to_solid_occt.dll' \) -type f)
  case $place in
    android-x86_64) cp "$(find "$(ndk)" -path '*x86_64-linux-android/libc++_shared.so')" "$folder/" ;;
    android-arm64-v8a) cp "$(find "$(ndk)" -path '*aarch64-linux-android/libc++_shared.so')" "$folder/" ;;
  esac
}

# Prints a linker's map. Microsoft's linker names an object of the library itself, its table of exports, and its version resource without their folder, so each gets the one that CMake gives an object elsewhere, by which the licence gate knows the owner. Apple's linker writes the strings of the program as they are, in any encoding, which sed refuses unless it reads bytes.
named() { LC_ALL=C sed -E "s#^( *[0-9a-fA-F]{4}:[0-9a-fA-F]{8} .* )([^ :]+\.(obj|exp|res))[[:space:]]*\$#\1CMakeFiles/$(basename "$1" .map).dir/\2#" "$1"; }

# The name under which other libraries ask for one: `libTKernel.so.8.0` for `libTKernel.so.8.0.2`.
soname() { basename "$1" | sed -E 's/(\.so\.[0-9]+\.[0-9]+)\.[0-9]+$/\1/; s/^(lib[A-Za-z0-9_]+\.[0-9]+\.[0-9]+)\.[0-9]+\.dylib$/\1.dylib/'; }

# Lists for the place $1, and the builds of the shim that $2 matches, the folders from which a compiler may read, and every file that it opened for OCCT and the shim, for the test `step_conformance`.
opened() {
  local made=$build/$release/$1
  "$python" - "$made" "$source" "$PWD/crates/occt-adapter/shim" "${2:-shim-*}" <<'P' >"$build/opened-$1"
import json, os, re, subprocess, sys
from pathlib import Path

made, source, shim = map(Path, sys.argv[1:4])
cache = (made / "objects/CMakeCache.txt").read_text(encoding="utf-8", errors="replace")
value = lambda name: (re.search(rf"^{name}:\w+=(.+)$", cache, re.M) or [None, ""])[1]
compiler = value("CMAKE_CXX_COMPILER") or next(line for file in made.glob("objects/CMakeFiles/*/CMakeCXXCompiler.cmake") for line in re.findall(r'CMAKE_CXX_COMPILER "([^"]+)"', file.read_text(encoding="utf-8")))
allowed = [source, shim, made]
if Path(compiler).name.lower() == "cl.exe":
    allowed += [Path(folder) for folder in os.environ.get("INCLUDE", "").split(";") if folder]
    allowed += [Path(compiler).parents[3], Path(os.environ.get("ProgramFiles(x86)", "C:/Program Files (x86)"), "Windows Kits")]
else:
    # The compiler names the folders of its own headers and of the platform's.
    asked = [compiler, "-xc++", "-E", "-v", os.devnull]
    target = value("CMAKE_CXX_COMPILER_TARGET")
    if "ANDROID_ABI" in cache:
        asked.insert(1, f"--target={ {'x86_64': 'x86_64', 'arm64-v8a': 'aarch64'}[value('ANDROID_ABI')] }-none-linux-android35")
    if value("CMAKE_OSX_SYSROOT"):
        asked[1:1] = ["-isysroot", subprocess.run(["xcrun", "--sdk", value("CMAKE_OSX_SYSROOT") if "/" not in value("CMAKE_OSX_SYSROOT") else "macosx", "--show-sdk-path"], capture_output=True, text=True, check=True).stdout.strip()]
    told = subprocess.run(asked, capture_output=True, text=True, check=True).stderr
    listed = told.split("search starts here:", 1)[1].split("End of search list.")[0]
    folders = [line.strip().split(" (")[0] for line in listed.replace("#include <...> search starts here:", "").splitlines() if line.startswith(" ")]
    allowed += [Path(folder) for folder in folders]
    # The compiler includes this one by itself before the first line of any file.
    allowed += [path for path in [Path("/usr/include/stdc-predef.h")] if path.exists()]
found, named = set(), set()
for tree in [made / "objects", *made.glob(sys.argv[4])]:
    # A linker writes such files too, and names the libraries that were built here.
    for depfile in tree.rglob("*.o.d"):
        text = depfile.read_text(encoding="utf-8", errors="replace").replace("\\\n", " ")
        if ": " in text:
            named |= {(tree, name) for name in re.split(r"(?<!\\)\s+", text.split(": ", 1)[1]) if name}
    for listing in tree.glob("reads/*.json"):
        # The compiler writes the names in small letters, and `resolve` gives each the case that it has on the disk.
        read = json.loads(listing.read_text(encoding="utf-8-sig"))["Data"]
        found |= {Path(name).resolve() for name in (read["Source"], *read["Includes"])}
# Thousands of objects open the same headers, and each path is looked up once.
found |= {(tree / name.replace("\\ ", " ")).resolve() for tree, name in named}
for folder in dict.fromkeys(path.resolve() for path in allowed):
    print(f"allowed\t{folder}")
for path in sorted(found):
    print(f"opened\t{path}")
P
}

if [ "${1:-}" = --build ]; then
  occt "$2"
  shim "$2" "$3" "${PHOTO_TO_SOLID_MARKER:-}"
  # The licence gate reads what went into the libraries: every file that the compiler opened, and the linker's map of each.
  opened "$2" "shim-${PHOTO_TO_SOLID_MARKER:+marked}"
  cp "$build/opened-$2" "$3.opened"
  find -H "$build/$release/$2/objects" "$build/$release/$2/shim-${PHOTO_TO_SOLID_MARKER:+marked}" -name '*.map' | sort | while IFS= read -r map; do named "$map"; done >"$3.map"
  exit
fi

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
failed=0

missing() {
  echo "test occt::conformance [$1] ... FAILED"
  echo "$2" >&2
  failed=1
}

# Builds everything for a place, with the marker too.
libraries() {
  occt "$1"
  shim "$1" "$build/$1/shipped" ""
  shim "$1" "$build/$1/marked" " marked by the user"
  opened "$1"
}

# Prints the path of the test program that Cargo builds for a target.
program_for() {
  cargo test --no-run --locked --message-format json -p occt-adapter --test occt --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

ios_simulator() {
  local program
  if ! start_simulator; then
    missing ios-simulator "no iOS simulator is installed, or it did not start"
    return
  fi
  libraries ios-simulator
  program=$(program_for aarch64-apple-ios-sim)
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  export SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator
  if [ "${PHOTO_TO_SOLID_ONLY:-}" != occt::relink_kit ]; then
    SIMCTL_CHILD_PHOTO_TO_SOLID_OCCT="$build/ios-simulator/shipped" SIMCTL_CHILD_PHOTO_TO_SOLID_OCCT_MARKED="$build/ios-simulator/marked" \
      SIMCTL_CHILD_PHOTO_TO_SOLID_OCCT_OPENED="$build/opened-ios-simulator" xcrun simctl spawn "$simulator" "$program" ${only[@]+"${only[@]}"} || failed=1
  fi
  if [ ${#only[@]} -eq 0 ] || [ "$PHOTO_TO_SOLID_ONLY" = occt::relink_kit ]; then
    if ! relinked_on_ios "$program"; then
      echo "test occt::relink_kit [ios-simulator] ... FAILED"
      failed=1
    fi
  fi
}

# adb carries the two streams of a device apart, so a library's half-written message could cut a test's line in two: a program joins them on the device.
android_emulator() {
  local folder=/data/local/tmp/photo-to-solid-occt program machine lacks linker abi triple
  if ! start_emulator; then
    missing android-emulator "$lacks"
    return
  fi
  case $machine in x86_64) abi=x86_64 ;; aarch64) abi=arm64-v8a ;; *) missing android-emulator "no libraries are built for $machine"; return ;; esac
  libraries "android-$abi"
  triple=${machine}_linux_android
  linker=$(find "$(ndk)" -name "$machine-linux-android35-clang" | head -n 1)
  # The mesh kernel is C++, so the NDK's compiler builds and links it.
  export "CXX_$triple=$linker++" "AR_$triple=$(dirname "$linker")/llvm-ar" "CARGO_TARGET_$(echo "$triple" | tr '[:lower:]' '[:upper:]')_LINKER=$linker++"
  program=$(program_for "$machine-linux-android")
  adb shell "rm -rf $folder && mkdir -p $folder/tmp"
  adb push "$program" "$folder/occt" >/dev/null
  adb push "$build/android-$abi/shipped" "$build/android-$abi/marked" "$folder/" >/dev/null
  adb push "$build/opened-android-$abi" "$folder/opened" >/dev/null
  if [ "${PHOTO_TO_SOLID_ONLY:-}" != occt::relink_kit ]; then
    adb shell "cd $folder && TMPDIR=$folder/tmp PHOTO_TO_SOLID_HOST=android-emulator PHOTO_TO_SOLID_OCCT=$folder/shipped PHOTO_TO_SOLID_OCCT_MARKED=$folder/marked PHOTO_TO_SOLID_OCCT_OPENED=$folder/opened ./occt ${only[*]-} 2>&1" || failed=1
  fi
  if [ ${#only[@]} -eq 0 ] || [ "$PHOTO_TO_SOLID_ONLY" = occt::relink_kit ]; then
    if ! relinked_on_android "$abi" "$machine"; then
      echo "test occt::relink_kit [android-emulator] ... FAILED"
      failed=1
    fi
  fi
}

# Puts into the relink kit $1 all that the kernel is built from.
kernel_for_kit() {
  mkdir -p "$1/kernel" "$1/scripts" "$1/crates/occt-adapter"
  cp "$build/occt-$release.tar.gz" "$1/kernel/"
  cp scripts/native_occt.sh scripts/ios_simulator.sh scripts/android_emulator.sh "$1/scripts/"
  cp -R crates/occt-adapter/shim "$1/crates/occt-adapter/"
  cp manifests/licences/occt/* "$1/"
}

# Copies the relink kit to the folder $1, in which nothing else of the project lies. Compiling OCCT again would prove nothing new, so the objects of the same source are reused, and the shim is built with the marker.
kit_apart() {
  cp -R "$build/kit/." "$1/"
  if [ -z "${PHOTO_TO_SOLID_KIT_FROM_SOURCE:-}" ]; then export PHOTO_TO_SOLID_OCCT_BUILD=$build; fi
  if [ -n "$(find "$1" -name '*.rs')" ]; then
    echo "the kit holds source of the application" >&2
    return 1
  fi
}

# Makes the relink kit for the processor $1, whose Rust name is $2, in $build/kit: the test application without a signature, its objects, and all that the kernel is built from.
android_kit() {
  local abi=$1 machine=$2 kit=$build/kit target=$2-linux-android tools stage number=0 line item
  tools=$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1)
  stage=$build/kit-stage
  rm -rf "$kit" "$stage"
  mkdir -p "$kit/objects" "$stage/lib/$abi"
  # The linker's own arguments for the program, whose files go into the kit under a number.
  touch crates/occt-adapter/tests/occt.rs
  CARGO_TARGET_DIR=$build/kit-target cargo rustc --locked -p occt-adapter --test occt --target "$target" -- -C save-temps=yes --print link-args >"$stage/told"
  grep -o '"[^"]*"' "$stage/told" | tr -d '"' >"$stage/arguments"
  while IFS= read -r item; do
    case $item in
      *-linux-android35-clang++ | -o) ;;
      *) if [ -f "$item" ]; then
          number=$((number + 1))
          line=$number-$(basename "$item")
          # The program itself is what the linker writes.
          case $(tail -n 1 "$stage/last" 2>/dev/null) in -o) ;; *) cp "$item" "$kit/objects/$line"; echo "$line" ;; esac
        else
          case $item in -L* | -l* | -Wl,* | -f* | -no* | -pie | -shared | --target=* | -m*) case $item in -L*) ;; *) echo "$item" ;; esac ;; esac
        fi ;;
    esac
    echo "$item" >"$stage/last"
  done <"$stage/arguments" >"$kit/objects/arguments"
  echo "$abi" >"$kit/abi"
  echo "$machine" >"$kit/machine"
  kernel_for_kit "$kit"
  cp crates/occt-adapter/kit/relink-android.sh "$kit/relink.sh"
  # As it ships, with the program that Cargo linked and the kernel as it is.
  cp "$build/android-$abi/shipped"/*.so "$stage/lib/$abi/"
  cp "$(program_for "$target")" "$stage/lib/$abi/libprogram.so"
  "$tools/aapt2" link --manifest crates/occt-adapter/kit/AndroidManifest.xml -I "$(find "$ANDROID_HOME/platforms" -name android.jar | sort -V | tail -n 1)" -o "$kit/unsigned.apk"
  (cd "$stage" && zip --quiet --recurse-paths "$kit/unsigned.apk" lib)
}

# Uses the kit as a user would, in a folder that holds nothing else of the project, and exports with the application that comes out.
relinked_on_android() {
  local abi=$1 machine=$2 kit package=org.photo_to_solid.kit libraries folder
  android_kit "$abi" "$machine" || return 1
  kit=$(mktemp -d)
  kit_apart "$kit" || return 1
  export KEYSTORE_PASSWORD=throwaway
  keytool -genkeypair -keystore "$kit/key" -storepass "$KEYSTORE_PASSWORD" -keypass "$KEYSTORE_PASSWORD" -alias user -keyalg RSA -keysize 2048 -validity 2 -dname "CN=Somebody" >&2 || return 1
  env -u PHOTO_TO_SOLID_ONLY "$kit/relink.sh" "$kit/key" "$kit/changed.apk" " relinked by the user" >&2 || return 1
  adb uninstall "$package" >/dev/null 2>&1 || true
  adb install "$kit/changed.apk" >&2 || return 1
  rm -rf "$kit"
  libraries=$(adb shell pm path "$package" | tr -d '\r' | sed -n 's/^package:\(.*\)\/base\.apk$/\1/p')/lib/$machine
  folder=/data/data/$package/files
  adb shell "run-as $package sh -c 'mkdir -p $folder && cd $folder && TMPDIR=$folder PHOTO_TO_SOLID_HOST=android-emulator PHOTO_TO_SOLID_OCCT=$libraries $libraries/libprogram.so --exact occt::relink_kit 2>&1'"
}

# Makes the relink kit for the iOS Simulator in $build/kit, with the test program $1: the test application without a signature, its objects, and all that the kernel is built from.
ios_kit() {
  local kit=$build/kit stage=$build/kit-stage application
  application=$stage/kit.app
  rm -rf "$kit" "$stage"
  mkdir -p "$kit/objects" "$application/Frameworks"
  touch crates/occt-adapter/tests/occt.rs
  CARGO_TARGET_DIR=$build/kit-target cargo rustc --locked -p occt-adapter --test occt --target aarch64-apple-ios-sim -- -C save-temps=yes --print link-args >"$stage/told" || return 1
  # The linker's own arguments for the program, whose files go into the kit under a number. The user has another SDK and names another program.
  python3 - "$stage/told" "$kit/objects" <<'END' || return 1
import pathlib, shlex, shutil, sys
told, folder = sys.argv[1:]
line = next(line for line in pathlib.Path(told).read_text(encoding="utf-8").splitlines() if '"-o"' in line)
words = shlex.split(line)
words = iter(words[words.index("cc") + 1:])
kept = []
for word in words:
    if word in ("-o", "-isysroot"):
        next(words)
    elif pathlib.Path(word).is_file():
        kept.append(f"{len(kept)}-{pathlib.Path(word).name}")
        shutil.copy(word, pathlib.Path(folder, kept[-1]))
    elif not word.startswith("-L"):
        kept.append(word)
pathlib.Path(folder, "arguments").write_text("".join(shlex.quote(word) + "\n" for word in kept), encoding="utf-8")
END
  echo ios-simulator >"$kit/place"
  echo iphonesimulator >"$kit/sdk"
  kernel_for_kit "$kit"
  cp crates/occt-adapter/kit/relink-ios.sh "$kit/relink.sh"
  # As it ships, with the program that Cargo linked and the kernel as it is.
  cp crates/occt-adapter/kit/Info.plist "$application/"
  cp "$build/ios-simulator/shipped"/*.dylib "$application/Frameworks/"
  cp "$1" "$application/program"
  (cd "$stage" && zip --quiet --recurse-paths "$kit/unsigned.zip" kit.app)
}

# Makes a signing identity that no one trusts, in the keychain file $1, which the system's list of keychains does not get.
throwaway_identity() {
  local folder
  folder=$(mktemp -d)
  printf '%s\n' '[req]' 'distinguished_name = name' 'x509_extensions = use' 'prompt = no' '[name]' 'CN = Somebody' '[use]' 'keyUsage = critical, digitalSignature' 'extendedKeyUsage = critical, codeSigning' >"$folder/config"
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 2 -config "$folder/config" -keyout "$folder/key" -out "$folder/certificate" 2>/dev/null &&
    /usr/bin/openssl pkcs12 -export -inkey "$folder/key" -in "$folder/certificate" -out "$folder/identity" -passout pass:throwaway &&
    security create-keychain -p throwaway "$1" &&
    security import "$folder/identity" -k "$1" -f pkcs12 -P throwaway -T /usr/bin/codesign >/dev/null &&
    security set-key-partition-list -S apple-tool:,apple: -s -k throwaway "$1" >/dev/null || return 1
  rm -rf "$folder"
}

# Uses the kit as a user would, in a folder that holds nothing else of the project, and exports with the application that comes out.
relinked_on_ios() {
  local kit package=org.phototosolid.kit application
  ios_kit "$1" || return 1
  kit=$(mktemp -d)
  kit_apart "$kit" || return 1
  throwaway_identity "$kit/own.keychain" >&2 || return 1
  env -u PHOTO_TO_SOLID_ONLY KEYCHAIN="$kit/own.keychain" "$kit/relink.sh" Somebody "$kit/changed.app" " relinked by the user" >&2 || return 1
  security delete-keychain "$kit/own.keychain"
  xcrun simctl uninstall "$simulator" "$package" >/dev/null 2>&1 || true
  xcrun simctl install "$simulator" "$kit/changed.app" >&2 || return 1
  rm -rf "$kit"
  application=$(xcrun simctl get_app_container "$simulator" "$package" app) || return 1
  SIMCTL_CHILD_PHOTO_TO_SOLID_OCCT="$application/Frameworks" xcrun simctl spawn "$simulator" "$application/program" --exact occt::relink_kit
}

# The relink kit is a mobile host's alone.
if [ "${PHOTO_TO_SOLID_ONLY:-}" != occt::relink_kit ]; then
  libraries host
  # The libraries find each other in their own folder, so no variable helps them here.
  env -u LD_LIBRARY_PATH -u DYLD_LIBRARY_PATH PHOTO_TO_SOLID_OCCT="$build/host/shipped" PHOTO_TO_SOLID_OCCT_MARKED="$build/host/marked" PHOTO_TO_SOLID_OCCT_OPENED="$build/opened-host" \
    cargo test --locked -p occt-adapter --test occt -- ${only[@]+"${only[@]}"} || failed=1
fi

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
esac
exit "$failed"
