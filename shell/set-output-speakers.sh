#!/usr/bin/env bash
# Sends sound to the speakers output.
# Usage: shell/set-output-speakers.sh
exec "$(dirname "$0")/g6.sh" --set-output Speakers
