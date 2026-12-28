#!/usr/bin/env python3
"""Runs the tests of a test program each in a process of its own, on a
processor of its own. For the coverage measurement (ci/coverage.sh sets it
as cargo's runner, which calls it as `ci/apart.py PROGRAM [ARGUMENT...]`).

Why: measured code counts every stretch it runs in memory that all threads
of a process share. Threads that run the same code at the same time then
wait for each other's writes most of the time; the tests of the voice chain
took more than twice the processor time side by side that they take apart.
The same tests run, and the same lines are counted. A process that may use
one processor only also starts one thread where a test would start several.

Only for the packages below, whose tests do nothing but calculate. Every
other program is started as if this script were not there.

What it prints is what the test program would print, as far as
ci/report.py reads it. Needs Linux.
"""

import os
import queue
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

PACKAGES = {"deinklang-dsp", "deinklang-apo"}

ONE = re.compile(r"^test result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored; ", re.MULTILINE)


def names(program, *arguments):
    """The tests in a program, as it lists them itself."""
    listed = subprocess.run(
        [program, "--list", "--format", "terse", *arguments],
        check=True, stdout=subprocess.PIPE, text=True,
    ).stdout
    return [line.removesuffix(": test") for line in listed.splitlines() if line.endswith(": test")]


def main(program, *arguments):
    # Arguments choose tests or change what is printed; the program knows
    # best what they mean.
    if os.environ.get("CARGO_PKG_NAME") not in PACKAGES or arguments:
        os.execv(program, [program, *arguments])

    started = time.monotonic()
    ignored = set(names(program, "--ignored"))
    tests = [name for name in names(program) if name not in ignored]
    processors = queue.SimpleQueue()
    usable = sorted(os.sched_getaffinity(0))
    for processor in usable:
        processors.put(processor)

    def run(name):
        processor = processors.get()
        try:
            # taskset instead of a function between fork and exec, which
            # is not safe where there are threads.
            done = subprocess.run(
                ["taskset", "--cpu-list", str(processor), program, "--exact", name],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace",
            )
        finally:
            processors.put(processor)
        # It has to say that it ran this one test: a name that matches
        # nothing is a success for a test program.
        result = ONE.search(done.stdout)
        passed = done.returncode == 0 and result is not None and result.groups() == ("1", "0", "0")
        return name, passed, done

    failed = 0
    with ThreadPoolExecutor(len(usable)) as pool:
        for name, passed, done in pool.map(run, tests):
            print(f"test {name} ... {'ok' if passed else 'FAILED'}", flush=True)
            if not passed:
                failed += 1
                # Without the lines above that already say so.
                for line in done.stdout.splitlines():
                    if not line.startswith(("test ", "running ")):
                        print(line)
                print(f"(the process of this test ended with {done.returncode})", flush=True)
    print(
        f"\ntest result: {'FAILED' if failed else 'ok'}. {len(tests) - failed} passed; {failed} failed; "
        f"{len(ignored)} ignored; 0 measured; 0 filtered out; finished in {time.monotonic() - started:.2f}s\n",
        flush=True,
    )
    return 101 if failed else 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
