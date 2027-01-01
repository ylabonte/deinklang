# Development

How to build, check and change Deinklang. How it is put together is in
[architecture.md](architecture.md), how to use it in the
[README](../README.md). The rules a change is held to are in
[CLAUDE.md](../CLAUDE.md); they are written for coding agents and hold for
people as well.

## Setting up

On Debian and Ubuntu, what the CI installs:

```sh
sudo apt install libpipewire-0.3-dev libclang-dev pkg-config pipewire-bin
```

The first three are for building, `pipewire-bin` for the tests of the sound
system. The compiler comes with [rustup](https://rustup.rs), in the version
of `rust-toolchain.toml`. The scripts in `ci` need Python 3.10 or later.

Building and starting the program is in the README, for
[Linux](../README.md#building-and-running) and for
[Windows](../README.md#building). A development build is optimised as well
(`opt-level = 2`), because sound in real time is unusable without it.

A program that is started by hand uses your configuration, your service and
your microphone. To try something without them, write a test that uses
`Sandbox` (`crates/deinklang/tests/command_line.rs`) or the private sound
system (`crates/deinklang/tests/sound_system/session.rs`).

## The checks of a pull request

`.github/workflows/ci.yml` has them, with the reasons for each step. The
first four have to be green before anything gets to `main`:

| Job | The same locally |
| --- | --- |
| Format, lints, tests | The first three commands in [CLAUDE.md](../CLAUDE.md#commands) |
| Windows audio effect | Only the lints, see [below](#windows-code-on-linux) |
| Licences and advisories | `cargo deny --locked check` (needs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny); the CI takes the version its action brings) |
| Coverage must not fall | See [below](#coverage) |
| Windows package | `LLVM_MINGW=/path/to/llvm-mingw ci/build-windows.sh`, see [below](#windows-code-on-linux) |
| Windows package on Windows | None |

* GitHub knows the required jobs by their names. Whoever renames one has to
  change the rules of `main` as well.
* The two jobs for the package are not required, so a pull request can be
  merged while they are red. Look at them.
* GitHub's code scanning reports on a pull request too. It is set up in the
  repository's settings, not in `ci.yml`, and is not required either.
* The builds, lints and tests run with `--locked`: a changed `Cargo.toml`
  needs its `Cargo.lock` in the same commit.
* No job builds the documentation comments. After changing links in them:
  `RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps --locked`.

As a rough measure, on a fast machine the whole test run takes one to two
minutes and the coverage about four. In the CI the Windows audio effect usually
takes longest.

A last job, which checks nothing, leaves a summary as a comment on the pull
request and keeps it up to date: how many tests passed and failed on Linux,
by test program, and the share of lines, functions and regions the tests
run, before and now; the same by crate; and the files with lines that are
not run or whose share changed. The Windows tests have their summary on the
page of the run, and pull requests from forks and from Dependabot get all of
it there only.

## Running tests

The commands for everything, one crate and one test are in
[CLAUDE.md](../CLAUDE.md#commands). One test is named by its whole path.
More of them:

```sh
# the paths of all tests of a crate
cargo test --locked -p deinklang-text --lib -- --list
# every test with "leveller" in its path
cargo test --locked -p deinklang-dsp --lib leveller
# a test program of its own, from the tests directory of a crate
cargo test --locked -p deinklang --test sound_system
```

cargo stops after the first test program with a failure; `--no-fail-fast`
shows the others too.

Some tests do not run everywhere:

* `render_views` draws pictures and needs a graphics adapter
  ([below](#pictures-of-the-window)).
* The tests in `crates/deinklang-windows/tests/directory.rs` need Windows
  and administrator rights. A new test that needs those belongs there: the
  CI runs that file, with `--test directory -- --ignored`.
* The three longest tests of the voice chain, in
  `crates/deinklang-dsp/src/leveller_in_chain.rs`, are left out on Windows,
  where they would hear the same code as on Linux. `ci.yml` names them, so
  a new name has to be entered there too.
* The setup's own tests run once on Windows, without a library inside. With
  the optimised one inside, the CI runs only the test that looks at it, in
  `crates/deinklang-apo-setup/src/library.rs`. `ci.yml` names that one too,
  and fails if it did not run.

### What the tests cover

**The voice chain** is heard with generated signals and fixed seeds; there
are no recordings. Most figures on the leveller in the README are printed by
tests; the command, and which figures are not, are
[there](../README.md#speaking-from-further-away). No test compares them with
the README: after a change to the leveller, look.

**Switching the Windows effect** while somebody records is tested everywhere,
in `crates/deinklang-apo/tests/switching.rs`: two channels with different
tones, in which a jump, a cut-off end or a channel in the wrong place is seen.
How it sounds with a voice in a real recording is not tested.

**The window** is tested without a display. Two of its tests look at every
view in both languages: one draws them with all texts from the table marked
and fails on a word or a number that is not (it was written into the
interface code, or handed to a message as a word), the other goes through
the scenes the pictures are taken of and fails when a text is cut off,
overlaps another, stands too close to one or does not fit its control. The
views are listed in `crates/deinklang/src/preview.rs` (`views`,
`views_in_place`, and `lists` for what opens from the top bar). A new state
of the window that is not entered there is seen by neither.

**The service and its protocol** are tested without a sound system: on
connections in memory, with an audio side that plays a script. So is the
window on a line to such a service. What every system has to do alike is
written down once as tests, in `crates/deinklang-service/src/host/contract.rs`.
They run on the stand-in in memory, on sockets on Linux and on pipes on
Windows, and a new platform layer runs them too. What only Linux has is tested
on sockets in a temporary directory, their permissions included, and
`crates/deinklang/tests/command_line.rs` runs `service`, `status` and `quit`
as the programs they are, with a runtime directory of their own and no
sound.

**The audio side** (`crates/deinklang/tests/sound_system`) starts a PipeWire
server of its own for every test, with generated tones as microphones. The
PipeWire you are logged in to is neither needed nor touched.

**Windows.** Everything is also built, linted and tested on Windows, but for
the three tests named above and what is Linux's own: its platform layers, the
tests of the sound system, and in `command_line.rs` those of the service and a
few others. A test loads the built library, the debug build and the release
build, and drives it the way the audio engine does, on its own and as a part
of another object, once through the `windows` crate and once through slot
numbers taken from Microsoft's headers; two processes exchange settings,
meters and measured frames through the shared block; and the setup's
directory is checked for what it accepts and its lock for who can take it.
The library of the package, which is built on Linux, is loaded and driven the
same way, and the setup of the package is checked for carrying that very
file. The setup's decisions are tested everywhere against a machine in
memory: every single change it makes is let fail once, and the program ended
before every one. How the window has the setup work is tested
everywhere too, against a Windows that plays a script, down to a setup that is
killed or leaves the machine without sound. Attaching to a real microphone is
not tested automatically, nor is the question for administrator rights or what
happens when somebody logs off; that is tried in a virtual machine. What the
window makes of it is tested with a setup that plays a script (`Scripted` in
`attach.rs` of `crates/deinklang-service`): every outcome in every state, and
every button. To have the setup work without the window there is a program:

```sh
cargo build --release --locked -p deinklang-apo-setup --example for_window
```

It takes the path of the setup and what to do (its head has the forms), and
prints the stages and the outcome. It changes the machine, as the setup does.

**The audio side for Windows** (`crates/deinklang-effect`) is tested everywhere
as well, on a machine the tests make up and a shared block in memory: every row
of the table that says how it is doing, everything the setup's backup can say,
who may write, what is written at the end, and on which thread what is asked.
The backups are written by the setup's own code. What Windows itself answers
(`win.rs`) is tested on Windows only: that a thread like the window's gets to
know the machine, and that the audio API refuses a microphone that is not there
with words. The computers of the CI have no microphone, so no recording is
opened there.

**What only a machine with a microphone shows** is in
`ci/vm/windows-trial.ps1`, for a virtual machine: attaching from the window
(somebody has to answer Windows' question), the window with its
controls and a calibration, replacing the effect under it, a second start, what
closing, quitting and logging off leave behind, and removing, again from the
window. A part of its own, `-Part Slots`, needs nobody: it installs, replaces and
removes in each of the four slots, with the setup's self-test in between. No job
runs it.
Run it with the files of the package before a change to any of that is merged.
Its head says how, why never on a computer somebody uses, and what it leaves to
be tried by hand, among others what the window costs in silence and behind a
locked screen, and quick turns of the controls. The words it looks for
are held against the window's (`explain.rs`) and those of the setup's `status`
(`report.rs`) by a test in each.

**The sheet for a trial**, `docs/windows-trial.md`, is held against the
setup's own words by `crates/deinklang-apo-setup/tests/trial_sheet.rs`: the
commands, the self-test's output, the names of slots, registry values and
directories, and how most of the messages it quotes begin. A test in
`install.rs` holds what the sheet says follows when an ordinary recording
fails the self-test. Of what it quotes of `status` the tests hold only a part,
and nothing of the advice it gives with a message. That the window and the setup
give the same advice about an installation that is not whole is held by
`advice.rs` next to it.

**The language.** Windows has no variables for the language as Linux has.
So that a test, or you, can run the program in another one than the
system's, it takes `DEINKLANG_SYSTEM_LANGUAGES` (language tags such as
`de-AT,en`, the most wanted first) for what the system would answer, on
every system.

### Traps

* A checkout on Windows ends lines in its own way. A test that reads a file
  of the repository goes by `lines()` and does not look for a line feed.
* A busy machine is slow. A test does not ask for a time, but compares: with
  and without, best of several rounds (`what_the_stage_costs` in
  `leveller_in_chain.rs`).
* Tests of `deinklang-dsp` and `deinklang-apo` run each in a process of its
  own while the coverage is measured (`ci/apart.py`), on one processor. They
  must not count on what another test has set up.
* Whether something allocates on the audio path is only seen by the tests of
  `deinklang-engine` and `deinklang-apo`. Run them after a change to
  `deinklang-dsp`.
* Tests that open a socket need a short `TMPDIR`: the path of a socket has
  to stay below 108 bytes. In a deep directory most tests of the sound system
  fail and point to `pipewire-bin`, which is not what is missing. The tests of
  the service in `crates/deinklang/tests/command_line.rs` and those of
  `crates/deinklang-service/src/host/linux.rs` fail there as well, with "path
  must be shorter than SUN_LEN".

### Pictures of the window

`render_views` ([the command](../CLAUDE.md#commands)) draws every view in
both languages and three sizes to `target/preview`. The CI draws them on
Windows and keeps them with the run (`views-on-windows`).

The icon is held against its drawing by a test, which leaves the file as it
should be in `target/icon`, with a picture of every size: after a change to
the drawing, look at them and copy the file from there to
`crates/deinklang/assets`.

## Coverage

A pull request may not lower the share of lines the tests run. There is no
fixed bar: it is measured against the commit it is aimed at. The run on
`main` keeps its measurement of that commit for this; where there is none,
the pull request's run makes it. Two lines are allowed for, because a few
lines in the audio threads run or do not run depending on timing.

What the numbers are a share of: the code that is compiled on Linux, the
unit tests inside the source files included; code that exists only on
Windows is not part of them. Lines are what the check goes by. Regions are
the stretches of code between two points where the program can go one way or
another, so a line can count as run although one of its regions was not;
they stand in for branches, which stable Rust cannot count yet.

To get the summary locally, without the comparison
([cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) required, in
the version `ci.yml` names):

```sh
ci/coverage.sh /tmp/coverage && ci/report.py coverage /tmp/coverage
```

If a test fails, nothing is measured.

## Windows code on Linux

`cargo test` and `cargo clippy` on Linux leave out everything under
`cfg(windows)`; they do not even compile it. With
[llvm-mingw](https://github.com/mstorsjo/llvm-mingw) unpacked somewhere (the
UCRT build for Linux, in the version `ci.yml` names), the lints can be had
without Windows:

```sh
rustup target add x86_64-pc-windows-gnullvm
PATH="/path/to/llvm-mingw/bin:$PATH" cargo clippy --workspace --all-targets \
    --locked --target x86_64-pc-windows-gnullvm -- --deny warnings
```

The lints do not run anything. Whether the code does what it should is seen on
Windows, where the CI runs the lints once more and the tests, with Microsoft's
linker: for the service's layer (`host/windows.rs`) the tests every host has to
pass, and its own, on real pipes. The package is linked with llvm-mingw, which
is why its library is loaded on Windows once more.

If you have [Wine](https://www.winehq.org), it can give a first impression of
the service's layer. This is optional, no check uses it, and it proves nothing
about Windows. Build the tests with the command above, but with `cargo test
--package deinklang-service --lib --no-run` in place of `cargo clippy
--workspace --all-targets` and without what follows the target, and start the
program it names with the argument `host::` in a `WINEPREFIX` of its own. Wine
9 does not hold programs to integrity levels, nor to what a client allows
whoever listens, so these tests fail there with the code as it should be:

* `a_program_below_the_ordinary_level_is_not_let_in`
* `a_program_below_the_ordinary_level_cannot_even_take_up_room`
* `whoever_listens_learns_who_a_client_is_and_cannot_act_in_its_name`
* `somebody_else_is_not_let_in`, now and then

`ci/build-windows.sh` builds the package into `dist/windows` and the library
alone into `dist/windows-library`, and deletes both folders first; what comes
out is in the [README](../README.md#building). Three of its checks tend to be
met by accident:

* It fails if a path of your home directory is left in a file. A
  `CARGO_TARGET_DIR` that is in your home directory but outside the
  repository can cause that, and so can any other file in `dist`, because
  all of it is searched.
* `ci/check-windows.py` has a list of the libraries each file may need. For
  the setup that is a matter of safety, because it runs as administrator
  from a folder the user can write.
* `ci/licences.py` copies the README's section "Third-party material" into
  the package, by its heading. It has to keep that name.

## Texts

To add a text of the window or the command line, add a message with its
English and German wording to `crates/deinklang-text/src/messages.rs` and
say it with `Texts::say`. A message that lacks a language, or a wording
whose placeholders do not match, does not build. The tone, and which space
stands between a number and its unit, are at the head of that file. If a new
state of the window shows it, enter the state in `preview.rs`. In the crate
`deinklang` clippy refuses `println!` and `eprintln!`: a command writes to
the output it is handed.

To add a language, add it to the list of languages in
`crates/deinklang-text/src/lib.rs` and follow the compiler.

## Versions of formats

Programs of different versions meet in three places. Each has a number of
its own, apart from the version of the program:

| Format | Number | When it is raised |
| --- | --- | --- |
| The line between window and service | `PROTOCOL` in `crates/deinklang-service/src/wire.rs` | Said there under "Growing"; among others with every new key of the configuration |
| The shared block of the Windows effect | `VERSION` in `crates/deinklang-windows/src/block.rs` | With every change of the layout: the order or number of the settings' words, a new meter or counter, a word that comes to mean something else |
| The backup of the Windows setup | `VERSION` in `crates/deinklang-apo-setup/src/journal.rs` | When the format of the file changes; an older setup refuses a higher number, and so does the service's audio side, which reads the file too (`crates/deinklang-effect/src/installation.rs`) |

The version of the program, in the root `Cargo.toml` and in every
`Cargo.toml` under `crates` that names another crate of the workspace, goes up
before a package is handed out. The setup tells by it alone that what is
installed is newer (`is_newer` in `crates/deinklang-apo-setup/src/replace.rs`):
with the same number, an older package started by mistake would offer an update
and put the older effect in.

The service's pipe on Windows has no number, but who may open it has to be
exactly the same for both ends (`Pipe::new` in
`crates/deinklang-service/src/host/windows.rs`). After a change there, programs
of the versions before and after it take each other for strangers.

The configuration file, `config.toml`, has no number. A new key needs a
default, so that older files load, and an older program ignores the key and
drops it when it saves.

A test notices a new key of the configuration, but not that a key has come
to mean something else.

With the version of the block change:

* `BLOCK_FILE` in `crates/deinklang-windows/src/identity.rs`, which carries
  the number so that the block of the older effect is left alone, and the
  file's name in `docs/windows-trial.md`. Tests hold both.
* `crates/deinklang-windows/src/older.rs`: it has to learn the layout that was
  today's until then, for the settings, the mode and the count of blocks of
  audio. Otherwise `install` loses mode and settings of the effect it replaces,
  and cannot see an older one run that it puts back. No test notices.
* `meanwhile` in `crates/deinklang-apo-setup/src/shared_block.rs`: what an
  effect without its block does, by version. It says of every older one that
  it turns the microphone down, which is right for versions 1 and 2 only.
* The tests that have a version as a number: those of the setup that take
  `shared-4.bin` for the block of a later version, and two in
  `crates/deinklang-windows/src/block.rs` (the versions that are refused, and
  the documented layout). They fail until they are changed.
* The example at the head of `crates/deinklang-apo-setup/src/journal.rs`. No
  test looks at it.

The exit codes of the setup
(`crates/deinklang-apo-setup/src/exit_code.rs`) are read by the setup that
started itself anew with administrator rights, and by what starts it for
the window (`helper.rs` next to it): they never change, and new ones are added
at the end. 4 and 5 (the effect ran in no slot) have become narrower instead:
until 21 to 23 were added, they also stood for an effect that ran and shut some
programs out, and for a search that was given up because it took too long. The
window and the setup come in one package, so nobody reads the codes of another
version; a reader that did would take the new ones for a setup that was ended,
and look at the machine. 24 is for a setup that a rule of Windows kept from
starting, 25 for one that did not start for any other reason. The setup itself
never ends with either: they are there so that every outcome has a number and
nobody gives these another meaning. A code says what came of the new
installation only. Whether an older one is gone or kept is in the backup: see
`in_the_first_terminal` in `report.rs`.

The file in which a setup says how far it is, `progress.toml`
(`crates/deinklang-apo-setup/src/progress.rs`), has no number either: whoever
reads it takes what it does not understand for no news.

## Dependencies and licences

`deny.toml` says which licences may come in and which advisories are
accepted for now, each with its reason and what it waits for.
`ci/licences.py` collects the licence texts for the Windows package. It
fails if a crate brings none along and may not be used under one of those in
`ci/licence-texts`. `ci/build-windows.sh` runs it, so in the CI it is a part
of the job "Windows package", which is not required: a dependency without a
licence text can be merged with every required check green. A comment in the
`Cargo.toml` says why a dependency is there where that is not plain.

Dependencies are kept up to date by Dependabot (`.github/dependabot.yml`):
once a week it proposes newer crates (also the ones that only come in
through others), actions and the Rust toolchain as pull requests. For crates
it aims for versions that have been out for a week (major ones two weeks),
for actions two days; a new toolchain is proposed as soon as it is out,
because Dependabot cannot tell how old it is. The lock file in a pull
request for crates can still hold younger releases, so the release dates of
everything that changes are looked at before merging. Fixes for known
vulnerabilities in crates come at once; the actions, pinned by commit, get
theirs with the weekly run, which is why they wait less.

Moved by hand are cargo-llvm-cov, llvm-mingw with its checksum and the runner
images (all in `ci.yml`), and larger steps of `winit` and `wgpu`, which
follow `eframe`.

## How a change gets in

1. A branch from `main`, named after its topic (`calibration-frames`).
2. Commits whose subject says what is so now, often with the area in front
   ("Setup: an interrupted replacement says what it is"), and whose text
   says in prose what was wrong and why it is so now.
3. A pull request that says what it does, what was checked, and what was
   not.
4. The independent review [CLAUDE.md](../CLAUDE.md#rules) asks for.
5. The required checks green, every review thread resolved, and the branch
   up to date with `main`: after another pull request was merged, take
   `main` in and let the checks run again.

## For agents

What is in `.claude` is for [Claude Code](https://code.claude.com/docs/en/overview).
The skills and the agent say themselves what they are for, and the rules in
`.claude/rules` load with the files they are about. People can use the
script of the skill `check` too: `.claude/skills/check/check.sh quick`, or
`full`. Its commands are copies of those in `ci.yml`, but for the lints for
the Windows target, the documentation comments and the tests of the hook, so
whoever changes one there changes it here.

After an edit of a Rust file, the hook `format-rust.py` formats that file
and no other. Changes made by a shell command are not formatted. The hook
needs Python 3 under the name `python3`. Without it edits go through
unformatted, though Claude Code may report an error each time.
`settings.json` starts the hook through a line of Python that looks first
whether the script is there. Without that line, a branch that lacks the
script would bring an error message after every edit. The script is looked
for under `${CLAUDE_PROJECT_DIR}`, the directory the session was started in.
In a session started somewhere else, above the repository for instance, it
may not be found, also once the session works in the tree, and edits are
then not formatted: run `cargo fmt --all` yourself, or start the session at
the top of the repository.

`main` is protected by GitHub's rules for it, which let nothing in but a pull
request with its required checks green, and no forced push. The deny rules for
forced pushes in `settings.json` are a reminder and no wall: they match only
the text of a command.

The agent `reviewer` keeps to its copy because it is told to, not because
something stops it. That nobody starts the program against the user's session
is left to the rule in [CLAUDE.md](../CLAUDE.md#rules): a command does not
show reliably whether it would.

`check.sh` runs the tests of the hook, in both forms; the CI does not. Run
them after a change to the hook or to `settings.json`:

```sh
python3 .claude/hooks/tests/test_format_rust.py
```

What is for one person only goes into `.claude/settings.local.json` and
`CLAUDE.local.md`, which git ignores.
