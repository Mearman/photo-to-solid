#!/usr/bin/env bash
# The parity suite of T-010: scripts/parity.sh --target TARGET@ENVIRONMENT, or --aggregate
set -euo pipefail
exec python3 "$(dirname "$0")/parity.py" "$@"
