#!/usr/bin/env python3
"""Tests of format-rust.py: python3 .claude/hooks/tests/test_format_rust.py

Each works on a scratch tree that looks like Deinklang to the hook. The
hook gets on its standard input what Claude Code sends after an edit.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HOOK = Path(__file__).resolve().parents[1] / "format-rust.py"
REPOSITORY = HOOK.parents[2]
SETTINGS = REPOSITORY / ".claude/settings.json"
UGLY = b"fn  main( ){let x=1;println!(\"{x}\");}\n"
TIDY = b'fn main() {\n    let x = 1;\n    println!("{x}");\n}\n'


def like_deinklang(tree):
    """Makes `tree` one that the hook takes for a checkout of Deinklang."""
    (tree / "crates/deinklang-dsp/src").mkdir(parents=True)
    for name in ["Cargo.toml", "rust-toolchain.toml", "crates/deinklang-dsp/Cargo.toml"]:
        shutil.copy(REPOSITORY / name, tree / name)
    return tree


def as_configured(project):
    """The command of the hook as .claude/settings.json has it, so that the
    tests cover what stands there too, in a session that began in the
    directory `project`."""
    [group] = json.loads(SETTINGS.read_text(encoding="utf-8"))["hooks"]["PostToolUse"]
    [hook] = group["hooks"]
    assert hook["command"] == "python3"
    # By its path, for the tests that take PATH away.
    return [
        sys.executable,
        *(word.replace("${CLAUDE_PROJECT_DIR}", str(project)) for word in hook["args"]),
    ]


class FormatRust(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        # With a space, as a path may have.
        self.tree = like_deinklang(self.scratch / "another clone")
        self.source = self.tree / "crates/deinklang-dsp/src"

    def file(self, name, content):
        path = self.source / name
        path.write_bytes(content)
        return path

    def fake_rustfmt(self, script):
        """Makes a rustfmt of `script` and returns the PATH that leads to it."""
        programs = self.scratch / "programs"
        programs.mkdir(exist_ok=True)
        program = programs / "rustfmt"
        program.write_text(f"#!/bin/sh\n{script}\n", encoding="utf-8")
        program.chmod(0o755)
        return f"{programs}{os.pathsep}{os.environ['PATH']}"

    def edited(self, path, tool="Edit", first="", **environment):
        """Runs the hook as after an edit of `path`, in a session that began
        elsewhere, and returns what it tells the agent. `first` is Python to
        run before it in the same process."""
        command = as_configured(REPOSITORY)
        code = command.index("-c") + 1
        command[code] = f"{first}\n{command[code]}"
        call = {
            "session_id": "test",
            "cwd": str(self.scratch),
            "hook_event_name": "PostToolUse",
            "tool_name": tool,
            "tool_input": {"file_path": str(path)},
            "tool_response": {"success": True},
        }
        ran = subprocess.run(
            command,
            input=json.dumps(call),
            capture_output=True,
            text=True,
            cwd=self.scratch,
            env={**os.environ, "CLAUDE_PROJECT_DIR": "/nowhere", **environment},
        )
        self.assertEqual((ran.returncode, ran.stderr), (0, ""))
        if not ran.stdout:
            return ""
        output = json.loads(ran.stdout)["hookSpecificOutput"]
        self.assertEqual(output["hookEventName"], "PostToolUse")
        return output["additionalContext"]

    def test_the_edited_file_is_formatted_and_the_agent_is_told(self):
        for tool in ["Edit", "Write"]:
            path = self.file("lib.rs", UGLY)
            path.chmod(0o640)
            self.assertIn(str(path), self.edited(path, tool))
            self.assertEqual(path.read_bytes(), TIDY)
            self.assertEqual(path.stat().st_mode & 0o777, 0o640)

    def test_a_formatted_file_is_left_alone_without_a_word(self):
        path = self.file("lib.rs", TIDY)
        before = path.stat().st_mtime_ns
        self.assertEqual(self.edited(path), "")
        self.assertEqual(path.stat().st_mtime_ns, before)

    def test_the_files_of_child_modules_are_not_touched(self):
        child = self.file("child.rs", UGLY)
        path = self.file("lib.rs", b"mod child;\nmod missing;\n" + UGLY)
        self.edited(path)
        self.assertEqual(path.read_bytes(), b"mod child;\nmod missing;\n" + TIDY)
        self.assertEqual(child.read_bytes(), UGLY)

    def test_a_file_that_does_not_parse_stays_as_it_is(self):
        broken = b"fn  main( ){let x=;\n"
        path = self.file("lib.rs", broken)
        self.assertEqual(self.edited(path), "")
        self.assertEqual(path.read_bytes(), broken)

    def test_a_hook_that_is_gone_is_no_failure(self):
        ran = subprocess.run(
            as_configured(self.scratch), input="{}", capture_output=True, text=True
        )
        self.assertEqual((ran.returncode, ran.stdout, ran.stderr), (0, "", ""))

    def test_other_files_and_missing_ones_are_left_alone(self):
        text = self.file("notes.md", UGLY)
        self.assertEqual(self.edited(text), "")
        self.assertEqual(text.read_bytes(), UGLY)
        self.assertEqual(self.edited(self.source / "gone.rs"), "")

    def test_a_file_outside_the_repository_is_left_alone(self):
        path = self.scratch / "other.rs"
        path.write_bytes(UGLY)
        self.assertEqual(self.edited(path), "")
        self.assertEqual(path.read_bytes(), UGLY)

    def test_rustfmt_is_found_where_rustup_puts_it(self):
        usual = self.scratch / "cargo/bin"
        usual.mkdir(parents=True)
        (usual / "rustfmt").symlink_to(shutil.which("rustfmt"))
        path = self.file("lib.rs", UGLY)
        self.edited(path, PATH="/nowhere", CARGO_HOME=str(self.scratch / "cargo"))
        self.assertEqual(path.read_bytes(), TIDY)

    def test_without_rustfmt_the_edit_stands_and_the_agent_is_told(self):
        path = self.file("lib.rs", UGLY)
        told = self.edited(path, PATH="/nowhere", CARGO_HOME="/nowhere")
        self.assertIn("not found", told)
        self.assertEqual(path.read_bytes(), UGLY)

    def test_a_compiler_that_is_not_installed_is_not_fetched(self):
        toolchain = self.tree / "rust-toolchain.toml"
        toolchain.write_text('[toolchain]\nchannel = "1.0.0"\n', encoding="utf-8")
        path = self.file("lib.rs", UGLY)
        told = self.edited(path)
        self.assertIn("1.0.0", told)
        self.assertIn("not installed", told)
        self.assertEqual(path.read_bytes(), UGLY)

    def test_a_failure_that_is_not_about_the_file_is_told(self):
        """Such as a compiler that was installed without rustfmt."""
        path = self.file("lib.rs", UGLY)
        for script, reason in [
            ("echo 'rustfmt is not installed for the toolchain' >&2; exit 1", "is not installed"),
            ("exit 1", "without a word"),
        ]:
            self.assertIn(reason, self.edited(path, PATH=self.fake_rustfmt(script)))
            self.assertEqual(path.read_bytes(), UGLY)

    def test_a_rustfmt_that_hangs_is_given_up_and_the_agent_is_told(self):
        # A fortieth of the time the hook gives it, so that nobody waits.
        hurry = """
import subprocess
run = subprocess.run
subprocess.run = lambda *words, timeout, **more: run(*words, timeout=timeout / 40, **more)
"""
        path = self.file("lib.rs", UGLY)
        told = self.edited(path, first=hurry, PATH=self.fake_rustfmt("exec sleep 5"))
        self.assertIn("took too long", told)
        self.assertEqual(path.read_bytes(), UGLY)

    def test_what_somebody_else_wrote_meanwhile_stays(self):
        path = self.file("lib.rs", UGLY)
        fake = self.fake_rustfmt("cat > /dev/null; echo theirs > lib.rs; echo ours")
        self.assertEqual(self.edited(path, PATH=fake), "")
        self.assertEqual(path.read_bytes(), b"theirs\n")
        self.assertEqual(os.listdir(self.source), ["lib.rs"])

    def test_a_file_that_cannot_be_written_keeps_what_it_holds(self):
        """As on a full disk: here no file may grow beyond ten bytes."""
        full = "import resource; resource.setrlimit(resource.RLIMIT_FSIZE, (10, 10))"
        path = self.file("lib.rs", UGLY)
        self.assertIn("format-rust.py, failed", self.edited(path, first=full))
        self.assertEqual(path.read_bytes(), UGLY)
        self.assertEqual(os.listdir(self.source), ["lib.rs"])

    def test_the_file_is_replaced_and_never_written_in_place(self):
        """Or a write that fails half way would leave half a file."""
        path = self.file("lib.rs", UGLY)
        same = self.scratch / "the same file"
        same.hardlink_to(path)
        self.edited(path)
        self.assertEqual(path.read_bytes(), TIDY)
        self.assertEqual(same.read_bytes(), UGLY)

    def test_the_line_ends_of_windows_are_kept(self):
        tidy = TIDY.replace(b"\n", b"\r\n")
        path = self.file("lib.rs", tidy)
        self.assertEqual(self.edited(path), "")
        self.assertEqual(path.read_bytes(), tidy)
        path.write_bytes(UGLY.replace(b"\n", b"\r\n"))
        self.edited(path)
        self.assertEqual(path.read_bytes(), tidy)

    def test_what_a_build_made_is_left_alone(self):
        made = self.tree / "target/debug/build/out"
        made.mkdir(parents=True)
        path = made / "generated.rs"
        path.write_bytes(UGLY)
        self.assertEqual(self.edited(path), "")
        self.assertEqual(path.read_bytes(), UGLY)

    def test_a_directory_named_target_among_the_sources_is_no_build_output(self):
        (self.source / "target").mkdir()
        path = self.file("target/mod.rs", UGLY)
        self.edited(path)
        self.assertEqual(path.read_bytes(), TIDY)

    def test_a_link_is_not_followed_out_of_the_tree(self):
        outside = self.scratch / "other.rs"
        neighbour = like_deinklang(self.scratch / "neighbour") / "crates/deinklang-dsp/src/lib.rs"
        for place in [outside, neighbour]:
            place.write_bytes(UGLY)
            path = self.source / "link.rs"
            path.unlink(missing_ok=True)
            path.symlink_to(place)
            self.assertEqual(self.edited(path), "")
            self.assertEqual(place.read_bytes(), UGLY)

    def test_a_link_within_the_tree_stays_a_link(self):
        path = self.file("lib.rs", UGLY)
        link = self.source / "link.rs"
        link.symlink_to(path)
        self.edited(link)
        self.assertTrue(link.is_symlink())
        self.assertEqual(path.read_bytes(), TIDY)

    def test_a_tree_that_is_reached_through_a_link_is_formatted(self):
        way = self.scratch / "way"
        way.symlink_to(self.tree)
        path = self.file("lib.rs", UGLY)
        self.edited(way / path.relative_to(self.tree))
        self.assertEqual(path.read_bytes(), TIDY)

    def test_a_tree_without_a_usable_manifest_is_left_alone_without_a_word(self):
        manifest = self.tree / "Cargo.toml"
        path = self.file("lib.rs", UGLY)
        manifest.write_bytes(b"[workspace]\n\xff\n")
        self.assertEqual(self.edited(path), "")
        manifest.unlink()
        self.assertEqual(self.edited(path), "")
        manifest.mkdir()
        self.assertEqual(self.edited(path), "")
        self.assertEqual(path.read_bytes(), UGLY)

    def test_an_error_of_python_is_not_shown_to_the_agent(self):
        programs = self.scratch / "programs"
        programs.mkdir()
        program = programs / "rustfmt"
        # The system refuses to start it.
        program.write_bytes(b"\0")
        program.chmod(0o755)
        told = self.edited(self.file("lib.rs", UGLY), PATH=str(programs))
        self.assertIn("format-rust.py, failed", told)
        self.assertNotIn("Error", told)

    def test_a_generated_file_is_treated_as_cargo_fmt_treats_it(self):
        path = self.file("lib.rs", b"// @generated by a test\n" + UGLY)
        by_path = self.file("by_path.rs", path.read_bytes())
        subprocess.run(["rustfmt", "--edition", "2024", by_path], check=True, cwd=self.tree)
        self.edited(path)
        self.assertEqual(path.read_bytes(), by_path.read_bytes())

    def test_the_sources_of_the_repository_are_what_the_hook_would_make_of_them(self):
        """So that it changes nothing but what was edited. On a copy."""
        shutil.copytree(REPOSITORY / "crates", self.tree / "crates", dirs_exist_ok=True)
        files = sorted((self.tree / "crates").rglob("*.rs"))
        self.assertGreater(len(files), 50)
        for path in files:
            self.assertEqual(self.edited(path), "", path)


if __name__ == "__main__":
    unittest.main()
