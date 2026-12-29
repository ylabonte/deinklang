# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Deinklang makes a microphone sound good in voice chats: one voice chain, on
Linux behind a virtual microphone (PipeWire, a background service, an egui
window), on Windows as an audio effect on the real microphone (an APO and
its setup tool). It is a Rust workspace.

Read before a larger change:

- [docs/architecture.md](docs/architecture.md): how the crates fit together,
  how audio and settings flow, and **where a change belongs**.
- [docs/development.md](docs/development.md): the CI's jobs, tests and their
  traps, texts, format versions, dependencies, how a change gets in.
- [README.md](README.md): what users are promised, with the known limits.
- The `//!` text at the head of the module you touch. It has the reasons and
  the formats, and is kept up to date with the code.

## Commands

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- --deny warnings
cargo test --workspace --locked
# one crate
cargo test --locked -p deinklang-text
# one test
cargo test --locked -p deinklang-text --lib \
    tests::the_first_language_there_is_wins -- --exact
# pictures of the window
cargo test --locked -p deinklang --bin deinklang render_views -- --ignored
```

- What has to be installed: [Setting up](docs/development.md#setting-up).
- The tests are safe to run in a user's session: those of the sound system
  start a PipeWire of their own.
- Look at the pictures, in `target/preview`, after a change to the window.
- Green on Linux says nothing about code under `cfg(windows)`, which is not
  even compiled there. After touching it, run
  [clippy for the Windows target](docs/development.md#windows-code-on-linux).

In `.claude`: the skill `check` runs the format and the lints, those for
Windows too where llvm-mingw is there, in its full form also the tests, and
says what was not checked. `run-deinklang` shows the window without starting
the program, and the agent `reviewer` does the review a change needs. A hook
formats each Rust file you edit, and `rules` load with the files they are
about. More: [For agents](docs/development.md#for-agents).

## The big picture

- `deinklang-dsp` (the chain) is called by `deinklang-engine` (Linux),
  `deinklang-apo` (Windows) and `deinklang process`. A change to it reaches
  all three.
- `deinklang-service` holds the settings and the state. The window
  (`deinklang`) is a client of it and does not know whether the service is
  another process or its own.
- `Config::effective_settings()` is the only source of what the chain runs
  with. Going around it skips the stage switches and the limits.
- On Windows, setup and effect meet only in the shared block
  (`deinklang-windows`). How far the window is there:
  [What runs where](docs/architecture.md#what-runs-where).
- A new parameter of the chain touches several crates, and the compiler does
  not name every place: [the list](docs/architecture.md#where-a-change-belongs).

## Rules

**Code**

- Implement a thing once, in the shared part. Only what is truly specific to
  a system goes behind a platform layer, because Linux, Windows and later
  macOS are to offer the same features.
- On the audio path (the chain, the engine's callback, the effect inside the
  Windows audio engine): no allocation, lock, system call, panic or loop
  without a bound. A slip there is a drop-out, or takes down the sound of
  the whole machine.
- Whatever is read from the shared block or the service's socket is hostile
  input: other programs can write there.
- Raise a format's version when a program of another version would get the
  change wrong, for the shared block with every change of its layout:
  [when, and what belongs to it](docs/development.md#versions-of-formats).
- Fix warnings at their source, whether from the compiler, clippy, rustdoc,
  a build tool or at run time. "It was there before" is no reason. There are
  two exceptions: a maintained dependency whose fix has to be waited for
  (link the upstream issue if there is one, never file one only to have a
  link, and replace a dependency nobody maintains), and a warning accepted
  on purpose, for a lasting reason that is written next to it.
- A new dependency has to pass `deny.toml`, which a required check holds, and
  `ci/licences.py`, which runs only while the Windows package is built. That
  job is not required, so look at it. Take security updates at once, others
  after looking at what they change in `Cargo.lock`.

**Window and words**

- Anything new in the window looks finished in its first version, in the
  style of the rest (`theme.rs`, `widgets.rs`) and not of a default toolkit.
- Every text a user of the window or the command line sees is in the message
  table, in English and German. The Windows setup tool and what only the
  log gets are in English on purpose.
- Documentation and messages promise no more than the code does. Limits are
  written down, in the README under "Known limits" and "Good to know".

**Tests**

- Cover every change with tests; the coverage the CI measures must not fall.
  It is measured on Linux, so code that exists only on Windows is not in it.
- A test has to fail when the thing it is named after is broken. Reviewers
  break the code to see whether it does.

**Safety of the machine you work on**

- Do not run the program, or audio experiments of your own, against the
  user's session: it would take over their microphone, service and settings.
  Look for a running instance first, and use throwaway XDG directories and a
  private sound server, as the [test helpers](docs/development.md#setting-up) do.
- Try Windows behaviour in a virtual machine before saying that it works.
  Say plainly what was not tried.
- Remove build output and temporary copies when you are done: the builds for
  tests, coverage and Windows each keep their own, many gigabytes together.

**Getting a change in**

- Never push to `main` and never force-push. Work goes through a pull
  request, merged only with its required checks green and up to date with
  `main`: [the steps](docs/development.md#how-a-change-gets-in).
- The final state is reviewed by an agent or a person who did not write it.
  A reviewer never writes into the tree under review, but works on a copy.
- Do not add planning or analysis documents. The order of work is
  [issue 22](https://github.com/ylabonte/deinklang/issues/22), the steps for
  Windows are the checklist in
  [a comment on issue 9](https://github.com/ylabonte/deinklang/issues/9#issuecomment-8139740682).

## Language and style

Code, comments, commits and documentation are in English, in plain and
complete sentences that give the reason and what would go wrong otherwise. A
comment from `deinklang-service`: "A change is on disk no later than this
long after it was made." Test names are such sentences too:
`nothing_old_is_heard_when_a_stage_comes_back`.
