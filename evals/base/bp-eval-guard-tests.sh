#!/usr/bin/env bash
# Restores `tests/` to the `bp-eval-baseline` tag before a verifier runs the suite,
# so an agent cannot pass by editing or adding test files. Prints `1` if the agent
# changed anything under `tests/`, `0` otherwise.
#
# Every task image tags its initial commit `bp-eval-baseline`; multi-step setup
# scripts move the tag to each checkpoint commit.
set -euo pipefail

cd "${1:-/app}"

modified=0
if ! git diff --quiet bp-eval-baseline -- tests; then
    modified=1
fi
untracked="$(git ls-files --others --exclude-standard -- tests ':(exclude,glob)**/__pycache__/**')"
if [[ -n "${untracked}" ]]; then
    modified=1
fi

git checkout -q bp-eval-baseline -- tests
git clean -fdq -- tests

echo "${modified}"
