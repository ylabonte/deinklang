#!/bin/bash
# Runs the checks of the CI that can be run here, for the tree the current
# directory is in, and stops at the first that fails.
#
#   check.sh quick    format and lints, also those of the Windows code, and
#                     the tests of the hook in .claude/hooks
#   check.sh full     these, the tests, the documentation comments, and the
#                     licences and advisories
#
# What decides is .github/workflows/ci.yml. The commands here are copies of the
# ones there, but for three: the CI lints the Windows code on Windows and not
# for the target used here, and it neither builds the documentation comments
# nor runs the tests of the hook. Nothing is installed. What cannot be run for
# want of a tool is named at the end, and does not count as passed.
set -euo pipefail

form=${1:-}
case $form in
    quick | full) ;;
    *)
        echo "usage: check.sh quick|full" >&2
        exit 2
        ;;
esac

root=$(git rev-parse --show-toplevel)
cd "$root"
if [ ! -f crates/deinklang-dsp/Cargo.toml ]; then
    echo "$root is not a tree of Deinklang." >&2
    exit 2
fi
if ! command -v cargo > /dev/null; then
    PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
fi
if [ -n "${LLVM_MINGW:-}" ]; then
    PATH="$LLVM_MINGW/bin:$PATH"
fi

passed=()
missed=()

# check JOB COMMAND...: runs the command, under the name of the CI's job, or
# "not in the CI" if it has none for it.
check() {
    local job=$1
    shift
    printf '\n== %s: %s\n' "$job" "$*"
    if ! "$@"; then
        printf '\nFAILED (%s): %s\nWhat comes after it was not run.\n' "$job" "$*" >&2
        exit 1
    fi
    passed+=("$job: $*")
}

echo "Checking $root"
check "Format, lints, tests" cargo fmt --all --check
check "Format, lints, tests" cargo clippy --workspace --all-targets --locked -- --deny warnings

hook_tests=.claude/hooks/tests/test_format_rust.py
if [ ! -f "$hook_tests" ]; then
    missed+=("Tests of the hook: this tree has no $hook_tests")
elif ! python3 --version > /dev/null 2>&1; then
    missed+=("Tests of the hook, $hook_tests: python3 is not installed")
else
    check "not in the CI" python3 "$hook_tests"
fi

target=x86_64-pc-windows-gnullvm
if ! command -v x86_64-w64-mingw32-clang > /dev/null; then
    missed+=("Windows audio effect, lints: llvm-mingw is not on PATH, and LLVM_MINGW does not name it")
elif ! rustup target list --installed | grep -qx "$target"; then
    missed+=("Windows audio effect, lints: the target $target is not installed")
else
    check "Windows audio effect" cargo clippy --workspace --all-targets --locked \
        --target "$target" -- --deny warnings
fi

if [ "$form" = full ]; then
    check "Format, lints, tests" cargo test --workspace --locked
    check "not in the CI" env RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps --locked
    if cargo deny --version > /dev/null 2>&1; then
        check "Licences and advisories" cargo deny --locked check
    else
        missed+=("Licences and advisories: cargo-deny is not installed")
    fi
else
    missed+=("Tests, documentation comments, licences and advisories: only in the full form")
fi
missed+=("Windows audio effect, tests: only on Windows")
missed+=("Pictures of the window: to be drawn and looked at, see the skill run-deinklang")
missed+=("Coverage must not fall: see Coverage in docs/development.md")
missed+=("Windows package: see Windows code on Linux in docs/development.md")

printf '\nPassed:\n'
printf '  %s\n' "${passed[@]}"
printf 'NOT CHECKED:\n'
printf '  %s\n' "${missed[@]}"
