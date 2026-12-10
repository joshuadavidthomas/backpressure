#!/bin/sh
set -eu

# Exposes `bp` to the agent only in arms that set BP_EVAL_ENABLED=1.
# Verifier scripts always invoke /opt/bp/bin/bp directly so all arms are measured identically.
if [ "${BP_EVAL_ENABLED:-0}" = "1" ]; then
    exec /opt/bp/bin/bp "$@"
fi

echo "bp: command not found" >&2
exit 127
