#!/bin/bash
# Runs the tests and measures which code they run, for the source tree in
# the current directory. Needs cargo-llvm-cov.
#
#   ci/coverage.sh DIRECTORY
#
# Leaves two files in DIRECTORY for ci/report.py: coverage.json (the
# totals and one summary per source file) and tests.log (what the test
# run printed).
set -euo pipefail
out=${1:?usage: ci/coverage.sh DIRECTORY}
mkdir -p "$out"
cargo llvm-cov --workspace --locked --json --summary-only \
    --output-path "$out/coverage.json" 2>&1 | tee "$out/tests.log" >&2
