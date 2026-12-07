#!/usr/bin/env bash
# Switches between the speakers and headphones outputs.
# Usage: shell/toggle-output.sh
exec "$(dirname "$0")/g6.sh" --toggle-output
