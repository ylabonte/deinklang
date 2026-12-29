---
paths:
  - "crates/deinklang-dsp/src/**/*.rs"
  - "crates/deinklang-engine/src/**/*.rs"
  - "crates/deinklang-apo/src/**/*.rs"
  - "crates/deinklang-windows/src/block.rs"
  - "crates/deinklang-windows/src/instance.rs"
  - "crates/deinklang-windows/src/wire.rs"
---

# Code the audio thread may reach

Which functions that are, and what they must not do:
[On the audio path](../../docs/architecture.md#the-voice-chain).

- After a change to the chain or the shared block, run
  `cargo test --locked -p deinklang-dsp -p deinklang-engine -p deinklang-apo -p deinklang-windows`:
  the first alone [does not see allocations](../../docs/development.md#traps).
- Other programs write to the shared block at any moment, also between two
  reads of one word. Every retry there has a bound (`READ_ATTEMPTS` in
  `block.rs`, `TRIES` in `instance.rs`). `fetch_max` has none, so nothing uses
  it on the block. The engine may: its meters are in its own memory, which
  no other program writes.
- Added a stage to the chain, or state to one? `VoiceChain::restart` has to
  forget it: [A new stage](../../docs/architecture.md#where-a-change-belongs).
- Changed when the effect says `State::Chain`? `com.rs` hands on the end of the
  chain's sound by it:
  [the effect](../../docs/architecture.md#the-windows-effect-and-its-setup).
- Changed the leveller? Look at the
  [figures in the README](../../README.md#speaking-from-further-away).
- Renamed a test of `leveller_in_chain.rs`? See whether `ci.yml`
  [names it](../../docs/development.md#running-tests).
