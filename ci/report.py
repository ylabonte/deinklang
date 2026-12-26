#!/usr/bin/env python3
"""Turns what the test run and the coverage measurement leave behind into
a summary in Markdown, and decides whether the coverage has fallen.

    ci/report.py tests LOG
        The test run in LOG (the output of `cargo test`), as a table.

    ci/report.py coverage NOW [BEFORE]
        NOW and BEFORE are directories written by ci/coverage.sh. With
        BEFORE the summary compares the two. A directory without a
        measurement (the tests failed, it never got that far, or the
        measurement could not be trusted) is said to be so instead of
        being an error.

    ci/report.py gate NOW BEFORE
        Fails if the tests run a smaller share of the lines than before.

Needs Python 3.10 or later and nothing besides its standard library.
"""

import json
import re
import sys
from pathlib import Path

# The comment on a pull request starts with this, so that the next run
# finds it and replaces it instead of adding another.
MARKER = "<!-- deinklang: tests and coverage -->"

# What is measured, in the order it is shown. Branches are not among them:
# the compiler can only count them with an unstable option. Regions are
# the nearest thing: the stretches of code between two points where the
# program can go one way or another, so a line with an untested `else` on
# it counts as run, but one of its regions does not.
KINDS = [
    ("lines", "Lines"),
    ("functions", "Functions"),
    ("regions", "Regions"),
]

# No fixed bar: only not less than before. This many lines are allowed
# for, because a few lines in the audio threads run or do not run
# depending on timing (a buffer that happens to arrive empty), and a pull
# request that touches none of them must not fail over them.
ALLOWED_LINES = 2

ESCAPES = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
RUNNING = re.compile(r"^\s*Running (.+?) \((.+)\)\s*$")
DOC_TESTS = re.compile(r"^\s*Doc-tests (\S+)\s*$")
RESULT = re.compile(
    r"^test result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"\d+ measured; \d+ filtered out; finished in ([0-9.]+)s"
)
FAILED = re.compile(r"^test (.+?)(?: - should panic)? \.\.\. FAILED\s*$")
# Where cargo puts a test program: .../build/PACKAGE/HASH/out/NAME-HASH.
PACKAGE = re.compile(r"/build/([^/]+)/[0-9a-f]+/out/[^/]+$")


def code(text):
    """A name as inline code. Names come from the source tree; a backtick
    or a bar in one would end the code or the table cell."""
    return "`" + str(text).replace("`", "'").replace("|", "\\|") + "`"


def program_name(target, path):
    """`deinklang-dsp: src/lib.rs`, from a line such as
    `Running unittests src/lib.rs (target/debug/.../deinklang_dsp-0123abcd)`."""
    path = path.replace("\\", "/")
    target = target.removeprefix("unittests ")
    if match := PACKAGE.search(path):
        return f"{match[1]}: {target}"
    # Older layout: only the program's own name is in the path. For unit
    # tests that is the crate's name, for the others the test's.
    program = re.sub(r"-[0-9a-f]+(\.exe)?$", "", path.rsplit("/", 1)[-1])
    return f"{program}: {target}"


def test_runs(log):
    """The test programs of a run, in order: name, passed, failed,
    ignored, seconds, the names of the tests that failed, and whether the
    program got as far as printing its result."""
    runs = []
    name = None
    failures = []

    def unfinished():
        if name is not None:
            runs.append(
                {"name": name, "passed": 0, "failed": 0, "ignored": 0, "seconds": 0.0,
                 "failures": failures, "finished": False}
            )

    for line in log.splitlines():
        line = ESCAPES.sub("", line)
        started = None
        if match := RUNNING.match(line):
            started = program_name(match[1], match[2])
        elif match := DOC_TESTS.match(line):
            started = f"{match[1]}: examples in the documentation"
        if started:
            # A program that was started and never printed a result has
            # crashed or was killed.
            unfinished()
            name, failures = started, []
        elif match := FAILED.match(line):
            failures.append(match[1])
        elif match := RESULT.match(line):
            runs.append(
                {"name": name or "tests", "passed": int(match[1]), "failed": int(match[2]),
                 "ignored": int(match[3]), "seconds": float(match[4]),
                 "failures": failures, "finished": True}
            )
            name, failures = None, []
    unfinished()
    return runs


def tests_report(log, where=""):
    runs = test_runs(log)
    label = f"**Tests{where}:**"
    if not runs:
        return [f"{label} the run did not get as far as running any."]
    passed = sum(run["passed"] for run in runs)
    failed = sum(run["failed"] for run in runs)
    ignored = sum(run["ignored"] for run in runs)
    with_tests = [run for run in runs if not run["finished"] or run["passed"] + run["failed"] + run["ignored"]]
    out = [
        f"{label} {passed} passed, {failed} failed, {ignored} ignored, "
        f"in {len(with_tests)} test program{'' if len(with_tests) == 1 else 's'}.",
        "",
    ]
    crashed = [run["name"] for run in runs if not run["finished"]]
    if crashed:
        out += ["Ended without a result (crashed or was stopped):", ""]
        out += [f"- {code(name)}" for name in crashed] + [""]
    failures = [name for run in runs for name in run["failures"]]
    if failures:
        out += ["Failed:", ""] + [f"- {code(name)}" for name in failures] + [""]
    if crashed or failed:
        out += ["Cargo stops at the first test program that fails; the ones after it were not run.", ""]
    out += ["<details><summary>By test program</summary>", ""]
    out += ["| Test program | Passed | Failed | Ignored | Seconds |", "| --- | ---: | ---: | ---: | ---: |"]
    for run in with_tests:
        if run["finished"]:
            out.append(
                f"| {code(run['name'])} | {run['passed']} | {run['failed']} "
                f"| {run['ignored']} | {run['seconds']:.2f} |"
            )
        else:
            out.append(f"| {code(run['name'])} | no result | | | |")
    out += ["", "</details>"]
    return out


def relative(filename):
    """Paths are absolute in the measurement and differ between the two
    trees; what follows the workspace's root is the same in both."""
    filename = filename.replace("\\", "/")
    at = filename.rfind("/crates/")
    return filename[at + 1 :] if at >= 0 else filename


def load(directory):
    """The totals and the summary of every file, or None where nothing
    was measured."""
    path = Path(directory) / "coverage.json"
    if not path.is_file():
        return None
    data = json.loads(path.read_text(encoding="utf-8"))["data"][0]
    files = {relative(file["filename"]): file["summary"] for file in data["files"]}
    return data["totals"], files


def fallen(now, before):
    """Whether the share of lines is lower than before by more than the
    allowed lines, counted exactly: the lines that would have to be run
    for the old share are compared with the lines that are."""
    needed = before["lines"]["covered"] * now["lines"]["count"]
    have = (now["lines"]["covered"] + ALLOWED_LINES) * before["lines"]["count"]
    return have < needed


def percent(value):
    return f"{value:.2f} %"


def change(now, before):
    # Of the numbers as they are shown, so that the three agree.
    difference = round(now, 2) - round(before, 2)
    return "no change" if abs(difference) < 0.005 else f"{difference:+.2f}"


def crate_of(path):
    parts = path.split("/")
    return parts[1] if len(parts) > 1 and parts[0] == "crates" else path


def by_crate(files):
    crates = {}
    for path, summary in files.items():
        total = crates.setdefault(crate_of(path), {kind: [0, 0] for kind, _ in KINDS})
        for kind, _ in KINDS:
            total[kind][0] += summary[kind]["covered"]
            total[kind][1] += summary[kind]["count"]
    return crates


def share(covered, count):
    return 100.0 * covered / count if count else 100.0


def coverage_tables(now, before):
    totals, files = now
    before_totals, before_files = before if before else (None, {})
    out = []

    if before:
        out += ["| | Before | Now | Change | Run / all |", "| --- | ---: | ---: | ---: | ---: |"]
    else:
        out += ["| | Now | Run / all |", "| --- | ---: | ---: |"]
    for kind, label in KINDS:
        entry = totals[kind]
        counts = f"{entry['covered']} / {entry['count']}"
        if before:
            old = before_totals[kind]["percent"]
            out.append(
                f"| {label} | {percent(old)} | {percent(entry['percent'])} "
                f"| {change(entry['percent'], old)} | {counts} |"
            )
        else:
            out.append(f"| {label} | {percent(entry['percent'])} | {counts} |")
    out.append("")

    rule = (
        f"the share of lines the tests run must not fall; {ALLOWED_LINES} lines are allowed for, "
        "because a few lines in the audio threads depend on timing"
    )
    if before and fallen(totals, before_totals):
        out.append(f"❌ **The tests run a smaller share of the lines than before.** The rule: {rule}.")
    elif before:
        out.append(f"✅ Within the rule: {rule}.")
    out += [
        "",
        "What the numbers are a share of: the code that is compiled on Linux, the unit "
        "tests inside the source files included. Code that exists only on Windows is not "
        "part of them. Functions include closures. Regions are finer than lines: the "
        "stretches of code between two points where the program can go one way or "
        "another, so a line can count as run although one of its regions was not. "
        "Branches are not measured, because stable Rust cannot count them yet.",
        "",
    ]

    crates, before_crates = by_crate(files), by_crate(before_files)
    out += ["<details><summary>By crate</summary>", ""]
    if before:
        out += [
            "| Crate | Lines before | Lines now | Change | Lines not run | Functions | Regions |",
            "| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
        ]
    else:
        out += ["| Crate | Lines | Lines not run | Functions | Regions |", "| --- | ---: | ---: | ---: | ---: |"]
    for crate in sorted(set(crates) | set(before_crates)):
        if crate not in crates:
            old = share(*before_crates[crate]["lines"])
            out.append(f"| {code(crate)} | {percent(old)} | removed | | | | |")
            continue
        total = crates[crate]
        lines, functions, regions = (total[kind] for kind, _ in KINDS)
        rest = f"{lines[1] - lines[0]} | {percent(share(*functions))} | {percent(share(*regions))} |"
        if not before:
            out.append(f"| {code(crate)} | {percent(share(*lines))} | {rest}")
        elif crate in before_crates:
            old = share(*before_crates[crate]["lines"])
            out.append(
                f"| {code(crate)} | {percent(old)} | {percent(share(*lines))} "
                f"| {change(share(*lines), old)} | {rest}"
            )
        else:
            out.append(f"| {code(crate)} | new | {percent(share(*lines))} | | {rest}")
    out += ["", "</details>", ""]

    missing = sorted(
        (path for path, summary in files.items() if summary["lines"]["covered"] < summary["lines"]["count"]),
        key=lambda path: (files[path]["lines"]["covered"] - files[path]["lines"]["count"], path),
    )
    if missing:
        out += [f"<details><summary>Files with lines the tests do not run ({len(missing)})</summary>", ""]
        out += ["| File | Lines | Lines not run | Regions |", "| --- | ---: | ---: | ---: |"]
        for path in missing:
            lines, regions = files[path]["lines"], files[path]["regions"]
            out.append(
                f"| {code(path)} | {percent(lines['percent'])} | {lines['count'] - lines['covered']} "
                f"| {percent(regions['percent'])} |"
            )
        out += ["", "</details>", ""]

    if before:
        changed = []
        for path in sorted(set(files) | set(before_files)):
            new, old = files.get(path), before_files.get(path)
            if new is None:
                changed.append(f"| {code(path)} | {percent(old['lines']['percent'])} | removed | |")
            elif old is None:
                changed.append(f"| {code(path)} | new | {percent(new['lines']['percent'])} | |")
            elif change(new["lines"]["percent"], old["lines"]["percent"]) != "no change":
                changed.append(
                    f"| {code(path)} | {percent(old['lines']['percent'])} | {percent(new['lines']['percent'])} "
                    f"| {change(new['lines']['percent'], old['lines']['percent'])} |"
                )
        if changed:
            out += [f"<details><summary>New, removed and changed files, by lines ({len(changed)})</summary>", ""]
            out += ["| File | Before | Now | Change |", "| --- | ---: | ---: | ---: |"] + changed
            out += ["", "</details>", ""]
    return out


def coverage_report(now_dir, before_dir):
    out = [MARKER, "## Tests and coverage", ""]
    log = Path(now_dir) / "tests.log"
    if log.is_file():
        out += tests_report(log.read_text(encoding="utf-8", errors="replace"), " on Linux") + [""]
    now = load(now_dir)
    if now is None:
        problem = Path(now_dir) / "problem.txt"
        if problem.is_file():
            return out + [f"❌ **{problem.read_text(encoding='utf-8').strip()}**"]
        return out + ["❌ **Nothing was measured**, because the tests did not all pass or the run ended before them."]
    before = load(before_dir) if before_dir else None
    out += coverage_tables(now, before)
    if before_dir and before is None:
        out += ["The commit this is aimed at could not be measured, so there is nothing to compare with.", ""]
    return out


def main(arguments):
    # Windows would otherwise write in the system's code page, which
    # cannot take every name.
    sys.stdout.reconfigure(encoding="utf-8")
    match arguments:
        case ["tests", log]:
            print("\n".join(tests_report(Path(log).read_text(encoding="utf-8", errors="replace"))))
        case ["coverage", now]:
            print("\n".join(coverage_report(now, None)))
        case ["coverage", now, before]:
            print("\n".join(coverage_report(now, before)))
        case ["gate", now, before]:
            measured, base = load(now), load(before)
            if measured is None or base is None:
                print("::error::There is no measurement to compare.")
                return 1
            if fallen(measured[0], base[0]):
                old, new = base[0]["lines"], measured[0]["lines"]
                print(
                    "::error::The tests run a smaller share of the lines than before "
                    f"({old['covered']} of {old['count']} -> {new['covered']} of {new['count']})."
                )
                return 1
        case _:
            print(__doc__, file=sys.stderr)
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
