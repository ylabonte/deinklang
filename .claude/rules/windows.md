---
paths:
  - "crates/deinklang-apo/**"
  - "crates/deinklang-apo-setup/**"
  - "crates/deinklang-effect/**"
  - "crates/deinklang-windows/**"
  - "crates/deinklang-service/src/host/**"
  - "crates/deinklang/src/native/**"
  - "crates/deinklang/tests/command_line.rs"
  - "crates/deinklang-text/src/locale.rs"
  - "crates/deinklang-service/src/attach.rs"
  - "docs/windows-trial.md"
  - "ci/vm/**"
---

# The Windows effect, its setup, and the service's layer for Windows

- After touching code under `cfg(windows)`, run the skill `check`.
- What to do in what order is decided outside `src/win`, behind the interfaces
  the tests have a stand-in for:
  [The Windows effect and its setup](../../docs/architecture.md#the-windows-effect-and-its-setup).
- The service's audio side for Windows decides in plain code and asks Windows
  only through `Senses`, which may not wait: the window is drawn on the thread
  that asks. `win.rs` answers and decides nothing, because no other system
  compiles it and its coverage is not measured. A new state goes into the table in `state.rs`, with its row in the
  tests:
  [The audio side for Windows](../../docs/architecture.md#the-audio-side-for-windows).
- What a host of the service has to do on every system is tested in
  `host/contract.rs`, once for all of them. Only what one system has is
  tested in its own file.
- Changed who may open the service's pipe (`Pipe::new` in `host/windows.rs`)?
  Programs of the version before are strangers then, and `SECURITY.md` says
  who is let in.
- What needs a real microphone is tried in the virtual machine with
  `ci/vm/windows-trial.ps1`, never on a computer somebody uses.
- What the window and the setup say to each other is decided in `helper.rs` and
  `progress.rs` of `deinklang-apo-setup`, and tested on every system.
- Without administrator rights, read what the setup keeps in its directory
  only through `Place` (`place.rs` there): it looks first whose the directory
  and the file are. What it returns is hostile input all the same. A command of
  the setup gets the paths there from `Paths` (`paths.rs`) after the same look.
- After changing a message of the setup, search `docs/windows-trial.md` for the
  old wording.
- Before touching an exit code, the shared block's layout or the backup:
  [Versions of formats](../../docs/development.md#versions-of-formats).
- Before writing a test that reads a file of the repository:
  [Traps](../../docs/development.md#traps).
