#!/usr/bin/env bash
# The suite `native` of T-005: the tests of ingestion on this machine and on the mobile host that the environment has.
set -euo pipefail
export NATIVE_PACKAGE=native-ingestion-tests NATIVE_TEST=ingestion NATIVE_SUITE=native
exec "$(dirname "$0")/native_stage_runtime.sh"
