---
paths:
  - "crates/deinklang-apo/**"
  - "crates/deinklang-apo-setup/**"
  - "crates/deinklang-windows/**"
  - "crates/deinklang/src/native/**"
  - "crates/deinklang/tests/command_line.rs"
  - "crates/deinklang-text/src/locale.rs"
  - "crates/deinklang-service/src/attach.rs"
  - "docs/windows-trial.md"
---

# The Windows effect and its setup

- After touching code under `cfg(windows)`, run the skill `check`.
- What to do in what order is decided outside `src/win`, behind the interfaces
  the tests have a stand-in for:
  [The Windows effect and its setup](../../docs/architecture.md#the-windows-effect-and-its-setup).
- After changing a message of the setup, search `docs/windows-trial.md` for the
  old wording.
- Before touching an exit code, the shared block's layout or the backup:
  [Versions of formats](../../docs/development.md#versions-of-formats).
- Before writing a test that reads a file of the repository:
  [Traps](../../docs/development.md#traps).
