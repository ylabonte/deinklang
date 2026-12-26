#!/usr/bin/env python3
"""Turns what the test run and the coverage measurement leave behind into
a summary in Markdown, and decides whether the coverage has fallen.

    ci/report.py tests LOG
        The test run in LOG (the output of `cargo test`), as a table.

    ci/report.py coverage NOW [BEFORE]
        NOW and BEFORE are directories written by ci/coverage.sh. With
        BEFORE the summary compares the two.

    ci/report.py gate NOW BEFORE
        Fails if the tests run a smaller share of the lines than before.

Only the standard library is used, so it runs wherever Python does.
"""

import json
import re
import sys
from pathlib import Path

# The comment on a pull request starts with this, so that the next run
# finds it and replaces it instead of adding another.
MARKER = "<!-- deinklang: tests and coverage -->"

# What is measured, in the order it is shown. Branches are not among them:
# the compiler can only count them in its unstable builds. Regions are the
# nearest thing: the stretches of code between two points where the
# program can go one way or another, so a line with an untested `else` on
# it counts as run, but one of its regions does not.
KINDS = [
    ("lines", "Lines"),
    ("functions", "Functions"),
    ("regions", "Regions"),
]

# No fixed bar: only not less than before. A hundredth of a point is
# allowed for rounding.
TOLERANCE = 0.01

ESCAPES = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
RUNNING = re.compile(r"^\s*Running (.+?) \((.+)\)\s*$")
DOC_TESTS = re.compile(r"^\s*Doc-tests (\S+)\s*$")
RESULT = re.compile(
    r"^test result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"\d+ measured; \d+ filtered out; finished in ([0-9.]+)s"
)
FAILED = re.compile(r"^test (\S+) \.\.\. FAILED\s*$")


def test_runs(log):
    """The test programs of a run: name, passed, failed, ignored, seconds,
    and the names of the tests that failed."""
    runs = []
    name = None
    failures = []
    for line in log.splitlines():
        line = ESCAPES.sub("", line)
        if match := RUNNING.match(line):
            # "unittests src/lib.rs" or "tests/host.rs", and the path of
            # the program, whose file name starts with the crate's name.
            program = re.sub(r"-[0-9a-f]+(\.exe)?$", "", Path(match[2].replace("\\", "/")).name)
            name = f"{program}: {match[1].removeprefix('unittests ')}"
        elif match := DOC_TESTS.match(line):
            name = f"{match[1]}: examples in the documentation"
        elif match := FAILED.match(line):
            failures.append(match[1])
        elif match := RESULT.match(line):
            runs.append(
                {
                    "name": name or "tests",
                    "passed": int(match[1]),
                    "failed": int(match[2]),
                    "ignored": int(match[3]),
                    "seconds": float(match[4]),
                    "failures": failures,
                }
            )
            name = None
            failures = []
    return runs


def tests_summary(runs):
    passed = sum(run["passed"] for run in runs)
    failed = sum(run["failed"] for run in runs)
    ignored = sum(run["ignored"] for run in runs)
    line = f"**Tests:** {passed} passed, {failed} failed, {ignored} ignored"
    programs = sum(1 for run in runs if run["passed"] + run["failed"] + run["ignored"])
    return f"{line}, in {programs} test program{'' if programs == 1 else 's'}."


def tests_table(runs):
    out = [
        "| Test program | Passed | Failed | Ignored | Seconds |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for run in runs:
        if run["passed"] + run["failed"] + run["ignored"] == 0:
            continue
        out.append(
            f"| `{run['name']}` | {run['passed']} | {run['failed']} "
            f"| {run['ignored']} | {run['seconds']:.2f} |"
        )
    return out


def tests_report(log):
    runs = test_runs(log)
    if not runs:
        return ["**Tests:** the run did not get as far as running any."]
    out = [tests_summary(runs), ""]
    failures = [name for run in runs for name in run["failures"]]
    if failures:
        out += ["Failed:", ""] + [f"- `{name}`" for name in failures] + [""]
    out += ["<details><summary>Every test program</summary>", ""]
    out += tests_table(runs)
    out += ["", "</details>"]
    return out


def relative(filename):
    """Paths are absolute in the measurement and differ between the two
    trees; what follows the workspace's root is the same in both."""
    filename = filename.replace("\\", "/")
    at = filename.rfind("/crates/")
    return filename[at + 1 :] if at >= 0 else filename


def load(directory):
    data = json.loads((Path(directory) / "coverage.json").read_text())["data"][0]
    files = {relative(file["filename"]): file["summary"] for file in data["files"]}
    return data["totals"], files


def fallen(now, before):
    return now["lines"]["percent"] + TOLERANCE < before["lines"]["percent"]


def percent(value):
    return f"{value:.2f} %"


def change(now, before):
    difference = now - before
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


def coverage_report(now_dir, before_dir):
    totals, files = load(now_dir)
    before_totals, before_files = load(before_dir) if before_dir else (None, {})
    out = []

    if before_totals:
        out += [
            "| | Before | Now | Change | Run / all |",
            "| --- | ---: | ---: | ---: | ---: |",
        ]
    else:
        out += ["| | Now | Run / all |", "| --- | ---: | ---: |"]
    for kind, label in KINDS:
        now = totals[kind]
        counts = f"{now['covered']} / {now['count']}"
        if before_totals:
            before = before_totals[kind]["percent"]
            out.append(
                f"| {label} | {percent(before)} | {percent(now['percent'])} "
                f"| {change(now['percent'], before)} | {counts} |"
            )
        else:
            out.append(f"| {label} | {percent(now['percent'])} | {counts} |")
    out.append("")

    if before_totals and fallen(totals, before_totals):
        out.append(
            "❌ **The tests run a smaller share of the lines than before.** "
            "That is the one thing this check does not allow."
        )
    elif before_totals:
        out.append("✅ The share of lines the tests run has not fallen, which is what this check requires.")
    out += [
        "",
        "Lines are what the check goes by. Regions are finer: the stretches of code "
        "between two points where the program can go one way or another. Branches "
        "are not measured, because stable Rust cannot count them yet.",
        "",
    ]

    out += ["<details><summary>By crate</summary>", ""]
    out += ["| Crate | Lines | Lines not run | Functions | Regions |", "| --- | ---: | ---: | ---: | ---: |"]
    for crate, total in sorted(by_crate(files).items()):
        lines, functions, regions = (total[kind] for kind, _ in KINDS)
        out.append(
            f"| `{crate}` | {percent(share(*lines))} | {lines[1] - lines[0]} "
            f"| {percent(share(*functions))} | {percent(share(*regions))} |"
        )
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
                f"| `{path}` | {percent(lines['percent'])} | {lines['count'] - lines['covered']} "
                f"| {percent(regions['percent'])} |"
            )
        out += ["", "</details>", ""]

    if before_totals:
        changed = []
        for path in sorted(set(files) | set(before_files)):
            now, before = files.get(path), before_files.get(path)
            if now is None:
                changed.append(f"| `{path}` | {percent(before['lines']['percent'])} | removed | |")
            elif before is None:
                changed.append(f"| `{path}` | new | {percent(now['lines']['percent'])} | |")
            elif abs(now["lines"]["percent"] - before["lines"]["percent"]) >= 0.005:
                changed.append(
                    f"| `{path}` | {percent(before['lines']['percent'])} | {percent(now['lines']['percent'])} "
                    f"| {change(now['lines']['percent'], before['lines']['percent'])} |"
                )
        if changed:
            out += [f"<details><summary>Files whose share of lines changed ({len(changed)})</summary>", ""]
            out += ["| File | Before | Now | Change |", "| --- | ---: | ---: | ---: |"] + changed
            out += ["", "</details>", ""]

    log = Path(now_dir) / "tests.log"
    tests = tests_report(log.read_text(errors="replace")) if log.exists() else []
    return [MARKER, "## Tests and coverage", ""] + tests + [""] + out


def main(arguments):
    match arguments:
        case ["tests", log]:
            print("\n".join(tests_report(Path(log).read_text(errors="replace"))))
        case ["coverage", now]:
            print("\n".join(coverage_report(now, None)))
        case ["coverage", now, before]:
            print("\n".join(coverage_report(now, before)))
        case ["gate", now, before]:
            totals, _ = load(now)
            before_totals, _ = load(before)
            if fallen(totals, before_totals):
                print(
                    "::error::The tests run a smaller share of the lines than before "
                    f"({percent(before_totals['lines']['percent'])} -> {percent(totals['lines']['percent'])})."
                )
                return 1
        case _:
            print(__doc__, file=sys.stderr)
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
