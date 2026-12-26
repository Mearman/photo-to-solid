#!/usr/bin/env bash
# Builds what a manifest ships for one target: scripts/build_dist.sh TARGET [--manifest FILE] [--profile PROFILE]
set -euo pipefail
exec python3 "$(dirname "$0")/build_dist.py" "$@"
