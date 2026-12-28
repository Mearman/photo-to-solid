#!/usr/bin/env bash
# The suite `mobile` of T-011: measured reconstruction on the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment the tests run on this machine. A mobile host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/ios_simulator.sh
. scripts/ios_simulator.sh
# shellcheck source=scripts/android_emulator.sh
. scripts/android_emulator.sh

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
files=(configs tests/fixtures/compute tests/fixtures/measured)
failed=0

# Prints the path of the test program that Cargo builds for a target.
build() {
  cargo test --no-run --locked --message-format json-render-diagnostics -p recon-testkit --test mobile --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

missing() {
  local name
  for name in matching_on_native small_scene; do echo "test mobile::$name [$1] ... FAILED"; done
  echo "$2" >&2
  failed=1
}

ios_simulator() {
  local program
  program=$(build aarch64-apple-ios-sim)
  if ! start_simulator; then
    missing ios-simulator "no iOS simulator is installed, or it did not start"
    return
  fi
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator SIMCTL_CHILD_PHOTO_TO_SOLID_FILES="$PWD" \
    SIMCTL_CHILD_PHOTO_TO_SOLID_ENVIRONMENT=macos-ci \
    xcrun simctl spawn "$simulator" "$program" ${only[@]+"${only[@]}"} || failed=1
}

# adb carries the two streams of a device apart, so a library's half-written message could cut a test's line in two: a program joins them on the device.
android_emulator() {
  local folder=/data/local/tmp/photo-to-solid-recon program machine lacks file compiler triple
  if ! start_emulator; then
    missing android-emulator "$lacks"
    return
  fi
  # The surroundings of the tests come with the solid engine's kernels, which are C++.
  compiler=$(find "${ANDROID_HOME:?}/ndk" -name "$machine-linux-android35-clang++" | sort | tail -n 1)
  triple="${machine}_linux_android"
  export "CXX_$triple=$compiler" "AR_$triple=$(dirname "$compiler")/llvm-ar"
  program=$(build "$machine-linux-android")
  adb shell "rm -rf $folder && mkdir -p $folder/tests/fixtures"
  adb push "$program" "$folder/mobile" >/dev/null
  for file in "${files[@]}"; do adb push "$file" "$folder/$(dirname "$file")/" >/dev/null; done
  adb shell "cd $folder && PHOTO_TO_SOLID_FILES=$folder PHOTO_TO_SOLID_HOST=android-emulator PHOTO_TO_SOLID_ENVIRONMENT=linux-ci ./mobile ${only[*]-} 2>&1" || failed=1
}

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
  *) cargo test --locked -p recon-testkit --test mobile -- ${only[@]+"${only[@]}"} || failed=1 ;;
esac
exit "$failed"
