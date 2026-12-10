#!/usr/bin/env bash
set -euo pipefail

bash /tests/verify_step.sh HEAD /app/tests/v2.test.ts /app/tests/v1.test.ts
