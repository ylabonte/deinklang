#!/bin/sh
# Builds Deinklang for Windows on Linux, as the folder to pass on:
# dist/windows/ with the window (deinklang.exe) and the setup of the audio
# effect (deinklang-apo-setup.exe), which carries the effect inside, for
# 64-bit Intel/AMD, the licence texts they need, and the sheet for a first
# trial (docs/windows-trial.md). The effect alone goes to
# dist/windows-library/deinklang_apo.dll, for the tests; it is not to be
# passed on. What was in those folders before goes.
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

built=${CARGO_TARGET_DIR:-target}/$target/release
out=dist/windows
library=dist/windows-library/deinklang_apo.dll
rm -rf "$out" "$(dirname "$library")"
mkdir -p "$out" "$(dirname "$library")"

# The effect first: the setup is built around the very file (its build.rs).
cargo build --release --locked --target "$target" --package deinklang-apo
llvm-strip -o "$library" "$built/deinklang_apo.dll"
DEINKLANG_APO_DLL=$root/$library \
    cargo build --release --locked --target "$target" \
    --package deinklang --package deinklang-apo-setup
for file in deinklang.exe deinklang-apo-setup.exe; do
    llvm-strip -o "$out/$file" "$built/$file"
done
setup=$out/deinklang-apo-setup.exe
python3 ci/carries.py "$setup" "$library"

# Among other things, which libraries the files name in their import tables.
ci/check-windows.py dist
# What is loaded later is taken from Windows' own directory only because
# the program asks for that first thing (its main.rs). No test elsewhere
# would miss the call, and without it nothing imports this function.
llvm-readobj --coff-imports "$setup" | grep -q 'SetDefaultDllDirectories' || {
    echo "$setup does not restrict where Windows loads libraries from." >&2
    exit 1
}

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

if grep --recursive --files-with-matches --text --fixed-strings "$HOME" dist >&2; then
    echo "These files contain paths of this machine; not to be passed on." >&2
    exit 1
fi
ls -l "$out"
