#!/usr/bin/env bash
set -euo pipefail

DIFF_REF="${1:-}"
shift || true

cd /app

TESTS_PASSED=0
if tsc --noEmit && node --test "$@"; then
    TESTS_PASSED=1
fi

EXTRA_FLAGS=()
if [[ -n "${DIFF_REF}" ]]; then
    EXTRA_FLAGS+=(--diff-ref "${DIFF_REF}")
fi

python3 /opt/bp/bin/bp-verify-metrics.py \
    --tests-passed "${TESTS_PASSED}" \
    --src src \
    "${EXTRA_FLAGS[@]}" \
    --cwd /app \
    --out /logs/verifier/reward.json
