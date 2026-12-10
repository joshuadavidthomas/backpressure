#!/usr/bin/env bash
set -euo pipefail

git add -A -- ':!setup.sh'
git commit -q --allow-empty -m "Checkpoint after step-1 (v2 tests added)"
git tag -f bp-eval-baseline >/dev/null
