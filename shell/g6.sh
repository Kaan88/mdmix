#!/bin/bash
# Run the Rust CLI: $G6 if set, else ./rust/target/release/g6 from this checkout, else g6 on PATH.
# Usage: shell/g6.sh <cli args...>
root="$(cd "$(dirname "$0")/.." && pwd)"
bin="${G6:-$root/rust/target/release/g6}"
[ -x "$bin" ] || bin=g6
exec "$bin" "$@"
