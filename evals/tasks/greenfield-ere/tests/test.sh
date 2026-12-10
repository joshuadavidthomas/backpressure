#!/usr/bin/env bash
set -euo pipefail

cd /app

TESTS_PASSED=0
if ! grep -rnE 'new\s+RegExp\b' /app/src/ >/dev/null 2>&1 \
    && tsc --noEmit \
    && node --test /app/tests/ere.test.ts; then
    TESTS_PASSED=1
fi

python3 /opt/bp/bin/bp-verify-metrics.py \
    --tests-passed "${TESTS_PASSED}" \
    --src src \
    --cwd /app \
    --out /logs/verifier/reward.json
