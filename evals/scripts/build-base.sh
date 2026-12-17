#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
IMAGE_TAG="${BP_EVAL_BASE_IMAGE:-bp-eval-base:local}"

echo "Building ${IMAGE_TAG} from ${REPO_ROOT}..."
docker build \
    -f "${REPO_ROOT}/evals/base/Dockerfile" \
    -t "${IMAGE_TAG}" \
    "${REPO_ROOT}"

echo "Built ${IMAGE_TAG}"
