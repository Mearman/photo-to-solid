#!/usr/bin/env bash
# The parity driver of the iOS application: tests/parity/ios.sh FIXTURE... builds the application for the simulator with the exact kernel in its place, and works its screen through tests/parity/ios.cjs, which prints what scripts/parity.py reads.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
appium=""
cleanup() {
  if [ -n "$appium" ]; then kill "$appium" 2>/dev/null || true; fi
  xcrun simctl shutdown "${simulator:-none}" >/dev/null 2>&1 || true
  rm -rf "$work"
}
{
  python3 scripts/build_ios.py simulator "$work"
  # The list of licences is that of the bundle that ships, whose linker's map names what went into it.
  python3 scripts/build_dist.py ios
  cp dist/ios/photo-to-solid/licences.json "$work/PhotoToSolid.app/"
  scripts/native_occt.sh --build ios-simulator "$work/kernel"
  mkdir "$work/PhotoToSolid.app/Frameworks"
  cp "$work"/kernel/*.dylib "$work/PhotoToSolid.app/Frameworks/"
  codesign --force --sign - "$work"/PhotoToSolid.app/Frameworks/*.dylib "$work/PhotoToSolid.app"
  # shellcheck source=scripts/ios_simulator.sh
  source scripts/ios_simulator.sh
  start_simulator || { echo "no iOS simulator is installed, or it did not start"; exit 1; }
  # It takes the place of the one that start_simulator sets.
  trap cleanup EXIT
  xcrun simctl addmedia "$simulator" tests/fixtures/marker/marker.png
  appium --port 4723 --log-level error &
  appium=$!
} >&2
# The simulator's name, which start_simulator sets.
node tests/parity/ios.cjs "$simulator" "$work/PhotoToSolid.app" "$@"
