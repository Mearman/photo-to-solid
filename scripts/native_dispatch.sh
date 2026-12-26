#!/usr/bin/env bash
# The suite `native` of T-003: scripts/native_dispatch.sh WORKLOAD dispatches the workload on every native backend of this machine, and of the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment only this machine is tested. A mobile host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."

workload=${1:?"usage: scripts/native_dispatch.sh WORKLOAD"}
[ -f "$workload" ] || { echo "there is no workload at $workload" >&2; exit 2; }
export PHOTO_TO_SOLID_WORKLOAD=$workload
only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
failed=0

# Metal checks each call against its rules, which finds what one GPU forgives and another does not.
export MTL_DEBUG_LAYER=1

# The driver of OpenVINO comes with the pinned Python package.
if [ "$(uname)" = Linux ] && [ -z "${PHOTO_TO_SOLID_OPENVINO:-}" ]; then
  library=$(python3 -c 'import glob, os, openvino; print(max(glob.glob(os.path.join(os.path.dirname(openvino.__file__), "libs", "libopenvino_c.so*")), default=""))' 2>/dev/null || true)
  if [ -n "$library" ]; then export PHOTO_TO_SOLID_OPENVINO=$library; fi
fi

# Prints the path of the test program that Cargo builds for a target.
build() {
  cargo test --no-run --locked --message-format json -p compute-backend --test native --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

missing() {
  echo "test native::$1 [$1] ... FAILED"
  echo "$2" >&2
  failed=1
}

cargo test --locked -p compute-backend --test native -- ${only[@]+"${only[@]}"} || failed=1

ios_simulator() {
  local name=photo-to-solid-t003 program runtime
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
    SIMCTL_CHILD_PHOTO_TO_SOLID_WORKLOAD="$workload" SIMCTL_CHILD_PHOTO_TO_SOLID_ENVIRONMENT=macos-ci \
    xcrun simctl spawn "$name" "$program" ${only[@]+"${only[@]}"} || failed=1
  xcrun simctl delete "$name" >/dev/null
}

android_emulator() {
  local folder=/data/local/tmp/photo-to-solid program linker machine
  if ! command -v adb >/dev/null || ! adb get-state >/dev/null 2>&1; then
    if ! command -v emulator >/dev/null; then
      missing android-emulator "neither a running Android device nor the emulator was found"
      return
    fi
    echo no | avdmanager create avd --force --name photo-to-solid --package "$(sdkmanager --list_installed 2>/dev/null | sed -n 's/^ *\(system-images[^ ]*\).*/\1/p' | head -n 1)" >/dev/null
    emulator -avd photo-to-solid -no-window -no-audio -no-boot-anim -gpu swiftshader_indirect >/dev/null 2>&1 &
    adb wait-for-device
  fi
  until [ "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1 ]; do sleep 1; done
  adb root >/dev/null
  adb wait-for-device
  machine=$(adb shell uname -m | tr -d '\r')
  linker=$(find "${ANDROID_HOME:?}/ndk" -name "$machine-linux-android35-clang" | sort | tail -n 1)
  if [ -z "$linker" ]; then
    missing android-emulator "the NDK has no linker for $machine"
    return
  fi
  export "CARGO_TARGET_$(echo "${machine}_linux_android" | tr '[:lower:]' '[:upper:]')_LINKER=$linker"
  program=$(build "$machine-linux-android")
  adb shell "rm -rf $folder && mkdir -p $folder/configs $folder/tests/fixtures $folder/tmp"
  adb push "$program" "$folder/native" >/dev/null
  adb push configs/limits.json configs/parity_tolerances.json "$folder/configs/" >/dev/null
  adb push tests/fixtures/compute "$folder/tests/fixtures/" >/dev/null
  adb shell "cd $folder && TMPDIR=$folder/tmp PHOTO_TO_SOLID_FILES=$folder PHOTO_TO_SOLID_WORKLOAD=$workload PHOTO_TO_SOLID_HOST=android-emulator ./native ${only[*]-}" || failed=1
}

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
esac
exit "$failed"
