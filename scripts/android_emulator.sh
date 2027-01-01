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

# Packs a library as the application of a manifest, with the resources of the folder where one is named, signed with a key that is made for it.
pack() {
  local library=$1 machine=$2 folder=$3 manifest=$4 resources=${5:-} abi=$2 tools platform compiled=()
  if [ "$machine" = aarch64 ]; then abi=arm64-v8a; fi
  tools=$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 | sort | tail -n 1)
  platform=$(find "$ANDROID_HOME/platforms" -mindepth 1 -maxdepth 1 | sort | tail -n 1)
  rm -rf "$folder" && mkdir -p "$folder/lib/$abi"
  cp "$library" "$folder/lib/$abi/libandroid_host.so"
  if [ -n "$resources" ]; then
    "$tools/aapt2" compile --dir "$resources" -o "$folder/resources.zip"
    compiled=("$folder/resources.zip")
  fi
  "$tools/aapt2" link -o "$folder/plain.apk" -I "$platform/android.jar" --min-sdk-version 35 --target-sdk-version 36 \
    --manifest "$manifest" ${compiled[@]+"${compiled[@]}"}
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
