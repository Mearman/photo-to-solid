#!/usr/bin/env bash
# Publishes a built bundle, or refuses to: scripts/publish.sh DISTRIBUTION [--dry-run]
set -euo pipefail
exec python3 "$(dirname "$0")/publish.py" "$@"
