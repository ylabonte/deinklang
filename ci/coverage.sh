#!/bin/bash
# Runs the tests and measures which code they run, for the source tree in
# the current directory. Needs cargo-llvm-cov.
#
#   ci/coverage.sh DIRECTORY
#
# Leaves two files in DIRECTORY for ci/report.py: coverage.json (the
# totals and one summary per source file) and tests.log (what the test
# run printed). If the measurement cannot be trusted, it leaves
# problem.txt instead of coverage.json and fails.
set -euo pipefail
out=${1:?usage: ci/coverage.sh DIRECTORY}
mkdir -p "$out"
rm -f "$out/coverage.json" "$out/problem.txt"

# Incremental compilation on, whatever the environment says (it is off on
# GitHub's runners). Without it the compiler copies small functions into
# the crates that call them, and the measurement loses track of some of
# the copies: the same source came out with 12366 lines run when built in
# one directory and with 12369 in another.
export CARGO_INCREMENTAL=1

cargo llvm-cov --workspace --locked --json --summary-only \
    --output-path "$out/coverage.json" 2>&1 | tee "$out/tests.log" >&2

# What the measurement says when it has lost track of functions. The
# numbers are then too low by an amount that differs from build to build,
# so they are not handed on.
if warning=$(grep --text "functions have mismatched data" "$out/tests.log"); then
    rm -f "$out/coverage.json"
    echo "The measurement is not reliable: llvm-cov says \"${warning#warning: }\"." > "$out/problem.txt"
    echo "::error::$(cat "$out/problem.txt")" >&2
    exit 1
fi
