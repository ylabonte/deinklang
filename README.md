# Deinklang

Makes a microphone sound good in voice chats and recordings. Deinklang takes
the raw signal of an audio interface, runs it through the chain a sound
engineer would set up for a spoken voice, and offers the result to other
programs as a microphone of its own: a voice chat, a streaming program or a
recorder picks it like any other. A recording that already exists goes
through the same chain with `deinklang process`.

![The main window](docs/screenshot.png)

Working title. The window and the command line speak English and German.
They follow the language of the system, and the settings behind the gear at
the top right of the window have the other one.

## What happens to the voice

| Stage | What it is for |
| --- | --- |
| Low cut | Removes rumble, desk bumps and the boom of speaking close to the microphone |
| Noise filter | A neural network (RNNoise) takes out fans, keyboard and room noise |
| Leveller (off until its control is turned up) | Makes up for the distance to the microphone: turns a voice that has moved away back up to the level it was calibrated at |
| Gate | Turns the remaining noise down further while nobody speaks |
| Compressor | Evens out loud and quiet passages |
| Tone (EQ) | Four bands named after what they do: warmth, mud, presence, air |
| De-esser | Turns down the treble only during loud "s" sounds |
| Limiter | Guarantees that a laugh or a cough never clips |

Seven rotary controls describe the result instead of the processing
("noise", "sibilants", "density", "levelling", "warmth", "presence", "air")
and set all of the above. The expert view shows every parameter. The signal
path between the two shows each stage at work and the delay it adds; a click
switches a stage on or off. *Calibrate* (*Einmessen* in German) records the
silent room and a few seconds of speech and derives the input gain and the
gate threshold from them, so the controls behave the same whatever the
microphone and the gain knob are set to.

### Speaking from further away

Calibration fits the chain to one distance. Lean back from 15 cm to a
metre and the voice arrives 13 to 16 dB quieter, of which the compressor
makes up 4 dB. The leveller makes up the rest. It is off until its control
is turned up: *Levelling* (*Lautstärkeausgleich* in German) sets how much
of a distance is made up at the most, from 1 to 18 dB, and reads *off* at
zero, where it stands as it comes. Its stage in the signal path is
clicked off and on like every other; a click while the control is at zero
turns the control to 15 dB. While the leveller is on, its stage shows the
gain it adds right now, and so does the column `level` of
`deinklang headless` (`Leveller` in German).

In short: the leveller is for one speaker who moves about in a fairly
quiet room. Where a steady noise comes within 10 dB of the voice it may
do less, or nothing. It can take another voice, music with short notes, a
beeping tone or keys that thump for the speaker and turn them up while
the speaker is silent. And a sound in a pause that is still louder than
the voice behind the noise suppression takes some or all of the gain,
until the voice has talked for a while again. It has been measured on
generated speech and a few recorded phrases and has not been heard on a
real microphone yet, which is why it is off as it comes. The details
follow.

In the configuration file the control is `levelling_db` under `[macros]`.
A file saved in the expert view (`expert = true`) goes by `enabled` and
`max_gain_db` under `[settings.leveller]` instead, and by nothing under
`[macros]` or `[stages]`. `leveller` under `[stages]` is the click on the
stage in the simple view: `false` switches the leveller off there, and
`true` alone does not switch it on while the control is at zero.

* **What it does.** It compares the level of the speech it hears with the
  level calibration aimed for, and turns up by the difference, no further
  than its limit: what the control is set to, 18 dB at most (the same
  limit is *Max gain* in the expert view, *Grenze* in German). It is slow
  on purpose. A voice that has moved 13 dB away is within 2.5 dB of its
  level after four to seven seconds of talking, and from then on the gain
  stays where it is for as long as the speaker stays where they are and
  speaks as loudly as before (within 1 dB over a minute of the tests'
  lively speech at one loudness; somebody who speaks more softly for a
  few sentences is followed like somebody who has moved away, and a word
  spoken with much more force than the rest takes gain back like
  somebody who has come closer): it evens out the distance and leaves
  loud and soft syllables their difference. It turns up only for what
  the network of the noise suppression is sure is speech, and keeps its
  gain through pauses, through silence and through noise that stays
  under the voice as it arrives. What is still clearly louder than that
  voice behind the noise suppression takes gain back, whoever makes it
  and whatever the network takes it for (see *Coming back*). It never
  turns a voice down; a voice that is louder than the calibrated level
  is the compressor's business.
* **Words, not sounds.** That a voice has become quieter it believes only
  of words: of a sound that has come up out of quiet and gone back to it,
  to a tenth of its power (10 dB), within two seconds. The two seconds run
  on the clock, from the last moment the sound was a tenth of what it is
  now, whether the network takes the sound for speech all that time or
  only for a moment of it. A sound that is still there after two seconds
  and is no louder than it was is no word, and counts for nothing when it
  ends at last. (One that has kept growing is taken for one: see *What
  it cannot do*.) Quiet is judged on the sound as the microphone heard
  it, in front of the noise suppression: behind it a steady noise is not
  steady, because the suppression takes it away and lets it through by
  turns, and that looks like words.
  So a sound that does not change is not turned up, whatever the network
  takes it for: a hiss, pink or brown noise, a fan, a hum, a held tone or
  chord alone, each for four minutes at every level from -50 to -28 dBFS
  in steps of 1 dB at 48 kHz and of 2 dB at 44.1 and 16 kHz, with the
  noise suppression and without (846 runs, none turned up). Nor is a
  sound that lasts longer than two seconds without growing and then
  ends, or that comes and goes more slowly than a word: noises, tones and
  chords in bursts of 2.5 to 30 s, swells of 6 to 30 s as of something
  that passes by, a level that swings by 12 or 20 dB within 6 to 60 s,
  the rushing and humming by turns of a dishwasher, all of them generated
  (2682 runs of four minutes at 48, 44.1 and 16 kHz, none turned up;
  while the two seconds were counted in time taken for speech, 607 of
  them were, 287 of those by more than 10 dB). The tests hear a part of
  this on every run. An independent review of the rule as it stands
  ("the review" below), with signals of its own, found the same for
  sounds that do not change or only waver (2472 runs) and for bursts of
  2 to 60 s (6912 runs), and not quite for a level that swings: by 20 dB
  every 6 s it got up to 1.2 dB in 7 of 72 runs. (Nor quite for a swell,
  in a trial made for this text: a tone that rose and fell by 30 dB
  within 6 s got 0.4 dB, noises that did got nothing.)
  The price is that a voice has to stand out of a steady noise by those
  10 dB, word by word, to be followed. A voice 13 dB away in front of a
  fan is made up in full while the fan is 12 dB or more under it (it comes
  out within 0.6 dB of the close voice); with the fan 10 dB under it, 10
  to 13 dB of the 13 are made up (within 0.7 dB); with the fan 8 dB under
  it, anything from all to nothing, depending on the voice and on whether
  the noise suppression is on; with the fan 5 dB under it, nothing is, and
  the voice stays 7 to 9 dB quieter than from close by. These are the
  figures of the tests' fan, a low rush. With less than 10 dB between
  them the kind of noise and the voice decide: in the review, with a
  hiss, pink noise or a fan 5 dB under voices 13 dB away, anything from
  nothing to 13 dB was made up (with a fan that has a blade tone, nothing
  to 9.6 dB), and never more than 2.5 dB over what the voice gets alone.
* **Coming back.** When the speaker comes close again, the first loud
  syllable takes back at once as much of the gain as it proves to be too
  much, and the next second of speech most of the rest: of 12.4 dB, 7.9 dB
  are left after 30 ms, 4.9 dB after 100 ms and 2.3 dB after a second.
  Behind the compressor that first word is 0.4 dB louder than it would
  have been, and the two seconds around it 1 to 2 dB. A word that begins
  softly, with an "m" or an "s" or a weak syllable, cannot be told from a
  loud one from afar and keeps the gain until the first syllable of
  ordinary strength. For up to a third of a second such a beginning comes
  out 5 to 10 dB louder than it would have: about as loud as the loud
  syllables of the voice (at most 1.6 dB over the loudest), and no louder
  than the limiter lets anything be.

  The leveller cannot ask who has become louder, and must not wait to.
  Any sound in a pause whose loudest moments (a fiftieth of a second)
  stand more than some 6 to 9 dB over the level of the voice as it
  arrives takes gain back in the same way, whatever the network makes of
  it: somebody leans back and types, coughs, or puts a cup down, and the
  voice is quieter again for the seconds it takes to earn the gain anew.
  Loud means loud behind the noise suppression, which takes away some of
  every click and much of a hiss or a bang: with it switched on, such a
  sound can be far louder than the voice at the microphone and take
  little or nothing.
  A second of typing in a pause of a voice 13 dB away, its level taken
  over the second (the clicks stand far above it), took nothing back
  while it was 6 dB quieter than the voice or as loud; 3 dB louder, it
  took 0.4 to 2.2 dB; 6 dB louder, 3.7 to 5.4 dB; 10 dB louder, 8.0 to
  9.4 dB. With the noise suppression switched off, which otherwise takes
  some of every click away, it took 2.4 to 3.5 dB when as loud as the
  voice, 8.4 to 9.5 dB when 6 dB louder and 10.6 to 11.7 dB when 10 dB
  louder: all but 2.5 dB, which is the most a sound takes that the
  network does not take for speech. After the typing, where more than
  2.5 dB had gone, the voice had its gain within 2.5 dB again after 5 to
  8 s of talking on (up to 14 s in a longer trial with the tests'
  voices). The review, with other signals, lost 3.3 to 10.1 dB to key
  clicks 6 dB over the voice, up to 7.7 dB to one bang and up to 8.7 dB
  to a hiss 15 dB over it, and no more than 2.4 dB to a hiss or a bang up
  to 6 dB over it; the gain was back after about 10 s with recorded
  phrases, and after 24 to 44 s or not before the next pause with a
  generated voice of its own. A sound that the network does take for
  speech can take all of the gain: in a later review still, a second of
  another voice 13 dB louder than the voice did, to within 0.2 dB, and
  so did keys that thump, 13 to 15 dB louder.
* **Tone.** A directional microphone lifts the bass of a close voice (an
  ideal cardioid by 6.3 dB at 100 Hz from 15 cm, by 1.1 dB from 50 cm, by
  0.3 dB from a metre), and the voice thins out as it moves away. With the
  gain, the leveller brings back a band below 120 Hz: in proportion to the
  gain, all of it from 10 dB on, which is where four fifths of that lift
  are gone. As it comes that is 3 dB at the very bottom (2.5 dB at 60 Hz,
  2.0 dB at 100 Hz, 1.0 dB at 200 Hz), half of what theory says, because
  not every microphone is a cardioid and the low cut and the "warmth" band
  shape the same region; *Bass* in the expert view (*Tiefen* in German)
  sets it from 0 (off) to 6 dB.
* **Measured** at the output of the whole chain with the settings as they
  come, on two kinds of generated speech that the network takes for
  speech: a plain one, and a livelier one with stressed and unstressed
  syllables, consonants, and peaks 17 to 19 dB over its level. A voice
  that gets 13 dB quieter within four seconds comes out 8.8 dB quieter
  without the leveller (the lively one up to 9.9 dB) and, from six seconds
  after it has arrived, within 0.3 dB with it (0.8 dB). 16 dB quieter:
  11.6 dB without and 0.5 dB with (12.8 dB and 1.0 dB). It is behind while
  the voice moves that fast and for the first seconds after: by 5 to 6 dB
  in the two seconds after the voice has arrived and by 2 dB in the next
  two (16 dB quieter: by 6 to 9 dB and by 3 dB). All figures for a voice
  in this section are for these two kinds of generated speech; the tests
  cannot carry a recording. Recorded phrases of one speaker, tried in an
  earlier review and in the review, came out a little less even: the
  first word back up to 3 dB over the loudest moment of the close voice
  in the earlier one, but for one case of 5.8 dB, and up to 5.3 dB in
  the later; that word and the seconds after it up to 2.6 dB louder; up
  to 3.9 dB of gain left after a second; the gain within 1.7 dB over a
  minute where the phrases differed by 2 dB, and within 1.9 dB over 100 s
  in the later review; and there after 3.4 to 8.9 s of talking in 70 of
  72 cases (in two after 45 and 49 s). A generated voice of the
  review's, with single words up to 5 dB over their phrases, gave gain
  back at such words: over 100 s its gain went between 1.7 and 8.0 dB at
  6 dB away and between 8.7 and 14.5 dB at 13 dB away.
* **Pauses.** Nothing that the gate would turn down is turned up: below
  the top of the gate's knee (3 dB over its threshold) the gain is none,
  and it comes in over the 10 dB above that. The gate itself listens to
  the signal in front of the leveller and opens and closes exactly as
  without it. In the test above, from 20 ms after the last sound of a
  syllable no pause is louder with the leveller than without. In those
  20 ms the end of the syllable is turned up with the syllable (the
  detector holds on for 15 ms so that the gain does not follow the single
  cycles of a low voice).
* **What it cannot do.** It turns up what the microphone hears, and from a
  distance more of that is the room: the reverberation comes up with the
  voice, and no stage of the chain takes it out. In a room that answers
  for 0.4 s, 14 to 20 dB under the close voice, what follows each word
  from 13 dB away is 8 to 10 dB louder with the leveller for a fifth of a
  second, as much as the word itself. It cannot tell the speaker from
  another voice: somebody else in the room or a loudspeaker that talks is
  followed up to the limit while the speaker is silent (and the speaker's
  first loud syllable takes the gain back). The same goes for everything
  else that comes and goes within two seconds and that the network takes
  for a voice. A tone that beeps for a second and a half in every two and
  a half was turned up like a voice of its level, by 14 dB at -38 dBFS and
  to the limit from -40 dBFS down, beginning 5 to 18 s after it had
  started. So is music whose notes die away as syllables do, or are
  shorter than two seconds: a plucked tune alone was turned up to the
  limit within ten seconds, the same tune with notes that ring on not at
  all; held notes and chords of 0.3 to 6 s with rests between them were
  turned up at every level tried, from -40 dBFS down to the limit. And so
  is typing where the keys thump. Generated typing at 16 kHz, 216 kinds of
  keys and levels for each length of thump, four minutes each: with a low
  thump that has died away within 12 ms, 2 were turned up (by up to
  7.5 dB, after a minute and a half), with one that takes 30 ms 142 (half
  of them within 26 s), with one that takes 60 ms 204 (in the tests such
  keys get 11 to 14 dB in a minute, beginning after 4 to 11 s). The
  review adds a phone that vibrates for a second in every two (turned up
  to the limit in all 36 runs), ringtones (turned up in 11 to 22 of 36)
  and a dishwasher whose rush rises and falls by 12 dB every second or
  so (to the limit in 19 of 36; by 6 dB or less, in none of 108).

  Nor can it tell a word from a sound that keeps growing and is cut off.
  The two seconds count from when the sound was last a tenth of what it
  is now. A sound that grows by about 6 dB a second or more was that
  quiet a second or two ago at any moment of its growing, so it begins
  one word after another however long it lasts, and when it stops dead
  it ends as a word does: a motor that spins up and is switched off, a
  riser, a crescendo that stops. Pink noise that grew by 30 dB in 3 s, to
  -32 or -35 dBFS, and was cut off, every 6.5 s, was at the limit of
  15 dB within a minute, beginning after 14 to 21 s; the same noise
  falling as slowly as it had grown got nothing. With a network that is
  sure all the time, a hiss growing for 3 s is turned up to the limit
  from 7 dB a second on and not at all up to 6. In the review, pink
  noise and a drone like a held vowel that grew by 30 dB in 3 s were
  turned up in 16 and 30 of 36 runs, as far as the limit and at the
  earliest after 7 s (by 45 dB in 6 s: in 15 and 30); by 30 dB in 6 s,
  in none of 108. The rule is left like this until the leveller has been
  heard on a real microphone.

  A steady sound under the voice that the network takes for speech, a
  held tone or a drone, is measured with the voice, between its words
  too. It pulls the level, and the gain can hunt by more than the 2.5 dB
  of play it has. In the review a generated voice 6 dB away with such a
  drone 15 dB under it had a gain between 1.4 and 10.5 dB within two
  minutes, and 13 dB away it went up to the limit of 15 dB; recorded
  phrases and the tests' lively voice with the same drone stayed within
  2 dB of the gain they have alone, and with hiss, pink noise or a fan
  under it no voice got more than 2.5 dB over that.

  Noise that is louder than the gate's threshold is no pause to the gate
  nor to the leveller: in a room louder than the one calibration measured,
  the noise after a word is turned up with the voice until the noise
  suppression has taken it out again (with a fan at -52 dBFS and the
  settings for a quiet room: by 3 to 5 dB on average and 11 dB at most in
  the first tenth of a second, by 1 dB on average and 6 dB at most after
  that; with the noise suppression switched off nothing takes it out, and
  it stays 8 to 11 dB louder for as long as the gain is there);
  calibrating in that room ends it. In a loud room that was calibrated in,
  the gate sits higher, the quiet parts of a distant voice come to lie
  under it, and less of the distance is made up: of 13 dB, all in a room
  at -70 dBFS, all but 1.2 dB at -52 dBFS and all but 2.4 dB at -46 dBFS.
  A voice more than 24 dB under the calibrated level is not taken for the
  speaker.
* **What it costs.** No delay. A fifth more computing time than the chain
  without it (15 µs for 10 ms of sound on the machine it was written on).
  It needs the network: with the noise suppression switched off and the
  leveller on, the network keeps running unheard, which costs its
  computing time (about as much as the rest of the chain) but none of its
  delay.

The numbers are printed by
`cargo test -p deinklang-dsp --lib leveller -- --nocapture --test-threads 1`,
but for three kinds. Those of the reviews were measured independently on
signals that are not in the repository. Those of the trials named as
such were made once. And those of the long sweeps were made once while
the rule was written, and the tests hear a part of them: the 846 and
2682 runs of sounds alone, the 216 kinds of keys, the beeping tone, and
the held notes and chords.

## Building and running

Linux with PipeWire is supported. Besides a Rust toolchain
([rustup](https://rustup.rs)) the PipeWire headers and libclang are needed:

```sh
sudo apt install libpipewire-0.3-dev libclang-dev
cargo run --release
```

Then:

1. Pick the microphone at the top right.
2. Click *Calibrate* and follow the two steps.
3. Select **Deinklang Microphone** as the input device in the voice chat
   (**Deinklang Mikrofon** on a German system: the microphone is named in
   the language of the system, because other programs list it). Should
   the language of the system change, programs that go by the name, such
   as Firefox, need the microphone picked again.

The processing is done by a service in the background, one per user,
which has the virtual microphone. The window is a client of it: it shows
what the service is doing and changes it, and a second window shows and
changes the same. If no service is running, the window starts one for
itself. That one ends a moment after its last window has closed, and the
virtual microphone with it: nothing goes on that you could not see. (An
icon in the tray, with which the program can stay without a window, is to
come. The setting for it is [there already](#what-closing-the-window-does).)

To keep the microphone without a window, start the service yourself:
`deinklang service` runs until `deinklang quit`, Ctrl+C or the end of the
session, whatever windows come and go meanwhile, unless you have
[set](#what-closing-the-window-does) that closing the window ends the
program. It uses the settings
made in a window, and a window changes them while it runs. `deinklang
status` says whether a service is running, its process, how many windows
are connected, whether it has sound, and what ends it. It ends with 0 if
one is running and with 3 if none is. `deinklang quit` returns when the
service has ended, or says that none was running. If the service is
still there, it says why and ends with 1, so that `deinklang quit &&
...` in a script does not go on next to a service that runs.

```
deinklang                     open the window
deinklang service             run the service until it is told to end, or, with
                              on_close = "quit", until its last window closes
deinklang status              say whether the service is running, and how
deinklang quit                end the service
deinklang devices             list the microphones
deinklang headless            run without a window and print the meters
deinklang process IN OUT      run a WAV file through the chain
```

`headless` is no client of the service: it runs the chain itself, as
before, and so cannot run next to a service or a window.

A window and the service have to speak the same protocol. That is a
number of its own, which changes when what they say to each other does,
and not with every version of the program. If the service that is running
speaks an older protocol, the window says so and offers to restart it. The
new one keeps the same configuration file, except in place of a service
of protocol 1, which does not say which file it keeps. One that speaks a
newer protocol is left alone: the window says so, and that `deinklang
quit` ends it. A program that was updated without a new protocol is not
told apart yet: its window connects to the service that was running
before the update without a word, and that service goes on as the version
it was started as until it is ended (`deinklang quit`) and started again.
`deinklang status` says which version is running.

If the service ends unexpectedly, the window starts the next one, on the
configuration file of the one before, and offers it the settings it shows;
if that one ends as well, the window says so and waits to be told to try
again. Where there is no place for a service (no `XDG_RUNTIME_DIR`, or an
operating system other than Linux), the window does the processing
itself. Without `XDG_RUNTIME_DIR` it says so on its error output. On Windows
every window does it (see [below](#the-window)).

A window that nobody sees goes on like any other: it follows
what the service does, comes to the next one if that one ends, and hands
on what was set. Only the displays rest, where the window can know that
nobody sees them, and the service does not measure for them:

* Minimised, on Windows and on Linux with X11.
* While the screen is locked, on Windows.
* Covered completely, on X11, if the X server reports it. With a
  compositor, as most desktops have one, it may not.
* On Wayland no program is told either of the two. A desktop may stop
  asking for new pictures of a window that it does not show; after about a
  second of that, the displays rest. If it goes on asking, they go on.

A window on Windows that others cover counts as seen: it is drawn, and
[records](#the-window), as before. Minimise it if it is in the way.
What is set is saved whether the window can be seen or not.

While the levels or the spectrum move, the window is drawn some thirty times
a second, and twice a second if the processor has to draw it for want of a
graphics card. While they stand still, as in complete silence, it is drawn
about once a second, and when something else changes. A microphone is seldom
that silent: what little noise reaches the spectrum moves it. A window on Linux
that does the processing itself is drawn at the full rate in silence, too.

A window that comes to another service than the one it was on shows what
that service has: a service knows best what is in its file. In two cases
the window offers it everything it shows instead, "hear the original"
included, provided that the service keeps the same file:

* The service before ended unexpectedly, and this one took its place by
  itself. What the one before was told last may not be in the file.
* The service before had said that it could not save, or neither of the
  two keeps a file. What the window shows is then all there is of what
  was set. This holds however much time has passed, and also when you
  press "Reconnect". If the file was changed meanwhile, by hand or from
  another window, that change is replaced by what the window shows.

The service takes the offer only if nobody has told it anything yet. Of
two windows that come to it after a crash, the first is heard; the second
shows what the service has by then. A change that was made in a window and
that no service was told is not lost by this: it is set in what the
service has.

In every other case the file counts. After a service was ended in order
(`deinklang quit`, a signal, its last window closed), the file holds
everything it had taken in, and may have been changed since. The same
goes when you press "Reconnect" after a service that ended unexpectedly:
any amount of time can have passed.

While a window has no connection to the service, because it is still
looking for one or says why there is none, its controls cannot be used,
and a list that was open is closed: nobody would take what is set with
them, and nobody would keep it. A window that is closed hands the service
what was set last before it goes. If the service is gone by then, or has
said that it ends, the window says on its error output that the last
change was not kept. If the window stays open, that last change goes to
the next service it connects to, provided that one keeps the same file.
If it keeps another, the change is dropped, and the window says so.

One gap remains: a service that is ending takes nothing more in, and for
a moment the window does not know that yet. What is set in just that
moment can be missing afterwards without a word. The moment is short,
unless the service is told to end while it is opening a microphone: then
it lasts until the microphone is open.

Settings are stored in `~/.config/deinklang/config.toml`, by whoever does
the processing: the service, or a window that does it itself. A window
that is the client of a service writes no file. `--config FILE` names
another file; a window that is given one wants a service that keeps that
file, and says so if the one that is running keeps another. A window
that is given none takes the service as it finds it, whichever file that
keeps, and shows what is in it. It never hands the settings of one file
to a service that keeps another, not even one control. `--input ID` on a
window switches the service to that microphone. On Windows the option is
refused: there the setup chooses the microphone.

The language is one of the settings: `language = "system"` follows the
system (on Linux the variables `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and
`LANG`, as gettext reads them, on Windows the preferred display languages),
`"en"` and `"de"` set it. Anything but German is answered in English. A
service speaks the language that was set when it started.

### What closing the window does

`on_close` in the configuration says what becomes of the program when its
last window is closed. A service looks at it three seconds after that, so
that a window that is opened again at once finds it still there, with
everything that was set. Only *Hear original* is off by then, see below.

| `on_close` | What happens |
| --- | --- |
| `"background"` (as it comes) | The program is to go on, visible as an icon in the tray. There is no such icon yet. Without one, a service that a window started ends, and one that was started with `deinklang service` goes on |
| `"quit"` | The program ends, also a service that was started with `deinklang service` |

A service that no window has connected to does not ask what is set here. Nor
does it matter to it how a window went: one that crashed is gone like one
that was closed. A window that does the processing itself, for want of a
service, takes the program with it in either case. On Windows, where that is
every window, the voice is processed without the program, and the choice is
about that: with `"background"` it stays processed, with `"quit"` the microphone
is given back. *Hear original* ends with the last window in every case: with
`"background"` what goes on is the processing, never the original. Giving the
microphone back can take up to 15 seconds, in which the window stands
still, if something keeps the program from its file; if that is in the way for
longer, the voice stays processed and the log says so. It does that at once if
the installation is damaged, unfinished, of another version or being changed by
a setup: the program can tell such an effect nothing. Logging off with the
window open leaves the voice processed in either case.

The settings in the window will offer this choice as soon as there is an
icon in the tray. Until then only the file has it, and the window does not
show that `"quit"` is set: without the icon the choice makes a difference
only on Windows, and to a service that was started with `deinklang service`.
`deinklang status` says what ends the service that is running. To change it, end the
service first (`deinklang quit`), which writes the file and does not read
it again.

## Windows (experimental)

On Windows the voice chain runs as an audio effect on the real microphone. The
[window](#the-window) sets it up, looks after it and removes it again; a setup
for the command line does the same and more. With the effect, every program
that records from that microphone gets the processed voice, and nothing has to
be selected in the voice chat. The effect is what Equalizer APO does for
loudspeakers: a library (an "audio processing object") that the Windows audio
engine loads into its own process, and registry entries that attach it to one
microphone. No driver is involved.

**The effect has not run with real hardware yet.** It has run in a virtual
machine with Windows 11 26H2 and a microphone at 44.1 kHz: without a
signature, in all four kinds of stream the setup tests, in probe and in
chain mode, and it was removed cleanly. What a real sound card and its
driver, a voice chat or a game make of it is not known. Its tests pass
under Wine, and the CI runs them on Windows; they cover the effect itself
and the decisions of the setup. Try it on a machine where a silent
microphone for a few minutes is no disaster, and read what the setup
prints.

**The window has been tried only in a virtual machine**, too: with Windows 11,
drawn on the processor, and with nobody speaking into a real microphone. It
showed the effect, switched it, noticed when it was replaced or removed, and
left it as it should when it was closed and when the user logged off. How it
looks and what it costs with a real graphics card, and what it shows of a
real voice, is not known. What was changed since because of that trial is only
covered by the tests.

[docs/windows-trial.md](docs/windows-trial.md) leads through a first trial
on a PC: what to look up before, what happens to the sound, what is
changed and how it is taken back, and what to report.

### The window

`deinklang.exe` is the window and the command line in one program, as on
Linux. Its settings are kept in `%APPDATA%\deinklang\config\config.toml`.

* As long as no microphone is set up, it shows those there are and sets up the
  one you choose. For that it starts `deinklang-apo-setup.exe`, which has to be
  in the same folder, and Windows asks for permission. **All sound stops for a
  few seconds, sometimes more than once**: leave voice chats and calls first. It
  usually takes less than a minute, or a few minutes if Windows needs several
  tries (5 to 6 seconds in the virtual machine, and five minutes at the worst).
  Once Windows' question is gone, the window comes to the front again. It
  shows how far the setup is, which cannot be stopped half-way, says at the
  end what came of it and what helps if it did not work, and leads into the
  calibration. You may close the window meanwhile; what is in place then it
  shows when it is opened again, but not any more what came of the setup.
* Stay signed in while a setup works. If you sign out, Windows ends the window at
  once, also if you then choose "Cancel" because the setup is still at work. The
  setup goes on; open the window again to see how far it is.
* If Windows does not run the effect, the window offers to allow unsigned
  effects, says what that costs, and does nothing of it before you agree
  ([more](#the-switch-for-unsigned-effects)).
* The banner that says what is wrong with the microphone has a button where
  the window can help. **Repair** finishes an installation that did not get to
  its end. If a repair has to take everything back, the microphone can be set
  up again from the page that says so. **Start sound** starts Windows' sound,
  if that has been off for more than five seconds. Others open what is needed:
  a page of Windows' settings, or the folder with the setup's log. For the
  rest the banner says what to do.
* **Removing** is in the settings behind the gear. It asks first, stops the
  sound once more, and leaves your settings. If the setup keeps its backup
  because of the microphone's audio formats (under "Windows lost its notes" in
  [Installing and removing](#installing-and-removing)), the page at the end
  says so, and has a button to try again. It does not say so if Windows' sound
  did not start again, and neither does the page after a set-up or a repair that
  failed. Once the page is closed, the window does not show it any more either.
  In all these cases `status` in a terminal tells whether a backup is kept, and
  `uninstall` looks once more. Setting the microphone up again goes on from that
  backup.
* What the window cannot do yet, and the setup can from a terminal: put the
  effect on another microphone, replace an older version, and repair an effect
  that Windows does not run or that is switched off. See
  [Installing and removing](#installing-and-removing).
* It also shows a setup at work that somebody else has started, and notices
  when the effect is replaced or removed.
* From then on it looks after the effect: levels, spectrum, all controls,
  *Hear original* and *Calibrate* work as on Linux. What it sets counts for
  every program that records. If `deinklang-apo-setup mode` or another
  program changes the effect's settings while the window is open, the window
  puts its own back within a second or so.
* The effect works only while something records. So the window records from
  the microphone by itself while it is open, also behind other windows, and
  Windows shows that the microphone is in use. It stops while the window is
  minimised or the screen is locked, unless it calibrates. That recording is
  for the spectrum and is not kept. If Windows refuses it, or it is not in
  the format of the audio engine (32-bit float), there is no spectrum. If
  another program has the microphone in exclusive mode, the window says so.
* The voice stays processed when the window is closed, with the settings it
  had, and after a restart of the computer. `on_close = "quit"` changes that
  (see [above](#what-closing-the-window-does)). A window that is closed before
  it has reached the effect, normally within a second of its start, leaves that
  as it was before, and the log says so. *Hear original* ends at once when the
  window is closed. If the program ends without closing it, by a crash or by
  logging off, that takes the effect some five seconds to notice.
* There can be one for each user. A second start says that Deinklang is
  already open, and `headless` says the same while a window is.
* While somebody else is in front of the computer (fast user switching), the
  window of the user in the background leaves the effect alone.
* Started from Explorer it opens no console. Started with a command at a
  prompt it prints there. The prompt does not wait for a program with a
  window, though, so its next line can come before the output;
  `start /wait deinklang status` in cmd, or a redirection in PowerShell
  (`.\deinklang status | Out-Host`), waits.
* What Linux gets on the error output is in
  `%LOCALAPPDATA%\deinklang\window.log`: the version, Windows' build, the
  graphics adapter, warnings, and where the program crashed if it did. The
  log of the run before is next to it as `window.old.log`. The settings
  behind the gear have an entry that opens this folder, also while nothing
  can be set for want of a service. If Windows does not open it, the window
  says so and names the folder. A window that
  cannot open says why in a dialog, and one that crashes says so in a
  dialog that names the log.
* It is drawn through Direct3D 12, or OpenGL where there is no adapter for
  that, and on the processor if there is no graphics card. The environment
  variable `WGPU_BACKEND` (`dx12`, `gl`, `vulkan`) picks one. Without a
  graphics card the log has a warning about that at every start, and each
  picture is expensive: in the virtual machine about one second of processor
  time, spread over several cores. The window therefore draws two pictures a
  second there while the levels move, and one while they do not, which keeps
  about one core busy even in silence. Minimised, or while the screen is
  locked, it draws nothing. There are two exceptions behind the lock: a window
  that is opened while the screen is locked already draws and records until the
  next time it is locked, and one whose size changes draws one picture. What
  this means for the controls is under [Known limits](#known-limits).
* It opens inside what the taskbar leaves of the screen, and stays inside
  when the scale of the screen changes. If it is minimised or maximised at
  that moment, it is fitted in as soon as it has its own size again. All
  controls of the simple view fit on a screen of 1920x1080 at 150 %.
* `service`, `status` and `quit` say that there is no service on Windows
  yet. `devices` lists the microphones; which one is processed is chosen with
  the setup, and `--input` is refused.

### The package

Every run of the CI builds the files on Linux, loads the library on Windows
and keeps the result for 30 days: on the page of a [run on
`main`](https://github.com/ylabonte/deinklang/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush)
(the event has to be "push", not a pull request), under "Artifacts", as
`deinklang-windows` (GitHub asks for a login). The job "Windows package on
Windows" has to be green. Nothing in the package is signed, so Windows may
refuse to start any of it, the window included: Smart App Control does, and
SmartScreen can ask first or refuse
([Known limits](#known-limits)). `windows-trial.txt` in it is
[docs/windows-trial.md](docs/windows-trial.md).

### Building

On Linux, with [llvm-mingw](https://github.com/mstorsjo/llvm-mingw)
unpacked somewhere, the whole package:

```sh
LLVM_MINGW=/path/to/llvm-mingw ci/build-windows.sh    # result in dist/windows
```

On Windows, with the Rust toolchain for MSVC:

```
cargo build --release --workspace
```

The script gives two programs: `deinklang.exe`, the window, and
`deinklang-apo-setup.exe`, the setup with the effect inside; it builds the
effect first and the setup around it. Next to them it puts the licence
texts and the sheet for a trial. It also looks into what it built
(`ci/check-windows.py`): what kind of program each is, that icon, version
and manifest are in it, and that it needs no library Windows does not
bring.

A plain `cargo build` gives the window, the library `deinklang_apo.dll` and
a setup without it; set `DEINKLANG_APO_DLL` to the library's path while the
setup is built, or pass the library to `install` with `--library`. Install
the release build only: the audio engine calls the effect a few hundred
times a second, and an unoptimised build does not keep up.

### Installing and removing

The window does the first installation, the repair of one that did not finish,
and the removal ([above](#the-window)). The setup it starts for that is a
program for the terminal as well, which can do more and says more:

```
deinklang-apo-setup list                    the microphones, numbered
deinklang-apo-setup install --endpoint 1    attach to microphone 1 and test
deinklang-apo-setup install                 replace an older build, or repair
deinklang-apo-setup mode chain              run the voice chain
deinklang-apo-setup status                  what is installed, is it running
deinklang-apo-setup uninstall               put everything back
deinklang-apo-setup start-audio             start Windows' sound again
```

`install`, `uninstall` and `start-audio` ask for administrator rights, and
only one of them works at a time. If no microphone is named the first time,
or none that is there and connected, `install` says so without asking for
them, unless it takes the rights to be sure, as after an installation that
was broken off. It first checks what it can without a change: that the
microphone is connected, that it can be recorded from, and what is installed
already. If something is in the way, it says so and the sound does not stop.
There is one exception: if the microphone does not open while Deinklang's
effect is on it, and Windows' error says that an effect could not be loaded
or does not tell the cause, `install` goes on, because installing anew is
the repair. If an update did not finish and what it installed is still on
the microphone, `install` goes on whatever the recording fails with, because
that may be the cause and the older installation can come back; only a
microphone that Windows does not offer at all still ends it. Then it

1. stops the Windows audio services (all sound pauses for a few seconds),
2. takes back what an older installation changed, if there is one,
3. stores the library in `%ProgramFiles%\Deinklang`, under a name that
   tells its build, and registers it,
4. writes the effect into one slot of the chosen microphone, after
   recording every registry value it is about to change, and Windows' notes
   on the microphone's audio formats, in
   `%ProgramData%\Deinklang\backup.toml`,
5. starts the services and opens the microphone in four ways (plain, as a
   voice chat does, "raw", and both) to see whether the audio engine
   really runs the effect,
6. tries the next slot if not, or if one of the four does not open because
   Windows could not load or start an effect (even if the effect ran for
   the others: some programs would be without the microphone), and takes
   everything back if no slot works. It also does that, without trying
   another slot, if a plain recording does not open or hardly delivers any
   audio, whatever the other three showed: because the microphone is
   gone or in use, which says nothing about the slot, or because Windows'
   error does not tell whether the effect or the microphone is to blame.
   It says which of the two it is. An older installation is put
   back in all these cases and tested in its place. It is taken out again
   only if a plain recording does not open with it and Windows says that it
   could not load or start an effect, be it this one or one of the driver.
   The setup then says that Deinklang is not installed any more. Whatever
   else the test shows, the older effect stays: also if it was not seen to
   run, which on some machines takes a reboot, if the test does not tell,
   or if the effect cannot be watched at work. The setup says what is not
   known then, and that `uninstall` removes the effect. An older
   installation cannot come back if its library or its microphone is gone;
   the setup says that too. If a step of putting it back fails, that is
   tried once more.

A microphone has four slots for effects, and none works with every driver.
The setup starts with the one Windows applies to every stream and says
which one it ended up with and which programs that leaves out. `uninstall`
restores exactly what the backup recorded; a value that something else
changed in the meantime is left alone and named. Everything either command
does is written to `%ProgramData%\Deinklang\setup.log`, which stays. While
one works, `progress.toml` next to it says how far it is.

**Updating** is `install` with the new setup. The effect stays on its
microphone; its mode, its settings and the switch for unsigned effects are
kept, and the slot that worked is tried first. `--endpoint` moves it to
another microphone. The older library and the older settings are only
removed once the new effect was seen to run; if it does not run, the older
one is attached again, as described in step 6. If its mode and settings
cannot be written back into the file it shares with the setup, it is attached
all the same, and `install` says so. With `--no-verify` nothing is tested, so
those go at once and there is no way back. Settings
that this build cannot read are not carried over, and `install` says so: the
effect then has its default settings, in the mode it was in, or in the voice
chain if that is not known. If the very same build is installed and
everything is in place, `install` tests it and leaves it as it is. It only
removes files of an older build that had stayed, because a program still had
them open or because the setup was ended too early; the sound does not stop
for that. If the microphone delivers too little to tell whether the effect
works, it says so and changes nothing. If anything is not in order, it
installs anew, which repairs it. `--replace` does that in any case. A newer
version is only replaced with `--downgrade`. An update has to pass the same
test as a first installation: if one of the four kinds of recording is
refused in every slot, for instance because of an effect of the driver, no
new build stays, even if the older one has the same fault. The older one
comes back, unless it is a plain recording that is refused with it as well
(step 6), and each `install` tries all slots again, with a pause of the
sound for each.

If something goes wrong on the way:

* **The window was closed, or the machine went down, in the middle.** The
  audio services are stopped and started several times while `install` runs.
  Closing the window starts them before the program goes, except in a rare
  case (see [Known limits](#known-limits)); logging off does not. Press
  **Repair** in the window, or run `install`, as `status` says. Both put back
  whatever was changed up to then and install anew, on the same microphone.
  `uninstall` only puts it back. If it was an update, the older installation
  is kept until the new one is whole: `install` brings it back if the new
  build does not stay, and `uninstall` removes it too. It gives the older one
  up before its first change, so a removal that did not get through is
  finished with `uninstall`. `status` says which of the two cases it is. If
  something keeps `install` from going on, it starts the sound, says what is
  in the way, and leaves the rest as it is. `start-audio` starts the sound (as
  does `net start audiosrv` at an administrator's command prompt), and a
  restart of the computer brings the sound back in any case. Until `install`
  or `uninstall` has run again, `status` says that something did not finish,
  and not that Deinklang is installed, even if an update had not changed
  anything yet. Ctrl-C is ignored while the machine is being changed. Once the
  setup asks for Enter it is done, and its window can be closed in any way:
  the terminal it was started from still says what came of it, and the exit
  code does.
* **The backup is damaged.** The file and a copy of it, `backup.toml.old`,
  are on the disk before the registry is changed, and they are only
  shortened or removed once the registry with the original values is on
  the disk too. If the file is empty or was cut off, the setup follows the
  copy and says so. If both are damaged, or a newer Deinklang wrote the
  file, nothing is changed.
  To put that right by hand if both are damaged: as an administrator, move
  `backup.toml` and `backup.toml.old` out of `%ProgramData%\Deinklang`, and
  keep them. Then run `uninstall`. Without a backup it removes every entry that
  names Deinklang's effect, its library and the shared file. What it cannot put
  back then is what the entries replaced: an effect of the driver in the same
  slot, the switch for unsigned effects, and "Audio enhancements" if it was
  off. If the damaged file can still be read by eye, those values are in it;
  installing the driver of the microphone anew brings back its effects. After
  that the microphone can be set up again.
  If what is there is not damaged but not the setup's own, see
  "`%ProgramData%\Deinklang` is refused" below.
* **The backup is in use.** If another program has the file open, the
  setup says so and changes nothing: close that program and try again. If it
  cannot be written only when neither the new nor the older installation can
  stay, the microphone is without Deinklang, the files of the older one are
  left in place, and `status` calls the installation unfinished.
* **The settings are damaged.** They are in `%ProgramData%\Deinklang` as well,
  in the file the effect shares with the setup, which is on the disk before the
  setup says that it is done. Should it be damaged all the same, a recording
  that begins gets the microphone unprocessed. `status` says so, and `mode
  chain` puts it right, with the default settings unless `--config` names a
  file; the effect takes them up at the latest when a program next opens the
  microphone. If the file is missing, `install` makes it. If the installation was
  interrupted as well, `uninstall` or `install` is what helps. The file of an
  effect of another version is not made anew, because that effect could not
  use it: the setup it was installed with can, and `install` with the new one
  replaces the effect.
* **A value cannot be put back.** Then nothing else is removed either:
  the effect stays registered and its library stays in place, because a
  microphone that names an effect Windows cannot find loses all its
  effects. The backup is kept. After `install`, also as an update, run
  `install` again; after `uninstall`, run `uninstall` again. It goes the same
  way if the setup finds an entry of the effect on another microphone that is
  in no backup and cannot be removed, or cannot look for such entries: what is
  in the backup is put back, and the registration and the library stay. In an
  update the older effect is put back then, with its own registration. Only if
  that fails as well, such an entry can name an effect that Windows does not
  find, until `install` or `uninstall` gets through.
* **The Windows audio services do not stop.** They only let go of the effect
  when they stop, and in one trial no program could record from the microphone
  in the ordinary way any more after the setup had removed an effect that
  they, as far as could be told, still had. So its registration, its library and
  its settings only go after both services were seen down with the effect off
  every microphone. If they do not stop, or another program keeps starting
  them, the effect is off but the rest stays, with a backup, also where there
  was none. The setup says so, `status` calls it unfinished, and the window says
  that Deinklang is only partly set up. If they do not stop at the beginning of
  an update or a repair, nothing of the installation is changed. **What to
  do:** restart the computer and run `uninstall`, or remove it in the window. If
  an older effect was to be replaced, `install` can still bring that one back.
  If it ends like this every time, `setup.log` in `%ProgramData%\Deinklang` names
  the service that does not stop. If that is one that depends on the audio
  services, for instance of the sound card's maker, set it to "Disabled" in
  Windows' list of services (`services.msc`), restart, and try once more. Set it
  back afterwards. If it is `Audiosrv` or `AudioEndpointBuilder`, which Windows
  needs for the sound, look for a program that keeps starting them.
* **The older effect cannot be put back.** If that fails twice, because a
  file is in use or the sound does not start, the microphone is left
  without Deinklang, but the older library and the note of what was
  installed are kept. The setup says so, `status` calls the installation
  unfinished, and the next `install` tries the new build and then the older
  one again. `uninstall` takes everything away instead.
* **The microphone's effects are switched off.** That is the switch "Audio
  enhancements" in the sound settings (the registry value `Disable_SysFx`). A
  user can do it, and Windows does it by itself when an effect failed to start
  ten times. Not every slot obeys the switch: on Windows 11 26H2 the endpoint
  slot ran the effect all the same, and the other three did not. So `status`
  and `selftest` say that the switch is off and whether the effect was seen to
  run.

  The setup switches the effects on only to install on that microphone: the
  first time, for an update, a repair, `--replace`, another slot, or with
  `--no-verify`, which tests nothing. The driver's own effects come on with
  that. If the same build is installed and nothing else is to be done,
  `install` leaves the switch alone if its test sees the effect run. If the
  installation is taken back in the same run, the switch goes back to what
  that run found right before its first change. If Windows switches the
  effects off after that, because recordings go on failing, they stay off, and
  the setup says so.

  In every other case effects that are switched off stay off: when `uninstall`
  begins, when an older effect is put back, and on a microphone the effect
  moves away from. Somebody may have switched them off because programs do not
  get the microphone with an effect of the driver that fails, as the setup
  itself advises, and nobody can tell that from what Windows did. The setup
  says of each such microphone at the end that `"Audio enhancements" are
  switched off for` it now. An older effect that is put back does not run then
  in three of the four slots. To have the effects, switch them on in the
  microphone's Windows sound settings. If programs do not get the microphone
  then, switch them off again.

  The backup has what the switch was when the installation that is there
  began. If the installation switched the effects on, `uninstall` switches
  them off again. The backup does not keep what the switch was before the
  *first* installation: if an update found the effects switched off, they are
  off after a later `uninstall`, also if they were on before Deinklang came.
  If a run is ended while it tries the slots, and Windows has switched the
  effects off by then, they stay off too. If a run is ended that was to replace
  an older effect, the next one cannot tell whether the effects were on with
  that one. If it puts the older one back, it does not switch them on.
* **Windows lost its notes on the microphone's audio formats.** Windows notes
  down which formats a microphone works with, and programs need these notes to
  record. It drops them when it starts with other effects, and makes them anew
  at the next recording. That is in order, and the setup says nothing of it.
  With an effect of the driver that fails, Windows cannot make them anew, and
  then no program gets the microphone any more, whatever is put back otherwise.
  So the setup copies these notes into its backup before the first installation
  on a microphone, as Windows held them without Deinklang's effect. It never
  replaces them by notes from the time the effect is there. Only a copy from
  while "Audio enhancements" were switched off gives way to a later one with
  them switched on, if that lacks none of it: without effects Windows makes
  fewer notes, and can make them anew. But it only minds the switch when its
  audio services start. If you switch the effects off and install before that,
  the copy has good notes and says that they are from without effects. Such a
  copy is used if there is no other. When it takes a slot or the installation
  back, puts an older effect back, or goes on after an interruption, the setup
  leaves each note that is there as it is and writes the missing ones from that
  copy. So a format chosen since stays where Windows kept its notes, and where
  Windows dropped them, those from before the first installation come. While
  the effects are switched off, it writes none that were made with them on:
  Windows does without. Then it opens the microphone in the four ways of step
  5, writes back what a recording that failed has cost, and opens it a last
  time as a plain recording does. What it says of the microphone goes by that
  last recording. After one that failed it waits until Windows has dropped what
  it drops, which takes a moment. If it has to write again, `uninstall` starts
  the audio services a second time to see whether the notes last. So
  `uninstall`, too, records for a moment; nothing of it is kept. The setup looks
  at the microphone in the same way if an effect stays although one of the four
  recordings of its test did not open. That includes an effect that only stays
  because the services did not stop, or the backup could not be updated, when it
  was to be replaced. The command `selftest` makes the same four recordings, but
  has no rights to write anything back. If no program gets the microphone after
  it, run `install` or `uninstall`: both bring back the notes the backup has.

  Without such a copy, as after an installation by an earlier version of the
  setup, or with one that was made while "Audio enhancements" were switched off
  although they are on now, it goes by the notes Windows holds when it begins.
  After an update that is refused, they are put back with the older effect, and
  with the driver's own if Deinklang's was in its place (as MFX or LFX) and
  does not come back. This copy is only in memory: it is lost if the setup is
  ended before that.

  Windows only reads the effects when its audio services start. So if another
  program starts them while the setup changes the effects, the setup stops them
  once more before it starts them itself. A service that is just starting cannot
  be stopped; the setup waits for it. It gives a service up that is not down
  after 30 seconds, or a little later if Windows takes long to answer, and each
  service that depends on it has as long for itself. If they do not stop, it goes
  as under "The Windows audio services do not stop".

  If a microphone opens, but a recording as voice chats make them was just seen
  to cost it these notes, the setup says that it
  `may stop at the next voice chat`, and what helps.

  The backup may hold the only copy of the notes. In these cases it only goes
  after an ordinary recording from the microphone opened, with the audio
  services started since the notes were written:

  * A recording from it had failed for which an effect may be to blame, while
    Deinklang's was on it or with a note missing after it, or Windows had none
    of the notes left.
  * An effect of the driver is on it once Deinklang's is off, and Deinklang's
    was in another slot than EFX, the driver's is one that Windows ignored
    meanwhile (LFX or GFX), a note is missing or is not the one in the backup,
    or the effects are or were switched off meanwhile. Then Windows may have
    made its notes for other effects than those that are back. Should the
    driver's effect fail by now, they are gone at the next start, and nobody
    can tell from the notes.

  If the effects are switched off by then, that recording does not show
  whether Windows still has the notes for them. They go with the backup all
  the same: without the effects Windows does without them. If the microphone
  stops after you switch the effects on, switch them off again.

  If that recording does not open, the microphone is not there, a note cannot be
  written, or the services do not start, or do not stop once more after the
  effect's files are gone, the setup says that the backup was kept and for which
  microphone. If they did not stop before that, the files are still there, and it
  goes as under "The Windows audio services do not stop". **What to do:**
  connect the microphone, close programs that use it, and run `uninstall` again,
  or press **Try again** in the window if you removed it there. `status` says
  the same, and that nothing is installed. The backup itself notes that microphone, so the
  next run does not give it up either because nothing is missing any more.

  If the microphone is gone for good, delete
  `%ProgramData%\Deinklang\backup.toml`, but only if `status` begins with
  `Not installed. The backup is only kept`: nothing else in it is needed then. In
  any other case files of the effect may still be there, and the backup is what
  tells `status` and the window about them. If `uninstall` names several
  microphones there, delete it only if all of them are gone for good. In every other case nobody has to see the microphone work, and
  the backup goes also while it is unplugged, or if a recording fails only when
  `uninstall` looks and all notes are there: then the setup names the
  microphone, and the copy could not help it.

  At its end, a run names every microphone it recorded from or changed that
  did not open the last time, that nobody looked at after the last change, or
  whose formats have to stay in the backup, each with the reason. A run that
  changes nothing does not look at every microphone the effect is or was on.
  That is so when it refuses, finds everything in place, or cannot stop the
  audio services: then it only speaks of those it recorded from, and says
  nothing of the others. Should only one of the two services have stopped,
  Windows reads the effects anew when it starts again, and nobody looks after
  that either, unless one of the four recordings of the self-test had not opened
  before, which `install` makes if the same build is installed already.

  After an installation that is taken back, the setup says that everything is as
  it was before only if all the microphones it knows the effect was on opened
  and there is such a record of each. If one did not open or could not be tried,
  it speaks of the registry alone; without a record it says that it is not known
  whether Windows' notes are as they were. When it does not know of a microphone at
  all is under "Known limits".

  Remove Deinklang with this version of the setup or a later one. An earlier
  one does not know of these notes, and its `uninstall` deletes the backup
  with them, also one that was kept because it may hold the only copy.
* **`%ProgramData%\Deinklang` is refused.** `install` and `uninstall` work
  with administrator rights and follow the backup they find there, and
  `status`, `mode` and `selftest` tell or do what it says. So the
  directory and the files in it have to belong to the administrators or
  the system, and may not be links; anything else is named and left
  alone, and nothing is changed. Every account can create a directory of
  that name before the first installation: look at what is there, remove
  it, and run the setup again. The window says that the setup folder, or a file
  in it, is not from Deinklang's setup.

What runs after the first installation depends on where it was started. The
window sets up the voice chain, which works at once. From a terminal,
`install` leaves the effect in **probe** mode, unless `--mode` names another:
it turns the microphone down by 12 dB and does nothing else, which is easy to
hear and to measure. An open window ends that, because it runs the voice chain.
An update or a repair keeps the mode there was; one from the window sets the
chain. `mode chain` switches to the voice chain, `mode chain --config config.toml`
with the settings of a Deinklang configuration file (from the Linux program),
`mode bypass` to doing nothing. The switch takes effect in running calls too:
to and from the probe at once, from the chain to `bypass` in a fade of 20
milliseconds, and into the chain after about a quarter of a second, which it
takes to get ready. Until then the microphone passes untouched. `mode` waits a
moment and looks whether mode and settings are what it wrote: if a program that
looks after the settings itself has put its own back, or somebody else has set
something at the same time, it says so. The leveller is part of the settings of
such a file (`levelling_db` under `[macros]`, or in a file saved in the expert
view `enabled = true` under `[settings.leveller]`), and `status` shows the gain
it adds.

### The switch for unsigned effects

Windows can run its audio engine in a protected environment that only
loads effects signed through Microsoft's hardware programme, which this
one is not. The registry value `DisableProtectedAudioDG` (under
`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Audio`, documented by
Microsoft as a test setting) takes the audio engine out of that
environment, for the whole machine. The price: programs that insist on a
protected audio path, as some copy-protected playback does, may refuse to
play while it is set.

Reports differ on whether current Windows needs it, so `install` does not
set it but explains it and lets the self-test decide. If nothing loads,
`install --endpoint 1 --allow-unsigned` sets the value and records what it
was; `uninstall` puts that back.

### Known limits

* The chain runs at the sample rate the microphone is set to, if that is
  one of 8, 11.025, 12, 16, 22.05, 24, 32, 44.1, 48, 88.2, 96, 176.4 and
  192 kHz. A microphone at any other rate passes through unprocessed, and
  `status` says so and names the rates; set its format to one of them in
  the sound settings. What the rate means for the delay and the sound is
  under "Good to know".
* The effect takes 32-bit float audio, which is what the audio engine
  works with. Asked for anything else, it suggests float in the same
  shape.
* Settings reach the effect within limits (filters up to 20 kHz, gains up
  to 40 dB), and what it passes on is bounded at 36 dB over full scale
  whatever the settings are. If the chain ever produces something that is
  not a number, it is not passed on: that stream gets the microphone
  unprocessed from then on, and `status` counts a fault.
* Without a graphics card the window follows the hand slowly: with some four
  pictures a second, at times two or three. A control turns in jumps, and shows
  where it was let go up to about a second later, after several quick turns
  later still. In the last trial, in a virtual machine, quick turns were lost
  as well: of eight that took a tenth of a second three to all eight, in a
  fifth of a second one to seven, in half a second up to three, and in a whole
  second none. A few stopped short of where the button was let go. The window
  has been changed so that neither should happen, but that is only covered by
  tests, on simulated frames, and has not been tried on Windows. If a control
  has not followed, turn it again and take a second for it.
* The first channel is processed and written to all channels.
* One microphone at a time.
* Programs that open the microphone in exclusive mode bypass every effect
  of Windows, this one included.
* Smart App Control (Windows 11) blocks unsigned programs and libraries and has
  to be off. If it is on, the window, which is not signed either, may not even
  start. If it does start, it warns on the page of the first set-up, where it
  can tell, that this will probably not work. It goes by a value in the
  registry that has not been tried on Windows.
* SmartScreen can hold up the start of the window, or of the setup, because the
  files come from the internet and nobody has signed them. How to unblock the
  package is in [docs/windows-trial.md](docs/windows-trial.md).
* The window asks Windows for permission through a program without a signature,
  so Windows names an unknown publisher. The question can open behind other
  windows, as a flashing symbol in the taskbar, although it always came in front
  in the trial. In front, Windows takes it for a no after about two minutes.
* Setting up, repairing and removing from the window was tried on Windows 11 in a
  virtual machine only, with an emulated microphone and no graphics card. That
  the window comes to the front after Windows' question has not been tried on
  Windows since it was made to. If Windows refuses, its button in the taskbar
  flashes. Nor has the window been tried on Windows together with the repair of
  Windows' notes on the audio formats, nor with its page for a backup that is
  kept.
* A microphone that an earlier version of this setup left without Windows'
  notes on its audio formats (no program can open it, not even after `uninstall`
  and a restart) cannot be repaired by this one, because that version did not
  copy them. Nor can one that opens but has lost the one note voice chats need:
  the next voice chat may cost it the others, and all this setup can do is to say
  so. With "Audio enhancements" switched off in the microphone's Windows
  sound settings it was seen to open, and for good once the driver's effect
  worked again, for instance with another driver.
* An installation made by such an earlier version has no copy of these notes
  either, and an update does not add one, because Windows may hold others while
  the effect is there. Nor is there one if nobody had recorded from the
  microphone since Windows started and `install --no-verify` was the first to
  touch it. The setup still looks whether the microphone opens once the effect
  is off, also if the effect moved to another one, and says so if it does not, or
  if it could not look. What its own work costs such a microphone it writes back
  from memory, where effects are back that fit. That is not kept
  in the backup, and the setup does not try whether it lasts over another start
  of Windows; in the trials such notes did. `uninstall` and then `install` makes
  a copy, if the microphone works in between.
* If Windows' notes did not fit the driver's effects any more already before
  Deinklang came, for instance after an update of the driver, and no recording
  has shown it since, the setup cannot tell. If the microphone is unplugged at
  `uninstall` then, the copy can go with the backup although it would have
  helped.
* A run knows only the microphones the backup names: the one the effect was on
  last, the one an unfinished update took it from, and those on record. So a
  microphone without a record can be forgotten in two ways: the setup is ended
  while it takes everything back, after the effect was moved away from that
  microphone; or an installation on it did not finish, and the next one, on
  another microphone, is ended too, after it has begun its own backup. The next
  run then says nothing of the forgotten one, and "everything" and "the
  registry" do not include it.
* If the audio services can never be stopped, because a service that depends on
  them takes no stop, a removal takes the effect off the microphone but does not
  finish, not even after a restart: the setup does not recognise that they have
  started anew since. What to do is under "The Windows audio services do not
  stop". That disabling such a service helps has not been tried.
* Where there is no backup at all, `uninstall` removes the effect, names the
  microphone and does not look whether it opens.
* An effect of the driver could keep a recording from ever coming back; this
  was not seen in the trials. When the setup only looks whether the microphone
  opens, as during `uninstall`, it gives each recording up after 10 seconds.
  The self-test has no such limit for the opening itself.
* The repair of these notes was tried on Windows 11 in a virtual machine, with a
  stand-in for a driver's effect that fails and not with a real one. Where the
  version before leaves the microphone dead, an earlier state of this setup kept
  it alive there, or brought it back from its own copy, also after a restart of
  the computer. One that the version before had left dead stayed dead. What was
  changed since then is tested only against a machine in memory that behaves as
  Windows was seen to: that an unplugged microphone does not lose its only copy,
  that a refused update leaves a microphone without a copy as sound as before,
  that effects which are switched off stay off when an effect goes or comes back,
  that one in order or in use hears of no harm, the warning before the next
  voice chat, and that the effect's registration and files stay while Windows
  may still be using them. Nobody has tried on Windows whether the microphone
  works until the restart then.
* A driver update or a larger Windows update can rewrite the microphone's
  effects; then run `install` again.
* If several programs record at once, the levels in the window and in
  `deinklang-apo-setup status` are those of one of the streams; `status` shows
  the highest since the recording began, and says how many of the streams it
  sees running have failed (it sees up to 16 at a time).
* Everybody who is logged on to the computer may write the file through which
  the settings go, so that a second user can use the effect as well. They can
  change the sound within the limits above. They can also read numbers about
  it, with every block of audio (usually 100 times a second, and more often
  where Windows works with shorter blocks): how loud the microphone is before
  and after the processing, how likely it is that somebody speaks, and how much
  each stage turns down or up. No audio is in the file. Programs that Windows
  runs with less than ordinary rights (low integrity) cannot write it. While
  the audio engine has not opened the file yet (it does so for the first
  recording), a program can get in its way, and writing is not needed for
  that. Holding a lock on the file that it never gives up (an oplock) held up
  the start of a recording by about ten seconds in a trial; where the program
  also damaged the file, by 50 seconds in the worst try, and the recording
  was not processed. Opening the file without sharing it leaves a recording
  unprocessed, with no delay. Once the engine has the file, neither works
  until the engine is started anew.
* Effect and setup have to come from the same build; `status` says whether
  they do. The memory they share has a version, which is in the name of its
  file, and a block of another version is not used: `mode` and `status` of
  a new setup say that it is of another version and change nothing, also if
  the file is damaged. Until
  `install` replaces it, the installed effect goes on as it was, also after
  a restart, in the mode and with the settings it has.
* If the window of the setup is closed while it has the audio services
  stopped, it starts them in the five seconds or so Windows leaves it. If it
  works for Deinklang's window, it does so at a sign-out too, where Windows was
  seen to leave about one second. An audio service that is slow to stop at
  that very moment, and takes longer than that, stays stopped: there is no
  sound after the next sign-in either. `deinklang-apo-setup
  start-audio` brings it back, as does the next `install` or `uninstall`, or a
  restart of the computer. Services of the sound card's maker that were stopped
  along with the audio services stay stopped until Windows is restarted if the
  setup is ended in the middle.
* Only 64-bit Intel/AMD is built and tested.

## Working on the code

* [docs/architecture.md](docs/architecture.md): which crate does what, how
  the voice and the settings travel on each system, and where a change
  belongs.
* [docs/development.md](docs/development.md): the checks a pull request
  has to pass and how to run them locally, what the tests cover, how texts,
  formats and dependencies are changed.
* [CLAUDE.md](CLAUDE.md): the rules for changes, written for coding agents;
  they hold for people as well.

`cargo test` runs the tests; what they need is under
[Setting up](docs/development.md#setting-up).

## Good to know

* With every stage on, the processing delays the signal by 22.5 ms: 20 ms
  for the noise suppression, which works on frames, and 2.5 ms for the
  limiter, which looks ahead. The other stages add nothing, and a stage that
  is switched off costs nothing either, so switching those two off brings
  the delay down to zero. The audio system adds one block, typically 5 ms.
  (At 48 kHz. At another sample rate the noise suppression takes a little
  longer, see the next point.)
* Sample rates. On Linux the chain always runs at 48 kHz: Deinklang asks
  PipeWire for that, and PipeWire converts if the interface runs at another
  rate. The Windows effect and `deinklang process` run the chain at the rate
  of the microphone or the recording, which has to be one of 8, 11.025, 12,
  16, 22.05, 24, 32, 44.1, 48, 88.2, 96, 176.4 and 192 kHz; the result of
  `process` has the rate of the recording. The network of the noise
  suppression only exists at 48 kHz, so at the other rates the signal is
  converted to 48 kHz in front of it and back behind it, and only there.
  That has three consequences:
  * The noise suppression delays by more than its 20 ms: by 20.9 ms at
    44.1 kHz and 20.8 ms from 88.2 kHz on, and by more the lower the rate
    is (21.2 ms at 32 kHz, 21.6 ms at 24 kHz, 21.8 ms at 22.05 kHz, 22.4 ms
    at 16 kHz, 23.3 ms at 12 kHz, 23.7 ms at 11.025 kHz, 24.9 ms at 8 kHz).
    The two conversions are what adds to it: together, 41 sample periods of
    the lower of the two rates.
  * Above 48 kHz the cleaned signal has nothing above 24 kHz. What is left
    up there is the share of the original that the limit on the reduction
    mixes back in; with the reduction at its maximum that is more than
    70 dB below the original.
  * Just below the top the cleaned signal loses a little: up to 0.8 of the
    highest frequency the lower rate holds it loses about 0.1 dB, up to
    18 kHz at 44.1 kHz and 19.6 kHz from 48 kHz on (0.816 of it) less
    than 0.5 dB, and from there it falls off. At 8 kHz that is 3.2 kHz and
    just under 3.3 kHz. What a conversion adds at frequencies that were
    not in the signal is 70 dB below it.
* A filter that is set to half the sample rate or more does nothing,
  because the signal holds nothing there. At the low rates of telephony
  that happens with the settings as they come: at 8 kHz the "air" band
  (9.5 kHz) and the de-esser (which works from 4.8 kHz up) do nothing; at
  11.025, 12 and 16 kHz only the "air" band does nothing.
* The audio thread runs with realtime priority, which keeps the sound free
  of drop-outs while the machine is busy. PipeWire grants it from the
  user's limits or through RTKit. Before PipeWire 1.4 a client has to load
  the module for that itself, which Deinklang does (PipeWire 0.3.57 or
  later). To check, list the threads of the service, whose process
  `deinklang status` names, with `ps -L -o cls,rtprio,comm -p PROCESS`:
  the data loop (`pw-data-loop`, from PipeWire 1.2 on `data-loop.0`) has
  the class `RR` or `FF` when it worked.
* There is one service per user, and one program at a time does the
  processing: `headless` cannot run next to a service or a window.
* A service takes sixteen clients at a time, windows and commands that
  look in, and attends to eight connections more that have not said
  hello or were refused. Whoever comes beyond that is told that it takes
  no more connections: `deinklang status` and a window say so at once, and
  `deinklang quit` after trying for five seconds, with the service still
  running. A signal ends it all the same.
* If a service ends unexpectedly and the window gets no other by itself
  (the next one ended as well, or could not be started), the window
  waits to be asked. When you then press "Reconnect", it shows what the
  next service has read from the file, unless the one that ended had said
  that it could not save. What the service that ended had been told in
  its last second or so may not have been written, and is then not in it.
* Told to end (`deinklang quit`, Ctrl+C, the signals TERM and HUP), the
  service tells its windows, writes the settings that are not on disk
  yet, lets go of the microphone, and only then ends. A second Ctrl+C,
  or a signal five seconds or more after the first, ends it at once.
* A service whose runtime directory was removed under it (it outlived its
  session) is not found by windows or by `deinklang quit` any more. A
  signal still ends it in order.
* After an update that did not change the protocol, the service that was
  running goes on as the old version, and no window says so. `deinklang
  status` names the version; `deinklang quit` ends the service, and the
  next window starts the new one.
* A service that a window started keeps the terminal the window was
  started from as its error output, and says there when it starts and why
  it ends. After an update of the program it is listed under the name
  `exe` if the window had to start it from the file that was replaced.
* Loud noise with a flat spectrum (a hiss as loud as speech) sounds like a
  sustained "s" to the noise suppression and is let through.
* The noise suppression library creates its transform and work buffers the
  first time it runs on the audio thread, so the first block after a start
  allocates memory. That falls into the first quarter of a second, in which
  the output is still held silent.

## Security

How to report a vulnerability, and what is of particular interest, is in
[SECURITY.md](SECURITY.md). Please do not open a public issue for one.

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
* The Windows crates use Microsoft's
  [windows](https://github.com/microsoft/windows-rs) crates, MIT or
  Apache-2.0.
* `ci/licence-texts` has the Apache License 2.0 and the Boost Software
  License 1.0 as published, for the list in the Windows package: some
  crates name their licence and leave its text out.
* The layout of the COM object in `crates/deinklang-apo/src/com.rs` (one
  table of functions per interface at the head of the object, and a private
  `IUnknown` for aggregation) follows
  [hush](https://github.com/exelaguilar/hush), Copyright (c) 2026 Exel,
  MIT licence.
* Opening the registry keys of a microphone with the backup and restore
  privileges instead of changing their owner, in
  `crates/deinklang-apo-setup/src/win/registry.rs`, follows
  [Somike](https://github.com/Eric-MR/somike), Copyright (c) 2026 Eric-MR
  and the Somike contributors, MIT licence.

The MIT licence of the last two: "Permission is hereby granted, free of
charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without
restriction, including without limitation the rights to use, copy, modify,
merge, publish, distribute, sublicense, and/or sell copies of the Software,
and to permit persons to whom the Software is furnished to do so, subject
to the following conditions: The above copyright notice and this permission
notice shall be included in all copies or substantial portions of the
Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
USE OR OTHER DEALINGS IN THE SOFTWARE."
