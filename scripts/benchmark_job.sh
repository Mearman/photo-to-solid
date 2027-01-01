#!/usr/bin/env bash
# The benchmark job: scripts/benchmark_job.sh CONFIGURATION [--environment NAME]
set -euo pipefail
exec python3 "$(dirname "$0")/benchmark_job.py" "$@"
