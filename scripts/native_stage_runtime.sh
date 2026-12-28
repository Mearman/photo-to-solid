#!/usr/bin/env bash
# The suite `runtime` of T-004: the native test program on this machine and on the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment only this machine is tested. A mobile host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
failed=0

# Prints the path of the test program that Cargo builds for a target.
build() {
  cargo test --no-run --locked --message-format json -p stage-runtime --test runtime --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

missing() {
  echo "test runtime::$1 [$1] ... FAILED"
  echo "$2" >&2
  failed=1
}

# `cargo test` stops at the first package that fails, so the packages are tested in one call that goes on.
cargo test --locked --no-fail-fast -p stage-runtime -p store-native -- ${only[@]+"${only[@]}"} || failed=1

ios_simulator() {
  local name=photo-to-solid-t004 program
  local runtime
  runtime=$(xcrun simctl list runtimes available | sed -n 's/^iOS .* - \(com\.apple\.[^ ]*\).*/\1/p' | tail -n 1)
  if [ -z "$runtime" ]; then
    missing ios-simulator "no iOS simulator runtime is installed"
    return
  fi
  program=$(build aarch64-apple-ios-sim)
  xcrun simctl delete "$name" >/dev/null 2>&1 || true
  xcrun simctl create "$name" com.apple.CoreSimulator.SimDeviceType.iPhone-17 "$runtime" >/dev/null
  xcrun simctl bootstatus "$name" -b >/dev/null
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator SIMCTL_CHILD_PHOTO_TO_SOLID_FILES="$PWD" \
    xcrun simctl spawn "$name" "$program" ${only[@]+"${only[@]}"} || failed=1
  xcrun simctl delete "$name" >/dev/null
}

# adb carries the two streams of a device apart, so a library's half-written message could cut a test's line in two: a program joins them on the device.
android_emulator() {
  local folder=/data/local/tmp/photo-to-solid program linker machine image
  if ! command -v adb >/dev/null || ! adb get-state >/dev/null 2>&1; then
    if ! command -v emulator >/dev/null; then
      missing android-emulator "neither a running Android device nor the emulator was found"
      return
    fi
    # The name of a package is its folder with semicolons.
    image=$(cd "${ANDROID_HOME:?}" && find system-images -mindepth 3 -maxdepth 3 -type d | sort | tail -n 1 | tr / ';')
    echo no | avdmanager create avd --force --name photo-to-solid --package "$image" >/dev/null
    # The memory is that of the mobile reference host in configs/benchmark.json, since the browser suite goes on with this emulator.
    emulator -avd photo-to-solid -memory 4096 -no-window -no-audio -no-boot-anim -gpu swiftshader_indirect >/dev/null 2>&1 &
    adb wait-for-device
  fi
  until [ "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1 ]; do sleep 1; done
  adb root >/dev/null
  # Becoming root restarts the device's end of adb some time after the command has returned.
  until [ "$(adb shell id -u | tr -d '\r')" = 0 ]; do sleep 1; done
  machine=$(adb shell uname -m | tr -d '\r')
  linker=$(find "${ANDROID_HOME:?}/ndk" -name "$machine-linux-android35-clang" | sort | tail -n 1)
  if [ -z "$linker" ]; then
    missing android-emulator "the NDK has no linker for $machine"
    return
  fi
  export "CARGO_TARGET_$(echo "${machine}_linux_android" | tr '[:lower:]' '[:upper:]')_LINKER=$linker"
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
