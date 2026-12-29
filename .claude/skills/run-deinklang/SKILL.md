---
name: run-deinklang
description: How to see Deinklang at work without starting it on the user's microphone. Use when asked to run, start, launch, try, demo or screenshot the program or its window, to verify a change in the real app, and after every change to what the window shows (app.rs, panels.rs, widgets.rs, theme.rs, wizard.rs, spectrum.rs, or a text).
---

Do not start the program, neither by `cargo run` nor from `target`: the
window, `service` and `headless` take over the user's microphone, service
and settings. If the user asks for the real program in so many words, look
for a running instance first, say what it would replace, and let them decide.

## The window

1. Delete `target/preview`, so that no old picture is taken for a new one,
   and draw the views with the command for the
   [pictures of the window](../../../CLAUDE.md#commands). It needs a graphics
   adapter. Without one, say that nobody has looked at the change.
2. Open the pictures of the views you changed with the Read tool. There are
   several hundred, named after the view, the language and the size:
   `simple-de.png`, `simple-de-laptop.png`, `simple-de-small.png`. Look at
   both languages, and at `-small` first, where room is tightest.
3. Look for text that is cut off or crowded, for controls out of line, and
   for anything that does not look like the rest of the window.
4. If your change has a state that is on no picture, enter it in
   [`preview.rs`](../../../docs/development.md#what-the-tests-cover) and draw
   again.

## Everything else

- What a command prints or does: a test with `Sandbox`
  (`crates/deinklang/tests/command_line.rs`).
- How the chain changes a recording: `Sandbox::process` in the same file, on
  a signal the test makes.
- Sound, devices and the service: a test with the private PipeWire
  (`crates/deinklang/tests/sound_system/session.rs`).
- Windows: only in a virtual machine
  ([the sheet for a trial](../../../docs/windows-trial.md)).
