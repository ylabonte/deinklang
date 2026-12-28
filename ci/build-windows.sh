#!/bin/sh
# Builds Deinklang for Windows on Linux, as the folder to pass on:
# dist/windows/ with the window (deinklang.exe), the effect
# (deinklang_apo.dll) and its setup (deinklang-apo-setup.exe) for 64-bit
# Intel/AMD, the licence texts they need, and the sheet for a first trial
# (docs/windows-trial.md). What was in that folder before goes.
#
# Needs rustup, Python 3.10 or later and llvm-mingw
# (https://github.com/mstorsjo/llvm-mingw, a release for the UCRT), with
# its bin directory on PATH or its directory in LLVM_MINGW. The CI uses
# the release named in .github/workflows/ci.yml.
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
for tool in x86_64-w64-mingw32-clang llvm-windres llvm-strip llvm-readobj; do
    command -v "$tool" > /dev/null || {
        echo "$tool is not on PATH; set LLVM_MINGW to where llvm-mingw is unpacked." >&2
        exit 1
    }
done
llvm_mingw=$(cd "$(dirname "$(command -v x86_64-w64-mingw32-clang)")/.." && pwd)
rustup target add "$target"

cargo_home=${CARGO_HOME:-$HOME/.cargo}
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$root=/src"
# For reports: the commit is in the window's log, and on the sheet, where it
# says where the source of these files is.
commit=$(git describe --always --dirty --abbrev=40 --exclude '*')
export DEINKLANG_BUILD="$commit"
cargo build --release --locked --target "$target" \
    --package deinklang --package deinklang-apo --package deinklang-apo-setup

built=${CARGO_TARGET_DIR:-target}/$target/release
out=dist/windows
rm -rf "$out"
mkdir -p "$out"
for file in deinklang.exe deinklang_apo.dll deinklang-apo-setup.exe; do
    llvm-strip -o "$out/$file" "$built/$file"
done

ci/check-windows.py "$out"

cp LICENSE "$out/LICENSE.txt"
ci/licences.py "$target" "$llvm_mingw" \
    deinklang deinklang-apo deinklang-apo-setup \
    > "$out/third-party-licences.txt"
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" \
    "$out/rust-library-licences.html"

# As .txt, which opens with a double click on every Windows.
{
    cat docs/windows-trial.md
    printf '\nBuilt from commit %s of https://github.com/ylabonte/deinklang\n' "$commit"
} > "$out/windows-trial.txt"

if grep --recursive --files-with-matches --text --fixed-strings "$HOME" "$out" >&2; then
    echo "These files contain paths of this machine; not to be passed on." >&2
    exit 1
fi
ls -l "$out"
