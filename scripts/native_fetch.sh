#!/usr/bin/env bash
# The suite `fetch` of T-008: downloads weights with this system's own client from a mock registry over HTTPS, on this machine and on the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. A system for which crates/fetch-native has no client fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/ios_simulator.sh
. scripts/ios_simulator.sh
# shellcheck source=scripts/android_emulator.sh
. scripts/android_emulator.sh

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
for tool in node openssl cargo; do
  command -v "$tool" >/dev/null || { echo "$tool is not installed" >&2; exit 1; }
done
work=$(mktemp -d)
registry=
trusted=
finish() {
  if [ -n "$trusted" ]; then certutil -delstore Root "$trusted" >/dev/null 2>&1 || true; fi
  if [ -n "$registry" ]; then kill "$registry" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap finish EXIT

# One certificate that the client is told to trust, and one that nobody vouches for.
for name in own other; do
  # Git Bash would take the subject, which begins with a slash, for a path, and rewrite it.
  MSYS2_ARG_CONV_EXCL=/CN= openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" -addext "extendedKeyUsage=serverAuth" \
    -keyout "$work/$name.key" -out "$work/$name.pem" 2>"$work/openssl.log" || { cat "$work/openssl.log" >&2; exit 1; }
done
# What the client could leave behind lies in folders of its own.
mkdir -p "$work/home" "$work/temporary" "$work/cache"
node tests/browser/registry.mjs "$work" >"$work/addresses" &
registry=$!
for _ in $(seq 1 100); do
  if [ -s "$work/addresses" ]; then break; fi
  sleep 0.1
done
# The registry listens on 127.0.0.1 alone, and a client that tries ::1 first for the name loses seconds on Windows.
address() { node -e 'process.stdout.write(JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"))[process.argv[2]].replace("//localhost", "//127.0.0.1"))' "$work/addresses" "$1"; }

# Windows keeps the certificates that it trusts to itself, so the one that was made goes into the store of a hosted runner for as long as the suite runs. A developer's machine is left alone, and the suite fails there.
if [ "${PHOTO_TO_SOLID_ENVIRONMENT:-}" = windows-ci ]; then
  certutil -addstore -f Root "$(cygpath -w "$work/own.pem")" >/dev/null
  trusted=$(openssl x509 -in "$work/own.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')
fi

failed=0
# Prints the path of the test program that Cargo builds, for a target where one is named.
build() {
  cargo test --no-run --locked --message-format json-render-diagnostics -p fetch-native --test fetch "$@" |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
}
program=$(build)
HOME=$work/home TMPDIR=$work/temporary XDG_CACHE_HOME=$work/cache \
  PHOTO_TO_SOLID_FOLDERS="$work/home:$work/temporary:$work/cache" PHOTO_TO_SOLID_AUTHORITIES=$work/own.pem \
  PHOTO_TO_SOLID_REGISTRY=$(address registry) PHOTO_TO_SOLID_UNTRUSTED=$(address untrusted) PHOTO_TO_SOLID_REFUSED=$(address refused) \
  "$program" ${only[@]+"${only[@]}"} || failed=1

# A mobile host that the environment has and this script cannot reach fails each test by name.
missing() {
  for name in rejected_downloads media_types slow_link selected_form manual_retry_only queue_survives; do
    if [ -z "${PHOTO_TO_SOLID_ONLY:-}" ] || [ "$PHOTO_TO_SOLID_ONLY" = "fetch::$name" ]; then echo "test fetch::$name [$1] ... FAILED"; fi
  done
  echo "$2" >&2
  failed=1
}

ios_simulator() {
  local program
  program=$(build --target aarch64-apple-ios-sim)
  if ! start_simulator; then
    missing ios-simulator "no iOS simulator is installed, or it did not start"
    return
  fi
  # The system's client takes no certificates of its own, so the simulator is told to trust the one that was made.
  xcrun simctl keychain "$simulator" add-root-cert "$work/own.pem"
  # A program that simctl starts sees the variables whose names begin with SIMCTL_CHILD_.
  SIMCTL_CHILD_HOME=$work/home SIMCTL_CHILD_CFFIXED_USER_HOME=$work/home SIMCTL_CHILD_TMPDIR=$work/temporary \
    SIMCTL_CHILD_PHOTO_TO_SOLID_HOST=ios-simulator SIMCTL_CHILD_PHOTO_TO_SOLID_ONLY="${PHOTO_TO_SOLID_ONLY:-}" \
    SIMCTL_CHILD_PHOTO_TO_SOLID_FOLDERS="$work/home:$work/temporary:$work/cache" SIMCTL_CHILD_PHOTO_TO_SOLID_AUTHORITIES=$work/own.pem \
    SIMCTL_CHILD_PHOTO_TO_SOLID_REGISTRY=$(address registry) SIMCTL_CHILD_PHOTO_TO_SOLID_UNTRUSTED=$(address untrusted) \
    SIMCTL_CHILD_PHOTO_TO_SOLID_REFUSED=$(address refused) \
    xcrun simctl spawn "$simulator" "$program" ${only[@]+"${only[@]}"} || failed=1
}

android_emulator() {
  local folder=/data/local/tmp/photo-to-solid-fetch own=/data/data/org.phototosolid.tests machine lacks packed name
  if ! start_emulator; then
    missing android-emulator "$lacks"
    return
  fi
  cargo build --locked -p fetch-native --example android_host --target "$machine-linux-android"
  packed=${CARGO_TARGET_DIR:-target}/fetch-application
  rm -rf "$packed.resources" && cp -R crates/fetch-native/tests/android/res "$packed.resources"
  mkdir "$packed.resources/raw" && cp "$work/own.pem" "$packed.resources/raw/own.pem"
  pack "${CARGO_TARGET_DIR:-target}/$machine-linux-android/debug/examples/libandroid_host.so" "$machine" "$packed" \
    crates/fetch-native/tests/android/AndroidManifest.xml "$packed.resources"
  # The registry stays on this machine, and the device reaches it at the same addresses.
  for name in registry untrusted; do
    local port
    port=$(address $name | sed -E 's|.*:([0-9]+).*|\1|')
    adb reverse "tcp:$port" "tcp:$port" >/dev/null
  done
  {
    echo "PHOTO_TO_SOLID_HOST=android-emulator"
    echo "PHOTO_TO_SOLID_FOLDERS=$own"
    echo "PHOTO_TO_SOLID_AUTHORITIES=$own/none"
    echo "PHOTO_TO_SOLID_REGISTRY=$(address registry)"
    echo "PHOTO_TO_SOLID_UNTRUSTED=$(address untrusted)"
    echo "PHOTO_TO_SOLID_REFUSED=$(address refused)"
    if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then echo "PHOTO_TO_SOLID_ONLY=$PHOTO_TO_SOLID_ONLY"; fi
  } >"$packed/application.env"
  adb shell "rm -rf $folder && mkdir -p $folder"
  adb push "$packed/application.env" "$folder/" >/dev/null
  application "$packed/tests.apk" || failed=1
}

case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) android_emulator ;;
  macos-ci) ios_simulator ;;
esac
exit "$failed"
