#!/bin/bash
# Runs the tests and measures which code they run, for the source tree in
# the current directory. Needs cargo-llvm-cov.
#
#   ci/coverage.sh DIRECTORY
#   ci/coverage.sh --key
#
# Leaves two files in DIRECTORY for ci/report.py: coverage.json (the
# totals and one summary per source file) and tests.log (what the test
# run printed). If the measurement cannot be trusted, it leaves
# problem.txt instead of coverage.json and fails.
#
# With --key it measures nothing and prints a name for the measurement
# that would come out, made of all that decides it: the commit (which also
# names the compiler, in rust-toolchain.toml, and the versions of all
# crates), these scripts, the version of cargo-llvm-cov, and the system.
# Two measurements with the same name are interchangeable.
set -euo pipefail
shopt -s inherit_errexit
usage="usage: ci/coverage.sh DIRECTORY | --key"
out=${1:?$usage}
here=$(cd "$(dirname "$0")" && pwd)

if [ "$out" = --key ]; then
    commit=$(git rev-parse HEAD)
    if [ -n "$(git status --porcelain)" ]; then
        echo "There are changes that are not in the commit; they would not be in the name." >&2
        exit 1
    fi
    system=$({
        cat "$here/coverage.sh" "$here/apart.py"
        rustc --version --verbose
        cargo llvm-cov --version
        # The packages the program is built with and tested against (the
        # sound system above all), whose behaviour decides which lines run.
        dpkg-query --show
    } | sha256sum)
    echo "coverage-$commit-${system%% *}"
    exit
fi

mkdir -p "$out"
rm -f "$out/coverage.json" "$out/problem.txt"

# Incremental compilation on, whatever the environment says (it is off on
# GitHub's runners). Without it the compiler copies small functions into
# the crates that call them, and the measurement loses track of some of
# the copies: the same source came out with 12366 lines run when built in
# one directory and with 12369 in another.
export CARGO_INCREMENTAL=1

# The long calculations take less than half the time when their tests do
# not share the memory in which the lines are counted (ci/apart.py).
host=$(rustc --version --verbose | sed -n 's/^host: //p' | tr 'a-z-' 'A-Z_')
export "CARGO_TARGET_${host}_RUNNER=$here/apart.py"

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
