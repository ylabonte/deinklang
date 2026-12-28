#!/usr/bin/env python3
"""Collects the licence texts of what is built into Deinklang for Windows.

    ci/licences.py TARGET LLVM_MINGW PACKAGE...

Prints one text: the notices the README keeps, then the texts of every
crate that is linked into the PACKAGEs for TARGET, then those of what the
linker adds from the llvm-mingw in the directory LLVM_MINGW. A text that
several crates share word for word is printed once, below all their names.

Nothing is left out quietly. A crate that brings no licence text along
gets the text of its licence from ci/licence-texts, if it may be used under
one whose text is the same for everybody. Any other is an error, and so is
a README without its section.

Rust's standard library has a file of its own (ci/build-windows.sh).

Needs Python 3.10 or later, nothing besides its standard library, and the
crates' sources, which are there after a build.
"""

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SECTION = "## Third-party material\n"
NAMES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")
RULE = "=" * 72
# The licences that name no holder in their text, as published by the
# Apache Software Foundation and by Boost.
COMMON = {
    name: ROOT / "ci" / "licence-texts" / f"{name}.txt" for name in ("Apache-2.0", "BSL-1.0")
}


def cargo(*arguments):
    return subprocess.run(
        ["cargo", *arguments], cwd=ROOT, check=True, stdout=subprocess.PIPE,
        encoding="utf-8",
    ).stdout


def linked(target, packages):
    """Name and version of every crate that ends up in the files: not
    what only runs while they are built (build scripts, macros)."""
    chosen = [word for package in packages for word in ("--package", package)]
    tree = cargo(
        "tree", "--locked", "--target", target, "--edges", "normal,no-proc-macro",
        "--prefix", "none", "--format", "{p}", *chosen,
    )
    crates = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    return sorted((name, version.removeprefix("v")) for name, version in crates)


def own_notices():
    """The README's section on third-party material, up to the next one."""
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    _, found, rest = readme.partition(SECTION)
    if not found:
        sys.exit(f"README.md has no section {SECTION.strip()!r}")
    return rest.partition("\n## ")[0]


def main(target, llvm_mingw, *packages):
    metadata = json.loads(
        cargo("metadata", "--locked", "--format-version", "1", "--filter-platform", target)
    )
    known = {(p["name"], p["version"]): p for p in metadata["packages"]}

    # Each text with the names of what it belongs to.
    texts = {}

    def add(name, path):
        text = path.read_text(encoding="utf-8").strip()
        names = texts.setdefault(text, [])
        if name not in names:
            names.append(name)

    for crate in linked(target, packages):
        package = known[crate]
        # Deinklang's own crates have no source outside this repository;
        # theirs is the LICENSE at its root.
        if package["source"] is None:
            continue
        directory = Path(package["manifest_path"]).parent
        files = sorted(f for f in directory.iterdir() if f.name.upper().startswith(NAMES))
        if not files:
            offered = (package["license"] or "").split(" OR ")
            files = [COMMON[name] for name in offered if name in COMMON]
        if not files:
            sys.exit(f"{' '.join(crate)} ({package['license']}) has no licence text")
        for file in files:
            add(f"{' '.join(crate)} ({package['license']})", file)

    mingw = Path(llvm_mingw)
    add(
        "MinGW-w64 runtime",
        mingw / "x86_64-w64-mingw32/share/mingw32/COPYING.MinGW-w64-runtime.txt",
    )
    add("LLVM (compiler-rt, libunwind)", mingw / "LICENSE.TXT")

    print("What is built into Deinklang for Windows besides its own code, and the")
    print("licences of it. Deinklang's own is in LICENSE.txt, those of Rust's standard")
    print("library are in rust-library-licences.html.\n")
    print("First the project's own list:\n")
    print(own_notices().strip())
    for text, names in texts.items():
        print(f"\n{RULE}")
        print("\n".join(names))
        print(f"{RULE}\n\n{text}")


if __name__ == "__main__":
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    # Whatever the system's language is: the texts contain names.
    sys.stdout.reconfigure(encoding="utf-8")
    main(*sys.argv[1:])
