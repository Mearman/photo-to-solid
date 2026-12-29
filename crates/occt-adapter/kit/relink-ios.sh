#!/usr/bin/env bash
# Puts your own version of the exact kernel into this application and signs the result with your own identity (A-016). Nothing of the application's source is needed.
#
#   relink.sh IDENTITY APPLICATION [MARKER]
#
# IDENTITY is the name or digest of a signing identity of yours, which is looked for in the keychain file that KEYCHAIN names, if it does, and APPLICATION is the folder to write, whose name ends in `.app`. Xcode must be installed. Change the source below kernel/source first, or crates/occt-adapter/shim. Every STEP export records the version of the kernel with MARKER after it.
#
# The kit holds the unsigned application (unsigned.zip), the object files of its program with the linker's arguments (objects/), and the source of the kernel with the scripts that build it.
set -euo pipefail
cd "$(dirname "$0")"
if [ $# -lt 2 ]; then
  sed -n '2,/^set /{/^#/s/^# \{0,1\}//p;}' relink.sh >&2
  exit 2
fi
identity=$1 result=$2 marker=${3:-}
place=$(cat place)
sdk=$(cat sdk)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
PHOTO_TO_SOLID_OCCT_BUILD=${PHOTO_TO_SOLID_OCCT_BUILD:-$PWD/kernel} PHOTO_TO_SOLID_MARKER=$marker scripts/native_occt.sh --build "$place" "$work/kernel"
unzip -q unsigned.zip -d "$work/application"
application=$(find "$work/application" -maxdepth 1 -name '*.app')
cp "$work"/kernel/*.dylib "$application/Frameworks/"
# The program of the application, linked again from its own objects.
(cd objects && xcrun --sdk "$sdk" clang @arguments -o "$application/program")

for part in "$application"/Frameworks/*.dylib "$application"; do
  codesign --force ${KEYCHAIN:+--keychain "$KEYCHAIN"} --sign "$identity" "$part"
done
codesign --verify --strict "$application"
rm -rf "$result"
mv "$application" "$result"
