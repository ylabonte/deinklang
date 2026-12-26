# Deinklang

Makes a microphone sound good in voice chats. Deinklang takes the raw signal
of an audio interface, runs it through the chain a sound engineer would set
up for a voice, and offers the result to other programs as a microphone of
its own.

![The main window](docs/screenshot.png)

Working title; the interface is in German for now.

## What happens to the voice

| Stage | What it is for |
| --- | --- |
| Low cut | Removes rumble, desk bumps and the boom of speaking close to the microphone |
| Noise suppression | A neural network (RNNoise) takes out fans, keyboard and room noise |
| Gate | Turns the remaining noise down further while nobody speaks |
| Compressor | Evens out loud and quiet passages |
| Voice EQ | Four bands named after what they do: warmth, mud, presence, air |
| De-esser | Turns down the treble only during loud "s" sounds |
| Limiter | Guarantees that a laugh or a cough never clips |

Six rotary controls describe the result instead of the processing ("noise",
"sibilants", "density", "warmth", "presence", "air") and set all of the above.
The expert view shows every parameter. The signal path between the two shows
each stage at work and the delay it adds; a click switches a stage on or off. *Einmessen* (calibration) records the
silent room and a few seconds of speech and derives the input gain and the
gate threshold from them, so the controls behave the same whatever the
microphone and the gain knob are set to.

## Building and running

Linux with PipeWire is supported. Besides a Rust toolchain
([rustup](https://rustup.rs)) the PipeWire headers and libclang are needed:

```sh
sudo apt install libpipewire-0.3-dev libclang-dev
cargo run --release
```

Then:

1. Pick the microphone at the top right.
2. Click *Einmessen* and follow the two steps.
3. Select **Deinklang Mikrofon** as the input device in the voice chat.

The virtual microphone exists as long as Deinklang runs. Closing the window
ends it; to keep it without a window, run `deinklang headless`, which uses
the settings made in the window.

```
deinklang                     open the window
deinklang devices             list the microphones
deinklang headless            run without a window and print the meters
deinklang process IN OUT      run a 48 kHz WAV file through the chain
```

Settings are stored in `~/.config/deinklang/config.toml`.

## How the code is organised

| Crate | Contents |
| --- | --- |
| `deinklang-dsp` | The signal processing: plain arithmetic on samples, no devices, no threads, no operating system |
| `deinklang-engine` | Runs the chain on the audio thread and talks to the audio system |
| `deinklang-service` | What needs no window: the stored settings, the spectrum analysis, the calibration sequence |
| `deinklang` | The window and the command line |

Everything specific to an operating system is in
`crates/deinklang-engine/src/backend`. A platform has to deliver the
microphone signal and offer the processed signal as a virtual microphone;
the module documentation spells out the three items a new platform module
provides. On Linux this takes no driver: a PipeWire node of the class
`Audio/Source` is a microphone. Windows and macOS do need a virtual audio
device (a signed driver, respectively an Audio Server plug-in), or an
existing virtual cable to play into.

## Tests

```sh
cargo test                                         # everything
cargo test -p deinklang render_views -- --ignored  # pictures of every view in target/preview
```

The interface tests run without a display. Rendering the pictures needs a
graphics adapter.

Every pull request is checked for formatting, lints (warnings count as
errors), tests, and the licences and advisories of the dependencies
(`deny.toml`). It also may not lower the share of lines the tests run:
there is no fixed bar, the pull request is measured against the commit it
is aimed at. `ci/coverage.sh` prints the number
([cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) required).

## Good to know

* With every stage on, the processing delays the signal by 22.5 ms: 20 ms
  for the noise suppression, which works on frames, and 2.5 ms for the
  limiter, which looks ahead. The other stages add nothing, and a stage that
  is switched off costs nothing either, so switching those two off brings
  the delay down to zero. The audio system adds one block, typically 5 ms.
* The audio thread runs with realtime priority, which keeps the sound free
  of drop-outs while the machine is busy. PipeWire grants it from the
  user's limits or through RTKit. Before PipeWire 1.4 a client has to load
  the module for that itself, which Deinklang does (PipeWire 0.3.57 or
  later). To check, list the program's threads with
  `ps -L -o cls,rtprio,comm -p "$(pgrep -x deinklang)"`: the data loop
  (`pw-data-loop`, from PipeWire 1.2 on `data-loop.0`) has the class `RR`
  or `FF` when it worked.
* The noise suppression expects 48 kHz; PipeWire converts if the interface
  runs at another rate.
* Only one instance can run at a time.
* Loud noise with a flat spectrum (a hiss as loud as speech) sounds like a
  sustained "s" to the noise suppression and is let through.
* The noise suppression library creates its transform and work buffers the
  first time it runs on the audio thread, so the first block after a start
  allocates memory. That falls into the first quarter of a second, in which
  the output is still held silent.

## Licence

Deinklang is free software: you can redistribute it and modify it under the
terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License or, at your option, any later
version. It comes without any warranty. The full text is in
[LICENSE](LICENSE).

## Third-party material

* [Inter](https://rsms.me/inter/) typeface, SIL Open Font License 1.1
  (`crates/deinklang/assets/fonts/LICENSE.txt`).
* RNNoise model and algorithm through
  [nnnoiseless](https://github.com/jneem/nnnoiseless), BSD 3-Clause.
