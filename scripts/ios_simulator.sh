# shellcheck shell=bash
# Sourced by the scripts that run a test program on the iOS Simulator.

# Boots this project's simulator, whose name it leaves in `simulator`, and shuts it down when the script ends. It fails where no runtime is installed or the device does not start.
#
# The first boot of a new device loads the machine far more than a later one, so the device stays between runs, one for each runtime.
start_simulator() {
  local runtime
  runtime=$(xcrun simctl list runtimes available | sed -n 's/^iOS .* - \(com\.apple\.[^ ]*\).*/\1/p' | tail -n 1)
  if [ -z "$runtime" ]; then return 1; fi
  simulator="photo-to-solid-${runtime##*.}"
  if ! xcrun simctl list devices available | grep -F " $simulator (" >/dev/null; then
    xcrun simctl create "$simulator" com.apple.CoreSimulator.SimDeviceType.iPhone-17 "$runtime" >/dev/null
  fi
  trap 'xcrun simctl shutdown "$simulator" >/dev/null 2>&1 || true' EXIT
  xcrun simctl bootstatus "$simulator" -b >/dev/null
}
