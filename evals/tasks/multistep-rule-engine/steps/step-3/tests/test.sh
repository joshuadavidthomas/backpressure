#!/usr/bin/env bash
set -euo pipefail

bash /tests/verify_step.sh bp-eval-baseline /app/tests/v3.test.ts /app/tests/v1.test.ts /app/tests/v2.test.ts
