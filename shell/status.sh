#!/usr/bin/env bash
# Prints the current device state. Reads only, changes nothing.
# Usage: shell/status.sh [--json]
exec "$(dirname "$0")/g6.sh" --status "$@"
