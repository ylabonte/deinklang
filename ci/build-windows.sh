#!/bin/sh
# Builds the Windows audio effect on Linux: deinklang_apo.dll and
# deinklang-apo-setup.exe for 64-bit Intel/AMD, into dist/windows/.
#
# Needs rustup and llvm-mingw (https://github.com/mstorsjo/llvm-mingw, a
# release for the UCRT), with its bin directory on PATH or its directory
# in LLVM_MINGW. Neither is touched outside this build.
#
# The paths of this machine are kept out of the files: the compiler writes
# source paths into panic messages, so they are replaced by /cargo and
# /src, and the script fails if the home directory still shows up.
set -eu

target=x86_64-pc-windows-gnullvm
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

if [ -n "${LLVM_MINGW:-}" ]; then
    PATH="$LLVM_MINGW/bin:$PATH"
fi
for tool in x86_64-w64-mingw32-clang llvm-strip; do
    command -v "$tool" > /dev/null || {
        echo "$tool is not on PATH; set LLVM_MINGW to where llvm-mingw is unpacked." >&2
        exit 1
    }
done
rustup target add "$target"

cargo_home=${CARGO_HOME:-$HOME/.cargo}
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$root=/src"
cargo build --release --locked --target "$target" \
    --package deinklang-apo --package deinklang-apo-setup

built=${CARGO_TARGET_DIR:-target}/$target/release
out=dist/windows
mkdir -p "$out"
for file in deinklang_apo.dll deinklang-apo-setup.exe; do
    llvm-strip -o "$out/$file" "$built/$file"
    if grep --quiet --text --fixed-strings "$HOME" "$out/$file"; then
        echo "$out/$file contains paths of this machine; not to be passed on." >&2
        exit 1
    fi
done
ls -l "$out"
