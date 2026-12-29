#!/usr/bin/env python3
"""Formats the one Rust file that was just edited (hook after Edit and Write).

The file is handed to rustfmt on its standard input. Given a path, rustfmt
would follow every `mod` into the files below and rewrite those too.

It is run in the directory of the file, so that rustup takes the compiler
of the tree the file is in: sessions work in git worktrees and other
clones, and $CLAUDE_PROJECT_DIR stays where the session began. Files
outside a tree of Deinklang are left alone, also those a link in the tree
leads to.

A file marked as generated is formatted like any other, because `cargo fmt`
does that too: the option to leave such files out is not in stable Rust.

An edit never fails because of this. A file that does not parse yet stays
as it is without a word; whatever else keeps rustfmt from its work is told
to the agent. `cargo fmt --all --check` still finds what was missed here,
for example files changed by a shell command.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


def tree_of(path):
    """The top of the tree of Deinklang that `path` is in, if it is in one."""
    for directory in path.parents:
        if os.path.isfile(directory / "crates/deinklang-dsp/Cargo.toml"):
            return directory
    return None


def edition_of(tree):
    """The edition the root Cargo.toml of the tree names, if it can be read."""
    try:
        manifest = (tree / "Cargo.toml").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    found = re.search(r'^edition = "(\d+)"', manifest, re.MULTILINE)
    return found and found[1]


def rustfmt():
    """Where rustfmt is. A shell that did not load cargo's environment has it
    not on PATH, but rustup still put it in its usual place."""
    usual = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo") / "bin"
    return shutil.which("rustfmt") or shutil.which("rustfmt", path=str(usual))


def replace(path, before, after):
    """Puts `after` in the place of `before`, and says whether it did. The new
    text is written beside the file first: a disk that is full must not cost
    what the file holds."""
    descriptor, name = tempfile.mkstemp(prefix=".format-rust-", dir=path.parent)
    try:
        with open(descriptor, "wb") as file:
            file.write(after)
        shutil.copymode(path, name)
        # Somebody else may have written the file meanwhile.
        if path.read_bytes() != before:
            return False
        os.replace(name, path)
        return True
    finally:
        Path(name).unlink(missing_ok=True)


def tell(text):
    """Tells the agent something, next to the result of its edit."""
    output = {"hookEventName": "PostToolUse", "additionalContext": text}
    print(json.dumps({"hookSpecificOutput": output}))


def main():
    path = Path(json.load(sys.stdin)["tool_input"]["file_path"])
    if path.suffix != ".rs" or not os.path.isfile(path):
        return
    tree = tree_of(path)
    if tree is None:
        return
    # Where the file really is. A link may lead out of the tree.
    tree, real = tree.resolve(), path.resolve()
    if tree_of(real) != tree:
        return
    if real.relative_to(tree).parts[0] == "target":  # Made by a build.
        return
    edition = edition_of(tree)
    if edition is None:
        return
    program = rustfmt()
    if program is None:
        tell("rustfmt was not found, so the Rust files edited are not formatted.")
        return
    before = real.read_bytes()
    command = [program, "--edition", edition]
    # On standard input rustfmt would make line feeds of the line ends that a
    # checkout on Windows may have.
    if before.partition(b"\n")[0].endswith(b"\r"):
        command += ["--config", "newline_style=Windows"]
    result = subprocess.run(
        command,
        input=before,
        capture_output=True,
        cwd=real.parent,
        # An edit is no moment to download a compiler.
        env={**os.environ, "RUSTUP_AUTO_INSTALL": "0"},
        timeout=8,
    )
    after = result.stdout
    if result.returncode != 0:
        # With a place in the file it is about what is written there. rustup
        # ends the same way when the compiler of the tree is missing.
        if b"--> <stdin>:" not in result.stderr:
            reason = result.stderr.decode(errors="replace").strip().partition("\n")[0]
            tell(f"{path} was not formatted: {reason or 'rustfmt failed without a word'}")
        return
    if not after or after == before:
        return
    if replace(real, before, after):
        tell(f"rustfmt changed the layout of {path} after this edit.")


try:
    main()
except subprocess.TimeoutExpired:
    tell("The Rust file was not formatted: rustfmt took too long.")
except Exception:  # Whatever it is, the edit was made and stands.
    tell("The Rust file may not be formatted: the hook for it, format-rust.py, failed.")
