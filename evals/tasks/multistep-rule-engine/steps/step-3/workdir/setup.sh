#!/usr/bin/env bash
set -euo pipefail

git add -A -- ':!setup.sh'
git commit -q --allow-empty -m "Checkpoint after step-2 (v3 tests added)"
git tag -f bp-eval-baseline >/dev/null
