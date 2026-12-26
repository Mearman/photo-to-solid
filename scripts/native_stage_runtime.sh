#!/usr/bin/env bash
# The suite `runtime` of T-004: the native test program on this machine and on the mobile host that the environment has.
#
# A caller can name another package with such a test program in NATIVE_PACKAGE, the program in NATIVE_TEST, and the prefix of its tests in NATIVE_SUITE, as scripts/native_ingestion.sh does.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment only this machine is tested. A mobile host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/ios_simulator.sh
. scripts/ios_simulator.sh
# shellcheck source=scripts/android_emulator.sh
. scripts/android_emulator.sh

package=${NATIVE_PACKAGE:-stage-runtime}
program_name=${NATIVE_TEST:-runtime}
suite=${NATIVE_SUITE:-runtime}
packages=(-p "$package")
if [ "$package" = stage-runtime ]; then packages+=(-p store-native); fi

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
failed=0

# Prints the path of the test program that Cargo builds for a target.
build() {
  cargo test --no-run --locked --message-format json -p "$package" --test "$program_name" --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

missing() {
  echo "test $suite::$1 [$1] ... FAILED"
  echo "$2" >&2
  failed=1
}

# `cargo test` stops at the first package that fails, so the packages are tested in one call that goes on.
cargo test --locked --no-fail-fast "${packages[@]}" -- ${only[@]+"${only[@]}"} || failed=1

ios_simulator() {
  local program
  program=$(build aarch64-apple-ios-sim)
  if ! start_simulator; then
    missing ios-simulator "no iOS simulator is installed, or it did not start"
    return
  fi
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator SIMCTL_CHILD_PHOTO_TO_SOLID_FILES="$PWD" \
    xcrun simctl spawn "$simulator" "$program" ${only[@]+"${only[@]}"} || failed=1
}

# adb carries the two streams of a device apart, so a library's half-written message could cut a test's line in two: a program joins them on the device.
android_emulator() {
  local folder=/data/local/tmp/photo-to-solid program machine lacks
  if ! start_emulator; then
    missing android-emulator "$lacks"
    return
  fi
  program=$(build "$machine-linux-android")
  adb shell "rm -rf $folder && mkdir -p $folder/configs $folder/tests/fixtures/storage $folder/tmp"
  adb push "$program" "$folder/runtime" >/dev/null
  adb push configs/limits.json "$folder/configs/" >/dev/null
  adb push tests/fixtures/storage/mapping_workload.json "$folder/tests/fixtures/storage/" >/dev/null
  adb shell "cd $folder && TMPDIR=$folder/tmp PHOTO_TO_SOLID_FILES=$folder PHOTO_TO_SOLID_HOST=android-emulator ./runtime ${only[*]-} 2>&1" || failed=1
}

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
esac
exit "$failed"
