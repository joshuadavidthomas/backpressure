#!/usr/bin/env bash
set -euo pipefail

bash /tests/verify_step.sh start /app/tests/v3.test.ts /app/tests/v1.test.ts /app/tests/v2.test.ts
