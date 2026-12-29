#!/usr/bin/env bash
# The suite `fetch` of T-008: downloads weights with this system's own client from a mock registry over HTTPS, on this machine and on the mobile host that the environment has.
#
# scripts/verify_task.py names the environment in PHOTO_TO_SOLID_ENVIRONMENT and, for a run under a fault, the only test in PHOTO_TO_SOLID_ONLY. A system for which crates/fetch-native has no client fails the suite.
set -euo pipefail
cd "$(dirname "$0")/.."

only=()
if [ -n "${PHOTO_TO_SOLID_ONLY:-}" ]; then only=(--exact "$PHOTO_TO_SOLID_ONLY"); fi
for tool in node openssl cargo; do
  command -v "$tool" >/dev/null || { echo "$tool is not installed" >&2; exit 1; }
done
work=$(mktemp -d)
registry=
finish() {
  if [ -n "$registry" ]; then kill "$registry" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap finish EXIT

# One certificate that the client is told to trust, and one that nobody vouches for.
for name in own other; do
  # Git Bash would take the subject, which begins with a slash, for a path, and rewrite it.
  MSYS2_ARG_CONV_EXCL=/CN= openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost" \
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
address() { node -e 'process.stdout.write(JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"))[process.argv[2]])' "$work/addresses" "$1"; }

failed=0
program=$(cargo test --no-run --locked --message-format json-render-diagnostics -p fetch-native --test fetch | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1)
HOME=$work/home TMPDIR=$work/temporary XDG_CACHE_HOME=$work/cache \
  PHOTO_TO_SOLID_FOLDERS="$work/home:$work/temporary:$work/cache" PHOTO_TO_SOLID_AUTHORITIES=$work/own.pem \
  PHOTO_TO_SOLID_REGISTRY=$(address registry) PHOTO_TO_SOLID_UNTRUSTED=$(address untrusted) PHOTO_TO_SOLID_REFUSED=$(address refused) \
  "$program" ${only[@]+"${only[@]}"} || failed=1

# crates/fetch-native has no client for Android and iOS yet, so their hosts fail by name and not by silence.
missing() {
  for name in rejected_downloads media_types slow_link selected_form manual_retry_only queue_survives; do
    if [ -z "${PHOTO_TO_SOLID_ONLY:-}" ] || [ "$PHOTO_TO_SOLID_ONLY" = "fetch::$name" ]; then echo "test fetch::$name [$1] ... FAILED"; fi
  done
  echo "crates/fetch-native has no secure client for $1" >&2
  failed=1
}
case "${PHOTO_TO_SOLID_ENVIRONMENT:-}" in
  linux-ci) missing android-emulator ;;
  macos-ci) missing ios-simulator ;;
esac
exit "$failed"
