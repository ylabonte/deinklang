#!/usr/bin/env python3
"""Looks into the program files that ci/build-windows.sh built.

    ci/check-windows.py DIST

Fails if one of them is not what Windows is to find: a window that brings
a console along, a program without its version, icon or manifest, an
effect with a manifest (Microsoft names one as a reason for the audio
engine not to load a library), or a file that needs a library which is not
a part of every Windows 10 and 11.

For the setup the last one is a matter of safety as well. It runs with
administrator rights from a folder the user can write. What its import
table names is loaded before its first line, and may be looked for in that
folder first, unless it is one of the libraries Windows only takes from its
own directory. So there may be nothing in the table but those (BASE) and
the API sets, which are no files.

Needs llvm-readobj on PATH and Python 3.10 or later, nothing besides its
standard library.
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "crates/deinklang-windows/build/program.manifest"

# What every program for Windows may need, besides the API sets (api-ms-win-
# ...), which Windows resolves itself and no file can stand in for. Add only
# what nobody can plant next to the setup (see above).
BASE = {
    "advapi32", "bcryptprimitives", "combase", "kernel32", "ntdll", "ole32",
    "oleaut32", "rpcrt4", "sechost", "shell32", "user32",
}
# What a window needs in addition: drawing, themes, fonts, the input of
# scripts with many characters, screen readers, and the graphics adapters.
# wtsapi32 says whether its user is the one in front of the computer.
WINDOW = {
    "dwmapi", "dwrite", "dxgi", "gdi32", "imm32", "opengl32", "setupapi",
    "shlwapi", "uiautomationcore", "userenv", "uxtheme", "wtsapi32",
}

GUI, CONSOLE = "WINDOWS_GUI", "WINDOWS_CUI"
FILES = {
    # Subsystem (a library has none that counts), resources, libraries.
    "windows/deinklang.exe": (GUI, {"ICON", "GROUP_ICON", "VERSIONINFO", "MANIFEST"}, BASE | WINDOW),
    "windows/deinklang-apo-setup.exe": (CONSOLE, {"VERSIONINFO", "MANIFEST"}, BASE),
    "windows-library/deinklang_apo.dll": (None, set(), BASE),
}


def problems(file, subsystem, resources, libraries):
    told = subprocess.run(
        ["llvm-readobj", "--file-headers", "--coff-resources", "--coff-imports", file],
        check=True, stdout=subprocess.PIPE, encoding="utf-8",
    ).stdout
    found = re.search(r"Subsystem: IMAGE_SUBSYSTEM_(\w+)", told)[1]
    if subsystem and found != subsystem:
        yield f"the subsystem is {found} and not {subsystem}"
    found = set(re.findall(r"^ *Type: (\w+) \(ID \d+\) \[", told, re.MULTILINE))
    if found != resources:
        yield f"the resources are {sorted(found)} and not {sorted(resources)}"
    if "MANIFEST" in resources and MANIFEST.read_bytes() not in file.read_bytes():
        yield f"the manifest is not {MANIFEST.relative_to(ROOT)}"
    imports = re.findall(r"^(?:Delay)?Import \{\n +Name: (\S+)", told, re.MULTILINE)
    if not imports:
        yield "no imported library was found, which cannot be"
    for library in imports:
        name = library.lower().removesuffix(".dll")
        if name not in libraries and not name.startswith("api-ms-win-"):
            yield f"it needs {library}"


def main(directory):
    failed = False
    for name, expected in FILES.items():
        for problem in problems(Path(directory) / name, *expected):
            print(f"{name}: {problem}", file=sys.stderr)
            failed = True
    sys.exit(failed)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
