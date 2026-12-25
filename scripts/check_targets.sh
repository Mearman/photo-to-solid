#!/usr/bin/env bash
# Checks that each named crate compiles as a library for every target of A-055: scripts/check_targets.sh CRATE...
set -euo pipefail
cd "$(dirname "$0")/.."

targets=(
  wasm32-unknown-unknown
  aarch64-apple-ios
  aarch64-linux-android
  x86_64-unknown-linux-gnu
  aarch64-unknown-linux-gnu
  x86_64-pc-windows-msvc
  aarch64-apple-darwin
)

if [ "$#" -eq 0 ]; then
  echo "usage: scripts/check_targets.sh CRATE..." >&2
  exit 2
fi

# The name of the test that covers several crates; one crate alone gives its own name.
case "$1" in
  core-contracts) name=core_crates ;;
  ingestion-calibration) name=ingestion_crates ;;
  *) name="${1//-/_}" ;;
esac

outcome=ok
for target in "${targets[@]}"; do
  for crate in "$@"; do
    if ! cargo check --quiet --lib -p "$crate" --target "$target"; then
      echo "  $name: $crate does not compile for $target"
      outcome=FAILED
    fi
  done
done
echo "test targets::$name ... $outcome"
[ "$outcome" = ok ]
