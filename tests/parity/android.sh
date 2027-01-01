#!/usr/bin/env bash
# The parity driver of the Android application: tests/parity/android.sh FIXTURE... builds the shipped bundle, signs its application with a key made for this run, installs it on the emulator, and works its screen through tests/parity/android.cjs, which prints what scripts/parity.py reads.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"; adb emu kill >/dev/null 2>&1 || true' EXIT
{
  python3 scripts/build_dist.py android
  packages=(dist/android/occt/relink/unsigned.apk)
  if node -e 'process.exit(require("./tests/parity/jobs.cjs").faulted(process.argv.slice(1)) ? 0 : 1)' "$@"; then
    packages+=("$(python3 scripts/build_faulty.py android | tail -n 1)/unsigned.apk")
  fi
  tools=$(find "${ANDROID_HOME:?}/build-tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1)
  keytool -genkeypair -keystore "$work/key" -storepass android -keypass android -alias test -keyalg RSA -keysize 2048 -validity 2 -dname CN=test
  for at in "${!packages[@]}"; do
    "$tools/zipalign" -f -P 16 4 "${packages[at]}" "$work/aligned.apk"
    "$tools/apksigner" sign --ks "$work/key" --ks-pass pass:android --out "$work/application-$at.apk" "$work/aligned.apk"
  done
  # shellcheck source=scripts/android_emulator.sh
  source scripts/android_emulator.sh
  start_emulator || { echo "$lacks"; exit 1; }
  # The bundle is for the processors of phones, which the image for a PC translates.
  adb install --abi arm64-v8a "$work/application-0.apk"
} >&2
PARITY_KEYSTORE="$work/key" PARITY_APPLICATION="$work/application" node tests/parity/android.cjs "$@"
