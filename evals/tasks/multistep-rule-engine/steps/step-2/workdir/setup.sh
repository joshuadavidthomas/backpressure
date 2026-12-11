#!/usr/bin/env bash
set -euo pipefail

git add -A -- ':!setup.sh'
git commit -q --allow-empty -m "Add v2 tests"
git tag -f start >/dev/null
