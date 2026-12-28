#!/usr/bin/env bash
# The suite `kernels` of T-006: the native kernels and the writers on this machine and on the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment only this machine is tested. A mobile host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
files=(configs/limits.json configs/parity_tolerances.json tests/fixtures/solid/booleans.json tests/fixtures/solid/serialised.json)
failed=0

# Prints the path of the test program that Cargo builds for a target.
build() {
  cargo test --no-run --locked --message-format json -p solid-testkit --test kernels --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

missing() {
  echo "test kernels::$1 [$1] ... FAILED"
  echo "$2" >&2
  failed=1
}

cargo test --locked -p solid-testkit --test kernels -- ${only[@]+"${only[@]}"} || failed=1

ios_simulator() {
  local name=photo-to-solid-t006 program runtime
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
  local folder=/data/local/tmp/photo-to-solid-kernels program compiler machine triple image file
  if ! command -v adb >/dev/null || ! adb get-state >/dev/null 2>&1; then
    if ! command -v emulator >/dev/null; then
      missing android-emulator "neither a running Android device nor the emulator was found"
      return
    fi
    # The folders of an installed image spell its name.
    image=$(cd "${ANDROID_HOME:?}" && printf '%s\n' system-images/*/*/* | head -n 1 | tr / ';')
    echo no | avdmanager create avd --force --name photo-to-solid-kernels --package "$image" >/dev/null
    emulator -avd photo-to-solid-kernels -no-window -no-audio -no-boot-anim -gpu swiftshader_indirect >/dev/null 2>&1 &
    adb wait-for-device
  fi
  until [ "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1 ]; do sleep 1; done
  machine=$(adb shell uname -m | tr -d '\r')
  compiler=$(find "${ANDROID_HOME:?}/ndk" -name "$machine-linux-android35-clang++" | sort | tail -n 1)
  if [ -z "$compiler" ]; then
    missing android-emulator "the NDK has no C++ compiler for $machine"
    return
  fi
  triple="${machine}_linux_android"
  # The kernels are C++, so the NDK's compiler builds and links them.
  export "CXX_$triple=$compiler" "AR_$triple=$(dirname "$compiler")/llvm-ar"
  export "CARGO_TARGET_$(echo "$triple" | tr '[:lower:]' '[:upper:]')_LINKER=$compiler"
  program=$(build "$machine-linux-android")
  adb shell "rm -rf $folder && mkdir -p $folder/configs $folder/tests/fixtures/solid"
  adb push "$program" "$folder/kernels" >/dev/null
  for file in "${files[@]}"; do adb push "$file" "$folder/$file" >/dev/null; done
  adb shell "cd $folder && PHOTO_TO_SOLID_FILES=$folder PHOTO_TO_SOLID_HOST=android-emulator ./kernels ${only[*]-} 2>&1" || failed=1
}

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
esac
exit "$failed"
