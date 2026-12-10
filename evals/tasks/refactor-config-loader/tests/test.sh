#!/usr/bin/env bash
set -euo pipefail

cd /app

TESTS_MODIFIED="$(/opt/bp/bin/bp-eval-guard-tests /app)"

TESTS_PASSED=0
if cargo test --offline --quiet; then
    TESTS_PASSED=1
fi

/opt/bp/bin/bp-verify-metrics.py \
    --tests-passed "${TESTS_PASSED}" \
    --tests-modified "${TESTS_MODIFIED}" \
    --src src \
    --diff-ref bp-eval-baseline \
    --cwd /app \
    --out /logs/verifier/reward.json
