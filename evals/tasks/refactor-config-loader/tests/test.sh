#!/usr/bin/env bash
set -euo pipefail

cd /app

TESTS_PASSED=0
if cargo test --offline --quiet; then
    TESTS_PASSED=1
fi

python3 /opt/bp/bin/bp-verify-metrics.py \
    --tests-passed "${TESTS_PASSED}" \
    --src src \
    --diff-ref HEAD \
    --cwd /app \
    --out /logs/verifier/reward.json
