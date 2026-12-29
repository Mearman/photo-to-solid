#!/usr/bin/env bash
# The suite `runtime` of T-004: the native test program on this machine and on the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. Without an environment only this machine is tested. A mobile host that the environment has and this script cannot reach fails the suite.
#
# shellcheck disable=SC2329 # `application` calls the functions of a host by their names.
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

# Prints the path of the example that Cargo builds for a target. Cargo does not promise where its examples lie beside its tests.
build_example() {
  cargo build --locked --message-format json -p stage-runtime --example "$1" --target "$2" |
    sed -n 's/.*"filenames":\["\([^"]*\)".*/\1/p' | tail -n 1
}

missing() {
  echo "test runtime::$1 [$1] ... FAILED"
  echo "$2" >&2
  failed=1
}

# The application may end without a word of its test.
lost() {
  echo "test host::suspended_time [$1] ... FAILED"
  failed=1
}

# Runs the one test that needs an application of the mobile host, unless only another test is asked for: `$1_open` installs and opens the application, `$1_there` runs a command in its folder, `$1_cover` opens another application over it, and `$1_uncover` shows it again. The test asks for the last two with the file `hide`, which holds a number of seconds.
application() {
  local seconds began
  if [ "${PHOTO_TO_SOLID_ONLY:-host::suspended_time}" != host::suspended_time ]; then return; fi
  "$1_open" || return 1
  began=$SECONDS
  until "$1_there" "test -e done" 2>/dev/null; do
    # Hidden and shown for each limit, the test lasts below two minutes, and it waits three for a notice that does not come.
    if [ $((SECONDS - began)) -gt 600 ]; then
      "$1_there" "cat output" || true
      echo "the application did not end its test" >&2
      return 1
    fi
    if seconds=$("$1_there" "cat hide && rm hide" 2>/dev/null); then
      "$1_cover"
      sleep "$seconds"
      "$1_uncover"
    fi
    sleep 0.2
  done
  "$1_there" "cat output"
  [ "$("$1_there" "cat done")" = 0 ]
}

# `cargo test` stops at the first package that fails, so the packages are tested in one call that goes on.
cargo test --locked --no-fail-fast -p stage-runtime -p store-native -- ${only[@]+"${only[@]}"} || failed=1

ios_open() {
  local bundle=target/runtime.app example
  example=$(build_example runtime_ios aarch64-apple-ios-sim) || return 1
  rm -rf "$bundle" && mkdir -p "$bundle"
  cp crates/stage-runtime/tests/runtime/Info.plist "$bundle/" || return 1
  cp "$example" "$bundle/runtime_ios" || return 1
  # The signature of the linker does not cover a bundle.
  codesign --force --sign - "$bundle" || return 1
  # An update would keep the files of an earlier run, and with them its verdict.
  xcrun simctl uninstall "$simulator" "$application" >/dev/null 2>&1 || true
  xcrun simctl install "$simulator" "$bundle" || return 1
  # The first start of an application takes much longer than a later one, and the test bounds the time until it is hidden.
  ios_cover || return 1
  ios_uncover || return 1
  own=$(xcrun simctl get_app_container "$simulator" "$application" data)/tmp
}
ios_there() { (cd "$own" && sh -c "$1"); }
ios_cover() { xcrun simctl launch "$simulator" com.apple.Preferences >/dev/null; }
ios_uncover() {
  SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator SIMCTL_CHILD_PHOTO_TO_SOLID_FILES="$PWD" SIMCTL_CHILD_PHOTO_TO_SOLID_PROGRAM="$program" \
    xcrun simctl launch "$simulator" "$application" >/dev/null
}

ios_simulator() {
  local simulator=photo-to-solid-t004 application=org.phototosolid.runtime own program
  local runtime device=com.apple.CoreSimulator.SimDeviceType.iPhone-17
  # The newest runtime may be one for a later device alone.
  runtime=$(xcrun simctl list runtimes available --json | python3 -c '
import json, sys
fit = [r for r in json.load(sys.stdin)["runtimes"] if any(d["identifier"] == sys.argv[1] for d in r["supportedDeviceTypes"])]
print(max(fit, key=lambda r: [int(part) for part in r["version"].split(".")])["identifier"] if fit else "")' "$device")
  if [ -z "$runtime" ]; then
    missing ios-simulator "no iOS simulator runtime for $device is installed"
    return
  fi
  program=$(build aarch64-apple-ios-sim)
  xcrun simctl delete "$simulator" >/dev/null 2>&1 || true
  xcrun simctl create "$simulator" "$device" "$runtime" >/dev/null
  xcrun simctl bootstatus "$simulator" -b >/dev/null
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator SIMCTL_CHILD_PHOTO_TO_SOLID_FILES="$PWD" \
    xcrun simctl spawn "$simulator" "$program" ${only[@]+"${only[@]}"} || failed=1
  application ios || lost ios-simulator
  xcrun simctl delete "$simulator" >/dev/null
}

android_open() {
  local place=target/runtime-application abi=$machine example tools platform
  if [ "$machine" = aarch64 ]; then abi=arm64-v8a; fi
  example=$(build_example runtime_android "$machine-linux-android") || return 1
  tools=$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 | sort | tail -n 1)
  platform=$(find "$ANDROID_HOME/platforms" -mindepth 1 -maxdepth 1 | sort | tail -n 1)
  rm -rf "$place" && mkdir -p "$place/lib/$abi"
  cp "$example" "$place/lib/$abi/libruntime_android.so" || return 1
  # The system unpacks only files whose names are those of libraries.
  cp "$program" "$place/lib/$abi/libruntime.so" || return 1
  "$tools/aapt2" link -o "$place/plain.apk" -I "$platform/android.jar" --min-sdk-version 35 --target-sdk-version 36 \
    --manifest crates/stage-runtime/tests/runtime/AndroidManifest.xml || return 1
  python3 - "$place" <<'PYTHON' || return 1
import pathlib
import sys
import zipfile

place = pathlib.Path(sys.argv[1])
with zipfile.ZipFile(place / "plain.apk", "a", zipfile.ZIP_DEFLATED) as package:
    for library in place.glob("lib/*/*"):
        package.write(library, library.relative_to(place).as_posix())
PYTHON
  "$tools/zipalign" -f 4 "$place/plain.apk" "$place/tests.apk" || return 1
  keytool -genkeypair -keystore "$place/key" -storepass android -alias tests -dname CN=tests -keyalg EC >/dev/null 2>&1 || return 1
  "$tools/apksigner" sign --ks "$place/key" --ks-pass pass:android "$place/tests.apk" || return 1
  printf 'PHOTO_TO_SOLID_FILES=%s\nPHOTO_TO_SOLID_HOST=android-emulator\n' "$folder" >"$place/application.env"
  adb push "$place/application.env" "$folder/" >/dev/null
  # Android keeps an application whose update has another key, so the one of an earlier run goes first.
  adb uninstall "$application" >/dev/null 2>&1 || true
  adb install "$place/tests.apk" >/dev/null || return 1
  # The screen goes dark after a while, and the system shows no application then.
  adb shell "svc power stayon true; input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard"
  # The first start of an application takes much longer than a later one, and the test bounds the time until it is hidden.
  android_cover
  android_uncover
}
android_there() { adb shell "cd $own && $1"; }
android_cover() { adb shell "am start -W -a android.settings.SETTINGS" >/dev/null; }
android_uncover() { adb shell "am start -W -n $application/android.app.NativeActivity" >/dev/null; }

# adb carries the two streams of a device apart, so a library's half-written message could cut a test's line in two: a program joins them on the device.
android_emulator() {
  local folder=/data/local/tmp/photo-to-solid program linker machine image
  local application=org.phototosolid.runtime own=/data/data/org.phototosolid.runtime/files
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
  # Just after a boot the device's end of adb can close the connection that asks for root, so it is asked again until it answers.
  for _ in $(seq 1 60); do adb root >/dev/null && break; adb wait-for-device; sleep 1; done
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
  application android || lost android-emulator
}

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
esac
exit "$failed"
