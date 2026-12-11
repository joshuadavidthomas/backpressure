#!/bin/sh
set -eu

# bp is only available when BP_ENABLED=1.
if [ "${BP_ENABLED:-0}" = "1" ]; then
    exec /opt/bp/bin/bp "$@"
fi

echo "bp: command not found" >&2
exit 127
