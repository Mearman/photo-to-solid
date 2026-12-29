#!/usr/bin/env bash
# The suite `native` of T-003: scripts/native_dispatch.sh WORKLOAD dispatches the workload on every native backend of this machine, and of the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment only this machine is tested. A mobile host that the environment has and this script cannot reach fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/ios_simulator.sh
. scripts/ios_simulator.sh
# shellcheck source=scripts/android_emulator.sh
. scripts/android_emulator.sh

workload=${1:?"usage: scripts/native_dispatch.sh WORKLOAD"}
[ -f "$workload" ] || { echo "there is no workload at $workload" >&2; exit 2; }
export PHOTO_TO_SOLID_WORKLOAD=$workload
only=()
# The harness names every test `native::…`, while a suite of PLAN.md such as `operators` gives its own name to the same test.
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then
  export PHOTO_TO_SOLID_ONLY="native::${PHOTO_TO_SOLID_ONLY##*::}"
  only=(--exact "$PHOTO_TO_SOLID_ONLY")
fi
failed=0

# Metal checks each call against its rules, which finds what one GPU forgives and another does not.
export MTL_DEBUG_LAYER=1

# The driver of OpenVINO comes with the pinned Python package.
if [ "$(uname)" = Linux ] && [ -z "${PHOTO_TO_SOLID_OPENVINO:-}" ]; then
  library=$(python3 -c 'import glob, os, openvino; print(max(glob.glob(os.path.join(os.path.dirname(openvino.__file__), "libs", "libopenvino_c.so*")), default=""))' 2>/dev/null || true)
  if [ -n "$library" ]; then export PHOTO_TO_SOLID_OPENVINO=$library; fi
fi

# The runtime that Windows ML brings along on Windows is among the test tools on Linux.
if [ "$(uname)" = Linux ] && [ -z "${PHOTO_TO_SOLID_ONNXRUNTIME:-}" ]; then
  library=$(python3 -c 'import glob, os, onnxruntime; print(max(glob.glob(os.path.join(os.path.dirname(onnxruntime.__file__), "capi", "libonnxruntime.so*")), default=""))' 2>/dev/null || true)
  if [ -n "$library" ]; then export PHOTO_TO_SOLID_ONNXRUNTIME=$library; fi
fi

# Prints the path of the test program that Cargo builds for a target.
build() {
  cargo test --no-run --locked --message-format json-render-diagnostics -p compute-backend --test native --target "$1" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}

# Packs a library as the application of tests/native/AndroidManifest.xml, signed with a key that is made for it.
pack() {
  local library=$1 machine=$2 folder=$3 abi=$2 tools platform
  if [ "$machine" = aarch64 ]; then abi=arm64-v8a; fi
  tools=$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 | sort | tail -n 1)
  platform=$(find "$ANDROID_HOME/platforms" -mindepth 1 -maxdepth 1 | sort | tail -n 1)
  rm -rf "$folder" && mkdir -p "$folder/lib/$abi"
  cp "$library" "$folder/lib/$abi/libandroid_host.so"
  "$tools/aapt2" link -o "$folder/plain.apk" -I "$platform/android.jar" --min-sdk-version 35 --target-sdk-version 36 \
    --manifest crates/compute-backend/tests/native/AndroidManifest.xml
  (cd "$folder" && python3 -m zipfile -c lib.zip lib && python3 -c '
import zipfile
with zipfile.ZipFile("plain.apk", "a") as target, zipfile.ZipFile("lib.zip") as source:
    for name in source.namelist():
        if not name.endswith("/"):
            target.writestr(name, source.read(name))')
  "$tools/zipalign" -f 4 "$folder/plain.apk" "$folder/tests.apk"
  keytool -genkeypair -keystore "$folder/key" -storepass android -alias tests -dname CN=tests -keyalg EC >/dev/null 2>&1
  "$tools/apksigner" sign --ks "$folder/key" --ks-pass pass:android "$folder/tests.apk"
}

# Runs the tests that need an application of Android, and prints what it leaves. An application that ends early leaves no line for its test.
application() {
  local name=org.phototosolid.tests own=/data/data/org.phototosolid.tests/files
  # Android keeps an application whose update has another key, so the one of an earlier run goes first.
  adb uninstall $name >/dev/null 2>&1 || true
  adb install "$1" >/dev/null || return 1
  adb shell "am start -W -n $name/android.app.NativeActivity >/dev/null"
  until adb shell "[ -e $own/application.done ] || [ -z \"\$(pidof $name)\" ]"; do sleep 1; done
  adb shell "cat $own/application.out; [ -e $own/application.done ]" && ! adb shell "grep -q 'FAILED' $own/application.out"
}

missing() {
  echo "test native::$1 [$1] ... FAILED"
  echo "$2" >&2
  failed=1
}

cargo test --locked -p compute-backend --test native -- ${only[@]+"${only[@]}"} || failed=1

ios_simulator() {
  local program
  program=$(build aarch64-apple-ios-sim)
  if ! start_simulator; then
    missing ios-simulator "no iOS simulator is installed, or it did not start"
    return
  fi
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator SIMCTL_CHILD_PHOTO_TO_SOLID_FILES="$PWD" \
    SIMCTL_CHILD_PHOTO_TO_SOLID_WORKLOAD="$workload" SIMCTL_CHILD_PHOTO_TO_SOLID_ENVIRONMENT=macos-ci \
    xcrun simctl spawn "$simulator" "$program" ${only[@]+"${only[@]}"} || failed=1
}

# adb carries the two streams of a device apart, so a library's half-written message could cut a test's line in two: a program joins them on the device.
android_emulator() {
  local folder=/data/local/tmp/photo-to-solid program machine lacks litert examples
  if ! start_emulator; then
    missing android-emulator "$lacks"
    return
  fi
  litert=${CARGO_TARGET_DIR:-target}/litert/$machine
  if ! python3 scripts/build_litert.py "$litert" "$machine"; then
    missing android-emulator "LiteRT did not build"
    return
  fi
  program=$(build "$machine-linux-android")
  cargo build --locked -p compute-backend --example litert_plug_in --example android_host --target "$machine-linux-android"
  examples=${CARGO_TARGET_DIR:-target}/$machine-linux-android/debug/examples
  pack "$examples/libandroid_host.so" "$machine" "$litert/application"
  adb shell "rm -rf $folder && mkdir -p $folder/configs $folder/tests/fixtures $folder/tmp"
  adb push "$program" "$folder/native" >/dev/null
  adb push configs/limits.json configs/parity_tolerances.json "$folder/configs/" >/dev/null
  adb push tests/fixtures/compute "$folder/tests/fixtures/" >/dev/null
  adb push "$litert/liblitert.so" "$litert/litert_files.txt" "$examples/liblitert_plug_in.so" "$folder/" >/dev/null
  printf 'PHOTO_TO_SOLID_WORKLOAD=%s\nPHOTO_TO_SOLID_HOST=android-emulator\n' "$workload" >"$litert/application.env"
  if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then echo "PHOTO_TO_SOLID_ONLY=$PHOTO_TO_SOLID_ONLY" >>"$litert/application.env"; fi
  adb push "$litert/application.env" "$folder/" >/dev/null
  adb shell "cd $folder && TMPDIR=$folder/tmp PHOTO_TO_SOLID_FILES=$folder PHOTO_TO_SOLID_WORKLOAD=$workload PHOTO_TO_SOLID_HOST=android-emulator ./native ${only[*]-} 2>&1" || failed=1
  application "$litert/application/tests.apk" || failed=1
}

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
esac
exit "$failed"
