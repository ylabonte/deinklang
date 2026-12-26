#!/bin/sh
# Prints the share of lines the tests run, in percent, for the source tree
# in the current directory. Needs cargo-llvm-cov.
set -eu
summary=$(mktemp)
trap 'rm -f "$summary"' EXIT
cargo llvm-cov --workspace --locked --json --summary-only --output-path "$summary" >&2
jq -r '.data[0].totals.lines.percent' "$summary"
