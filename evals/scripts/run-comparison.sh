#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${REPO_ROOT}"

AGENT="${AGENT:-codex}"
MODEL="${MODEL:-openai/gpt-6.1-sol}"
SAMPLES="${SAMPLES:-3}"
CONCURRENCY="${CONCURRENCY:-4}"
RUN_ID="${RUN_ID:-$(date -u +%Y%m%dT%H%M%SZ)}"
JOBS_DIR="${JOBS_DIR:-evals/results/${RUN_ID}}"
ARMS="${ARMS:-control prose-skill bp-skill}"
EXTRA_ARGS=()

usage() {
    cat <<'EOF'
Run the 3-arm backpressure Harbor evaluation (control vs. prose-skill vs. bp-skill).

Usage:
  ./evals/scripts/run-comparison.sh [options] [-- extra harbor run flags...]

Options:
  -a, --agent <name>         Harbor agent (default: codex)
  -m, --model <model>        Model identifier (default: openai/gpt-6.1-sol)
  -k, --samples <n>          Trials per task per arm (default: 3)
  -n, --concurrency <n>      Concurrent trials (default: 4)
  -o, --jobs-dir <dir>       Output directory (default: evals/results/<timestamp>)
      --arms "<list>"        Space-separated arms (default: "control prose-skill bp-skill")
  -h, --help                 Show this help
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        -a|--agent)
            AGENT="$2"
            shift 2
            ;;
        -m|--model)
            MODEL="$2"
            shift 2
            ;;
        -k|--samples)
            SAMPLES="$2"
            shift 2
            ;;
        -n|--concurrency)
            CONCURRENCY="$2"
            shift 2
            ;;
        -o|--jobs-dir)
            JOBS_DIR="$2"
            shift 2
            ;;
        --arms)
            ARMS="$2"
            shift 2
            ;;
        --)
            shift
            EXTRA_ARGS+=("$@")
            break
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            EXTRA_ARGS+=("$1")
            shift
            ;;
    esac
done

HARBOR_CMD=(uvx harbor)
if command -v harbor >/dev/null 2>&1; then
    HARBOR_CMD=(harbor)
fi

mkdir -p "${JOBS_DIR}"

ARM_FLAGS=()
for arm in ${ARMS}; do
    CONFIG_PATH="evals/jobs/${arm}.yaml"
    if [[ ! -f "${CONFIG_PATH}" ]]; then
        echo "Unknown arm '${arm}': missing ${CONFIG_PATH}" >&2
        exit 1
    fi

    echo "=== Running arm: ${arm} (agent=${AGENT}, model=${MODEL}, k=${SAMPLES}) ==="
    "${HARBOR_CMD[@]}" run \
        --config "${CONFIG_PATH}" \
        --jobs-dir "${JOBS_DIR}" \
        --job-name "${arm}" \
        --agent "${AGENT}" \
        --model "${MODEL}" \
        --n-samples "${SAMPLES}" \
        --n-concurrent "${CONCURRENCY}" \
        "${EXTRA_ARGS[@]}"

    ARM_FLAGS+=(--arm "${arm}=${JOBS_DIR}/${arm}")
done

echo ""
python3 evals/scripts/summarize.py \
    "${ARM_FLAGS[@]}" \
    --json-out "${JOBS_DIR}/summary.json" \
    | tee "${JOBS_DIR}/summary.md"
