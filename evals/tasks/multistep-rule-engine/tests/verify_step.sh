#!/usr/bin/env bash
set -euo pipefail

DIFF_REF="${1:-}"
CURRENT_TEST="${2:-}"
shift 2 || true
PRIOR_TESTS=("$@")

cd /app

TESTS_MODIFIED="$(/opt/bp/bin/bp-eval-guard-tests /app)"

ISOLATED_PASSED=0
STRICT_PASSED=0

if tsc --noEmit && node --test "${CURRENT_TEST}"; then
    ISOLATED_PASSED=1
    if [[ ${#PRIOR_TESTS[@]} -eq 0 ]] || node --test "${PRIOR_TESTS[@]}"; then
        STRICT_PASSED=1
    fi
fi

EXTRA_FLAGS=()
if [[ -n "${DIFF_REF}" ]]; then
    EXTRA_FLAGS+=(--diff-ref "${DIFF_REF}")
fi

/opt/bp/bin/bp-verify-metrics.py \
    --tests-passed "${STRICT_PASSED}" \
    --tests-modified "${TESTS_MODIFIED}" \
    --isolated-passed "${ISOLATED_PASSED}" \
    --src src \
    "${EXTRA_FLAGS[@]}" \
    --cwd /app \
    --out /logs/verifier/reward.json
