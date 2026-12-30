#!/usr/bin/env bash
# Builds the iOS shell for the simulator: scripts/build_ios_app.sh FOLDER [CARGO_FLAG...]
# The flags go to Cargo, so that `--no-default-features` leaves out the exact kernel.
set -euo pipefail
cd "$(dirname "$0")/.."
out=$1
shift
target=aarch64-apple-ios-sim
rustup target add "$target"
(cd apps/ios/bridge && CARGO_TARGET_DIR=../../../target/ios-bridge IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build --release --target "$target" "$@")
generated=apps/ios/bridge/generated
mkdir -p "$out/PhotoToSolid.app"
cp apps/ios/Info.plist "$out/PhotoToSolid.app/"
cat "$generated/SwiftBridgeCore.h" "$generated/ios-bridge/ios-bridge.h" >"$out/bridge.h"
xcrun --sdk iphonesimulator swiftc -parse-as-library -target arm64-apple-ios17.0-simulator -import-objc-header "$out/bridge.h" \
  "$generated/SwiftBridgeCore.swift" "$generated/ios-bridge/ios-bridge.swift" apps/ios/Sources/*.swift \
  -L "target/ios-bridge/$target/release" -lios_bridge -lc++ -framework Metal -framework MetalPerformanceShaders -o "$out/PhotoToSolid.app/program"
codesign --force --sign - "$out/PhotoToSolid.app"
