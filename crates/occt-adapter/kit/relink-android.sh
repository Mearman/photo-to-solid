#!/usr/bin/env bash
# Puts your own version of the exact kernel into this application and signs the result with your own key (A-016). Nothing of the application's source is needed.
#
#   relink.sh KEYSTORE APK [MARKER]
#
# KEYSTORE is a key store of yours, whose password is in KEYSTORE_PASSWORD, and APK is the file to write. ANDROID_HOME names an Android SDK with the NDK and the build tools. To change the kernel, first unpack objects.tar.gz here with `tar -xzf objects.tar.gz`, then change the shim in crates/occt-adapter/shim, or OCCT's source, which the script unpacks to kernel/8_0_2/source when it first builds. Every STEP export records the version of the kernel with MARKER after it.
#
# The kit beside this script is the unsigned application (unsigned.apk) and objects.tar.gz, which this script unpacks here: the object files of the program with the linker's arguments (objects/), and the source of the kernel with the scripts that build it.
set -euo pipefail
cd "$(dirname "$0")"
if [ $# -lt 2 ]; then
  sed -n '2,/^set /{/^#/s/^# \{0,1\}//p;}' relink.sh >&2
  exit 2
fi
[ -d objects ] || tar -xzf objects.tar.gz
keystore=$1 result=$2 marker=${3:-}
abi=$(cat abi)
machine=$(cat machine)
tools=$(find "${ANDROID_HOME:?names no Android SDK}/build-tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1)
linker=$(find "$ANDROID_HOME/ndk" -name "$machine-linux-android35-clang++" | sort | tail -n 1)
if [ -z "$tools" ] || [ -z "$linker" ]; then
  echo "the Android SDK in $ANDROID_HOME has no build tools or no NDK" >&2
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/lib/$abi"
PHOTO_TO_SOLID_OCCT_BUILD=${PHOTO_TO_SOLID_OCCT_BUILD:-$PWD/kernel} PHOTO_TO_SOLID_MARKER=$marker scripts/native_occt.sh --build "android-$abi" "$work/kernel"
cp "$work"/kernel/*.so "$work/lib/$abi/"
# The program of the application, linked again from its own objects.
(cd objects && "$linker" @arguments -o "$work/lib/$abi/libprogram.so")

cp unsigned.apk "$work/changed.apk"
(cd "$work" && zip --quiet --delete changed.apk "lib/$abi/*" && zip --quiet --recurse-paths changed.apk lib)
"$tools/zipalign" -f -P 16 4 "$work/changed.apk" "$work/aligned.apk"
"$tools/apksigner" sign --ks "$keystore" --ks-pass env:KEYSTORE_PASSWORD --out "$result" "$work/aligned.apk"
"$tools/apksigner" verify "$result"
