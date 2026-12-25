#!/usr/bin/env bash
# Installs or checks what an environment needs: scripts/setup_env.sh [--check] ENVIRONMENT
set -euo pipefail
# A plain Windows machine has `python` but no `python3`.
python=$(command -v python3 || command -v python)
exec "$python" "$(dirname "$0")/setup_env.py" "$@"
