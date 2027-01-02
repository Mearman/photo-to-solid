#!/usr/bin/env bash
# The reference outputs of T-011 from upstream WebSfM, and with --check the suite `reference`.
#
# `scripts/measured_references.sh --write` runs the pinned upstream source in Chromium on the photos under tests/fixtures/measured/ and stores what it gives beside them, with the fingerprints of upstream's stages for scripts/check_recon_boundary.py. With --check it runs it again and compares the fresh outputs with the stored ones. The source comes by its commit, whose name is a digest of all of it. Playwright and its Chromium are those that scripts/setup_env.sh installs.
set -euo pipefail
cd "$(dirname "$0")/.."

commit=8318badec6620c9a6dfe1b800829871d4489b05a
stored=tests/fixtures/measured/small-scene
mode=${1:-}
if [ $# -ne 1 ] || { [ "$mode" != --check ] && [ "$mode" != --write ]; }; then
  sed -n '2,4s/^# \{0,1\}//p' "$0" >&2
  exit 2
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() {
  if [ "$mode" = --check ]; then echo "test reference::from_upstream ... FAILED"; fi
  echo "$1" >&2
  exit 1
}

git init -q "$work/upstream"
git -C "$work/upstream" fetch -q --depth 1 "${PHOTO_TO_SOLID_WEBSFM:-https://github.com/fdahle/websfm}" "$commit" || fail "the upstream source cannot be fetched"
git -C "$work/upstream" -c advice.detachedHead=false switch -q --detach FETCH_HEAD
(cd "$work/upstream" && npm ci --ignore-scripts --no-audit --no-fund >"$work/npm.log" 2>&1) || fail "$(tail -n 5 "$work/npm.log")"

mkdir "$work/fresh"
node tests/fixtures/measured/upstream.mjs "$work/upstream" "$commit" "$stored/photos" "$work/fresh" || fail "upstream did not finish"
if [ "$mode" = --write ]; then
  cp "$work/fresh/"* "$stored/"
  python3 scripts/check_recon_boundary.py --upstream "$work/upstream" --write
  exit 0
fi
cargo run --locked -q -p recon-testkit --example compare_references -- "$stored" "$work/fresh" || fail "a fresh run of upstream differs from the stored one"
python3 scripts/check_recon_boundary.py --upstream "$work/upstream" || fail "the stored fingerprints of upstream's stages are not those of its source"
echo "test reference::from_upstream ... ok"
