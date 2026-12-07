#!/usr/bin/env bash
# Sends sound to the headphones output.
# Usage: shell/set-output-headphones.sh
exec "$(dirname "$0")/g6.sh" --set-output Headphones
