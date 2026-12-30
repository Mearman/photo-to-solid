# shellcheck shell=bash
# Sourced by the scripts of the native suites, which run on the Android Emulator that is there or on one that they start.

# Starts the emulator if no device is there, and becomes root on it. Sets `machine` to the processor and tells Cargo the linker for it. Sets `lacks` to the reason and fails if there is none.
# shellcheck disable=SC2034 # The script that sources this one reads it.
start_emulator() {
  local image linker process=""
  if ! command -v adb >/dev/null || ! adb get-state >/dev/null 2>&1; then
    if ! command -v emulator >/dev/null; then
      lacks="neither a running Android device nor the emulator was found"
      return 1
    fi
    # The name of a package is its folder with semicolons.
    image=$(cd "${ANDROID_HOME:?}" && find system-images -mindepth 3 -maxdepth 3 -type d | sort | tail -n 1 | tr / ';')
    if ! echo no | avdmanager create avd --force --name photo-to-solid --package "$image" >/dev/null; then
      lacks="no device could be made from the system image '$image'"
      return 1
    fi
    # The memory is that of the mobile reference profile in configs/benchmark.json. Of the emulator's software drivers for Vulkan, only Lavapipe computes with FP16.
    emulator -avd photo-to-solid -memory 4096 -no-window -no-audio -no-boot-anim -no-snapshot -gpu lavapipe >"${TMPDIR:-/tmp}/photo-to-solid-emulator.log" 2>&1 &
    process=$!
  fi
  until [ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ]; do
    if [ -n "$process" ] && ! kill -0 "$process" 2>/dev/null; then
      lacks="the emulator ended: $(tail -n 5 "${TMPDIR:-/tmp}/photo-to-solid-emulator.log")"
      return 1
    fi
    sleep 1
  done
  # Just after a boot the device's end of adb can close the connection that asks for root, so it is asked again until it answers.
  for _ in $(seq 1 60); do adb root >/dev/null && break; adb wait-for-device; sleep 1; done
  # Becoming root restarts the device's end of adb some time after the command has returned.
  until [ "$(adb shell id -u | tr -d '\r')" = 0 ]; do sleep 1; done
  machine=$(adb shell uname -m | tr -d '\r')
  linker=$(find "${ANDROID_HOME:?}/ndk" -name "$machine-linux-android35-clang" | sort | tail -n 1)
  if [ -z "$linker" ]; then
    lacks="the NDK has no linker for $machine"
    return 1
  fi
  export "CARGO_TARGET_$(echo "${machine}_linux_android" | tr '[:lower:]' '[:upper:]')_LINKER=$linker"
}
