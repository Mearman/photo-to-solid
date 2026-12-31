#!/usr/bin/env bash
# Puts your own version of the exact kernel into this application and signs the result with your own identity (A-016). Nothing of the application's source is needed.
#
#   relink.sh IDENTITY APPLICATION [MARKER]
#
# IDENTITY is the name or digest of a signing identity of yours, which is looked for in the keychain file that KEYCHAIN names, if it does, and APPLICATION is the folder to write, whose name ends in `.app`. Xcode must be installed. To change the kernel, first unpack objects.tar.gz here with `tar -xzf objects.tar.gz`, then change the shim in crates/occt-adapter/shim, or OCCT's source, which the script unpacks to kernel/8_0_2/source when it first builds. Every STEP export records the version of the kernel with MARKER after it.
#
# The kit beside this script is the unsigned application (unsigned.zip) and objects.tar.gz, which this script unpacks here: the object files of the program with the linker's arguments (objects/), and the source of the kernel with the scripts that build it.
set -euo pipefail
cd "$(dirname "$0")"
if [ $# -lt 2 ]; then
  sed -n '2,/^set /{/^#/s/^# \{0,1\}//p;}' relink.sh >&2
  exit 2
fi
[ -d objects ] || tar -xzf objects.tar.gz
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
(cd objects && xcrun --sdk "$sdk" clang @arguments -L"$(xcrun --sdk "$sdk" --show-sdk-path)/usr/lib/swift" -o "$application/program")

for part in "$application"/Frameworks/*.dylib "$application"; do
  codesign --force ${KEYCHAIN:+--keychain "$KEYCHAIN"} --sign "$identity" "$part"
done
codesign --verify --strict "$application"
rm -rf "$result"
mv "$application" "$result"
