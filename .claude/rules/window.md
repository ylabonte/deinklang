---
paths:
  - "crates/deinklang/src/**/*.rs"
  - "crates/deinklang-text/src/**/*.rs"
---

# The window and its texts

- Enter every new state of the window in `crates/deinklang/src/preview.rs`:
  [what the tests cover](../../docs/development.md#what-the-tests-cover).
- After a change to what is shown, look at the pictures: skill
  `run-deinklang`.
- A test on a text looks at what is on display. The text before it was
  shortened passes at any length.
- How to add a text, and which space goes in front of a unit:
  [Texts](../../docs/development.md#texts).
