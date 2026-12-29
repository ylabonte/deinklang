---
name: check
description: Runs the CI's checks for Deinklang locally in one go (format, clippy, clippy for the Windows target, the tests of the hook in .claude, tests, rustdoc, cargo-deny) and says what was not checked. Use before committing or pushing Rust changes, before opening a pull request or saying that a change is finished, after merging main into a branch, and after touching code under cfg(windows).
argument-hint: quick | full
---

Run the script in the tree that was changed. It checks the tree of the
current directory, which may be a worktree or another clone:

```sh
"${CLAUDE_SKILL_DIR}/check.sh" quick
```

- `quick` while working and before a commit: format, lints and the tests of
  the hook in `.claude`. `full` before a pull request and after taking `main`
  in: the tests of the program and the rest as well.
- The first build of a tree takes minutes. Run it in the background or with
  a long timeout, and no second cargo build beside it: they wait for each
  other in one tree and slow each other down in two.
- It stops at the first failure. Correct that at its source and run it again.
- For the lints of the Windows code it needs llvm-mingw, on `PATH` or named
  by `LLVM_MINGW`:
  [Windows code on Linux](../../../docs/development.md#windows-code-on-linux).
- Report the list `NOT CHECKED` as it is, also in the pull request, and never
  as passed. If Windows code changed and its lints are on that list, say so
  in particular: nothing here has compiled that code.
- When lines were added that no test runs, measure the
  [coverage](../../../docs/development.md#coverage) before the CI does.

What each job of the CI is for, and which are required:
[The checks of a pull request](../../../docs/development.md#the-checks-of-a-pull-request).
