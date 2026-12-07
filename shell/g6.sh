#!/usr/bin/env bash
# Runs the mdmix command line tool, passing all arguments on.
# Uses $G6 if set, else rust/target/release/g6 in this checkout, else g6 from PATH.
# Usage: shell/g6.sh <g6 arguments>
root="$(cd "$(dirname "$0")/.." && pwd)"
bin="${G6:-$root/rust/target/release/g6}"
[ -x "$bin" ] || bin=g6
exec "$bin" "$@"
