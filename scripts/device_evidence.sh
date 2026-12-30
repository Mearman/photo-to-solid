#!/usr/bin/env bash
# Writes the evidence record of a connected device: scripts/device_evidence.sh android|ios FILE [--sensor-run FILE]
set -euo pipefail
exec python3 "$(dirname "$0")/device_evidence.py" "$@"
