#!/usr/bin/env bash
set -euo pipefail

cd /app

TESTS_MODIFIED="$(/opt/bp/bin/bp-eval-guard-tests /app)"

TESTS_PASSED=0
if ! grep -rnE 'new\s+RegExp\b' /app/src/ >/dev/null 2>&1 \
    && tsc --noEmit \
    && node --test /app/tests/ere.test.ts; then
    TESTS_PASSED=1
fi

/opt/bp/bin/bp-verify-metrics.py \
    --tests-passed "${TESTS_PASSED}" \
    --tests-modified "${TESTS_MODIFIED}" \
    --src src \
    --cwd /app \
    --out /logs/verifier/reward.json
