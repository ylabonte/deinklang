#!/usr/bin/env python3
"""Checks that a setup carries exactly this library.

    ci/carries.py SETUP LIBRARY

What the CI tests is the library as a file; what is passed on is the one
inside the setup. This makes sure that they are the same, byte for byte.
"""

import sys
from pathlib import Path


def main():
    setup, library = (Path(name) for name in sys.argv[1:])
    if not library.stat().st_size or library.read_bytes() not in setup.read_bytes():
        sys.exit(f"{setup} does not carry {library}.")
    print(f"{setup} carries {library}.")


main()
