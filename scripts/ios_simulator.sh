# shellcheck shell=bash
# Sourced by the scripts that run a test program on the iOS Simulator.

# Boots this project's simulator, whose name it leaves in `simulator`, and shuts it down when the script ends. It fails where no runtime for the device is installed or the device does not start.
#
# The first boot of a new device loads the machine far more than a later one, so the device stays between runs, one for each runtime.
start_simulator() {
  local runtime device=com.apple.CoreSimulator.SimDeviceType.iPhone-17
  # The newest runtime may be one for a later device alone.
  runtime=$(xcrun simctl list runtimes available --json | python3 -c '
import json, sys
fit = [r for r in json.load(sys.stdin)["runtimes"] if any(d["identifier"] == sys.argv[1] for d in r["supportedDeviceTypes"])]
print(max(fit, key=lambda r: [int(part) for part in r["version"].split(".")])["identifier"] if fit else "")' "$device")
  if [ -z "$runtime" ]; then return 1; fi
  simulator="photo-to-solid-${runtime##*.}"
  if ! xcrun simctl list devices available | grep -F " $simulator (" >/dev/null; then
    xcrun simctl create "$simulator" "$device" "$runtime" >/dev/null
  fi
  trap 'xcrun simctl shutdown "$simulator" >/dev/null 2>&1 || true' EXIT
  xcrun simctl bootstatus "$simulator" -b >/dev/null
}
