#!/usr/bin/env bash
# The suite `runtime` of T-009: the custom models in the application's pipeline on every host that the environment has: this machine, a mobile host, and the browsers.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment the tests run on this machine alone. The checkpoints of configs/checkpoints.json are fetched first, and mock ones stand in where that file does not exist. A host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/ios_simulator.sh
. scripts/ios_simulator.sh
# shellcheck source=scripts/android_emulator.sh
. scripts/android_emulator.sh

names=(slot_swap sparse_dispatch parametric_dispatch kernels_on_gpu generated_is_inferred tier_selection grammar_masking decoder_depth mobile_peak)
only=()
# The names of the test program lack the suite's.
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "${PHOTO_TO_SOLID_ONLY##*::}"); fi
files=(configs manifests/deps.json tests/fixtures/custom)
failed=0
if [ -f configs/checkpoints.json ]; then
  "$(command -v python3 || command -v python)" scripts/fetch_checkpoints.py
  files+=(target/checkpoints reports/custom_models.json)
fi

# Puts the suite, and the host where one is named, into the lines of a test program.
told() { sed -E "s/^test ([a-z_]+) \.\.\./test runtime::\1${1:+ [$1]} .../"; }

# Prints the path of the test program that Cargo builds for a target.
build() {
  cargo test --no-run --locked --message-format json-render-diagnostics -p orchestrator --test custom_models --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

missing() {
  local name
  for name in "${names[@]}"; do echo "test runtime::$name [$1] ... FAILED"; done
  echo "$2" >&2
  failed=1
}

native() {
  cargo test --locked -p orchestrator --test custom_models -- --show-output ${only[@]+"${only[@]}"} | told "" || failed=1
}

ios_simulator() {
  local program
  program=$(build aarch64-apple-ios-sim)
  if ! start_simulator; then
    missing ios-simulator "no iOS simulator is installed, or it did not start"
    return
  fi
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  SIMCTL_CHILD_PHOTO_TO_SOLID_FILES="$PWD" SIMCTL_CHILD_PHOTO_TO_SOLID_ENVIRONMENT=macos-ci \
    xcrun simctl spawn "$simulator" "$program" --show-output ${only[@]+"${only[@]}"} | told ios-simulator || failed=1
}

# adb carries the two streams of a device apart, so a library's half-written message could cut a test's line in two: a program joins them on the device.
android_emulator() {
  local folder=/data/local/tmp/photo-to-solid-custom program machine lacks file compiler triple
  if ! start_emulator; then
    missing android-emulator "$lacks"
    return
  fi
  # The solid kernels are C++.
  compiler=$(find "${ANDROID_HOME:?}/ndk" -name "$machine-linux-android35-clang++" | sort | tail -n 1)
  triple="${machine}_linux_android"
  export "CXX_$triple=$compiler" "AR_$triple=$(dirname "$compiler")/llvm-ar"
  program=$(build "$machine-linux-android")
  adb shell "rm -rf $folder && mkdir -p $folder"
  adb push "$program" "$folder/custom_models" >/dev/null
  for file in "${files[@]}"; do
    adb shell "mkdir -p $folder/$(dirname "$file")"
    adb push "$file" "$folder/$(dirname "$file")/" >/dev/null
  done
  adb shell "cd $folder && PHOTO_TO_SOLID_FILES=$folder PHOTO_TO_SOLID_ENVIRONMENT=linux-ci ./custom_models --show-output ${only[*]-} 2>&1" | told android-emulator || failed=1
  # The mobile browser's harness boots the device that it needs, or takes this one while it still runs.
}

native
case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci)
    playwright test tests/browser/custom-models.spec.ts || failed=1
    android_emulator
    wdio tests/browser/custom-models.mobile.conf.ts || failed=1
    ;;
  macos-ci)
    ios_simulator
    wdio tests/browser/custom-models.mobile.conf.ts || failed=1
    ;;
esac
exit "$failed"
