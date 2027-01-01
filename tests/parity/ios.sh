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
  cp -R dist/ios/photo-to-solid/licences.json dist/ios/photo-to-solid/weights "$work/PhotoToSolid.app/"
  scripts/native_occt.sh --build ios-simulator "$work/kernel"
  mkdir "$work/PhotoToSolid.app/Frameworks"
  cp "$work"/kernel/*.dylib "$work/PhotoToSolid.app/Frameworks/"
  codesign --force --sign - "$work"/PhotoToSolid.app/Frameworks/*.dylib "$work/PhotoToSolid.app"
  if node -e 'process.exit(require("./tests/parity/jobs.cjs").faulted(process.argv.slice(1)) ? 0 : 1)' "$@"; then
    # The test build differs only in its program.
    python3 scripts/build_ios.py simulator "$work/faulty" --features fault-injection
    cp -R "$work/PhotoToSolid.app/" "$work/Faulty.app"
    cp "$work/faulty/PhotoToSolid.app/program" "$work/Faulty.app/program"
    codesign --force --sign - "$work/Faulty.app"
  fi
  xcrun --sdk iphonesimulator clang -target "$(uname -m)-apple-ios17.0-simulator" -dynamiclib -framework Network -Wall -Wextra -Werror -o "$work/network.dylib" tests/parity/network.c
  codesign --force --sign - "$work/network.dylib"
  # shellcheck source=scripts/ios_simulator.sh
  source scripts/ios_simulator.sh
  start_simulator || { echo "no iOS simulator is installed, or it did not start"; exit 1; }
  # It takes the place of the one that start_simulator sets.
  trap cleanup EXIT
  # Appium would build its agent within the request for the first session, which hides why a build fails and outlasts the request.
  xcodebuild build-for-testing -quiet -project "$APPIUM_HOME/node_modules/appium-xcuitest-driver/node_modules/appium-webdriveragent/WebDriverAgent.xcodeproj" \
    -scheme WebDriverAgentRunner -derivedDataPath "$work/agent" -destination "platform=iOS Simulator,name=$simulator" \
    COMPILER_INDEX_STORE_ENABLE=NO GCC_TREAT_WARNINGS_AS_ERRORS=NO
  appium --port 4723 --log-level error &
  appium=$!
} >&2
# The simulator's name, which start_simulator sets.
node tests/parity/ios.cjs "$simulator" "$work/PhotoToSolid.app" "$work/Faulty.app" "$work/agent" "$work/network.dylib" "$@"
