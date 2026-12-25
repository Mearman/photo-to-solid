#!/usr/bin/env bash
# Runs every purity rule: scripts/check_purity.sh [--self-test] CRATE...
set -euo pipefail
exec python3 "$(dirname "$0")/check_purity.py" "$@"
