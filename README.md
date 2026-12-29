# Deinklang

Makes a microphone sound good in voice chats and recordings. Deinklang takes
the raw signal of an audio interface, runs it through the chain a sound
engineer would set up for a spoken voice, and offers the result to other
programs as a microphone of its own: a voice chat, a streaming program or a
recorder picks it like any other. A recording that already exists goes
through the same chain with `deinklang process`.

![The main window](docs/screenshot.png)

Working title. The window and the command line speak English and German.
They follow the language of the system, and the globe at the top right of
the window sets another one.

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
virtual microphone with it.

To keep the microphone without a window, start the service yourself:
`deinklang service` runs until `deinklang quit`, Ctrl+C or the end of the
session, whatever windows come and go meanwhile. It uses the settings
made in a window, and a window changes them while it runs. `deinklang
status` says whether a service is running, its process, how many windows
are connected, whether it has sound, and what ends it. It ends with 0 if
one is running and with 3 if none is. `deinklang quit` returns when the
service has ended, or says that none was running. If the service is
still there, it says why and ends with 1, so that `deinklang quit &&
...` in a script does not go on next to a service that runs.

```
deinklang                     open the window
deinklang service             run the service until it is told to end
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
itself and says so on its error output. On Windows it cannot do that yet
(see [below](#the-window)), and what it says goes into its log.

A window that is minimised or covered goes on like any other: it follows
what the service does, comes to the next one if that one ends, and hands
on what was set. Only the displays rest, where the window can know that
nobody sees them, and the service does not measure for them:

* Minimised, on Windows and on Linux with X11.
* Covered completely, on X11, if the X server reports it. With a
  compositor, as most desktops have one, it may not.
* On Wayland no program is told either of the two. A desktop may stop
  asking for new pictures of a window that it does not show; after about a
  second of that, the displays rest. If it goes on asking, they go on.

A window on Windows that is covered and not minimised is drawn as before.
What is set is saved whether the window can be seen or not.

While there is sound, the window is drawn some thirty times a second, and
ten times if the processor has to draw it for want of a graphics card.
Without sound it is drawn when something changes, and once a second while
the microphone has failed: by that it knows that the service still works.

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
window switches the service to that microphone.

The language is one of the settings: `language = "system"` follows the
system (on Linux the variables `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and
`LANG`, as gettext reads them, on Windows the preferred display languages),
`"en"` and `"de"` set it. Anything but German is answered in English. A
service speaks the language that was set when it started.

## Windows (experimental)

On Windows there are two parts that do not work together yet. The voice
chain runs as an audio effect on the real microphone, and the window opens
but has no sound (see [below](#the-window)). With the effect, every program
that records from that microphone gets the processed voice, and nothing has
to be selected in the voice chat. The effect is what Equalizer APO does for
loudspeakers: a library (an "audio processing object") that the Windows
audio engine loads into its own process, and registry entries that attach it
to one microphone. No driver is involved.

**The effect has not run with real hardware yet.** It has run in a virtual
machine with Windows 11 26H2 and a microphone at 44.1 kHz: without a
signature, in all four kinds of stream the setup tests, in probe and in
chain mode, and it was removed cleanly. What a real sound card and its
driver, a voice chat or a game make of it is not known. Its tests pass
under Wine, and the CI runs them on Windows; they cover the effect itself
and the decisions of the setup. Try it on a machine where a silent
microphone for a few minutes is no disaster, and read what the setup
prints.

[docs/windows-trial.md](docs/windows-trial.md) leads through a first trial
on a PC: what to look up before, what happens to the sound, what is
changed and how it is taken back, and what to report.

### The window

`deinklang.exe` is the window and the command line in one program, as on
Linux. It cannot process sound yet: it says so, and what has to do with the
microphone cannot be used. Everything else can be tried, and settings are
kept in `%APPDATA%\deinklang\config\config.toml`.

* Started from Explorer it opens no console. Started with a command at a
  prompt it prints there. The prompt does not wait for a program with a
  window, though, so its next line can come before the output;
  `start /wait deinklang status` in cmd, or a redirection in PowerShell
  (`.\deinklang status | Out-Host`), waits.
* What Linux gets on the error output is in
  `%LOCALAPPDATA%\deinklang\window.log`: the version, Windows' build, the
  graphics adapter, warnings, and where the program crashed if it did. The
  log of the run before is next to it as `window.old.log`. A window that
  cannot open says why in a dialog, and one that crashes says so in a
  dialog that names the log.
* It is drawn through Direct3D 12, or OpenGL where there is no adapter for
  that, and on the processor if there is no graphics card. The environment
  variable `WGPU_BACKEND` (`dx12`, `gl`, `vulkan`) picks one. Without a
  graphics card the log has a warning about that at every start.
* It opens inside what the taskbar leaves of the screen, and stays inside
  when the scale of the screen changes. If it is minimised or maximised at
  that moment, it is fitted in as soon as it has its own size again. All
  controls of the simple view fit on a screen of 1920x1080 at 150 %.
* `service`, `status` and `quit` say that there is no service on Windows
  yet.

### The package

Every run of the CI builds the files on Linux, loads the library on Windows
and keeps the result for 30 days: on the page of a [run on
`main`](https://github.com/ylabonte/deinklang/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush)
(the event has to be "push", not a pull request), under "Artifacts", as
`deinklang-windows` (GitHub asks for a login). The job "Windows package on
Windows" has to be green. Nothing in the package is signed.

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
only one of them works at a time. `install` first checks what it can
without a change: that the microphone is connected, that it can be recorded
from, and what is installed already. If something is in the way, it says so
and the sound does not stop. There is one exception: if the microphone does
not open while Deinklang's effect is on it, and Windows' error says that an
effect could not be loaded or does not tell the cause, `install` goes on,
because installing anew is the repair. If an update did not finish and what it
installed is still on the microphone, `install` goes on whatever the recording
fails with, because that may be the cause and the older installation can come
back; only a microphone that Windows does not offer at all still ends it.
It also tries which of the other three kinds of recording of step 5 open
before the installation, and names those that do not: the new effect cannot be
blamed for that, and it does not keep it out. Not in the two cases in which it
goes on although an ordinary recording fails, nor where an interruption left
Deinklang's effect on the microphone: that may keep a kind shut that opens
without it. Then it

1. stops the Windows audio services (all sound pauses for a few seconds),
2. takes back what an older installation changed, if there is one,
3. stores the library in `%ProgramFiles%\Deinklang`, under a name that
   tells its build, and registers it,
4. writes the effect into one slot of the chosen microphone, after
   recording every registry value it is about to change in
   `%ProgramData%\Deinklang\backup.toml`,
5. starts the services and opens the microphone in four ways (plain, as a
   voice chat does, "raw", and both) to see whether the audio engine
   really runs the effect,
6. tries the next slot if not, or if one of the four does not open because
   Windows could not load or start an effect (even if the effect ran for
   the others: some programs would lose the microphone; a kind other than the
   plain one does not count if it did not open before either), and takes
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
does is written to `%ProgramData%\Deinklang\setup.log`, which stays.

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
test as a first installation, and is measured by what opened with the older
build: if a kind of recording that did is refused with the new one in every
slot, the new one does not stay and the older one comes back, unless it is a
plain recording that is refused with it as well (step 6). A kind that opens
right before the update counts in any case, also if it did not when the older
build was installed, and if it opens only because audio enhancements are
switched off.

**If a kind of recording does not open anyway**, voice chats for instance,
because an effect of the driver is broken, the setup says so before its first
change and once more at the end, and the effect stays in the first slot that
makes nothing worse. Deinklang may itself be the cause if it was on the
microphone before, which `uninstall` shows, or another slot the
cure: `install --replace` tries all slots for one in which every kind opens,
with a pause of the sound for each, and if there is none takes the one it would
have taken without `--replace`. It also does if a plain recording in one of them
does not tell whether the slot works (step 6), and tries no more then. The next
`install` of the same build knows what did not open and leaves the installation
alone. If another kind is refused since, it looks for a better slot by itself,
once. It forgets that a kind did not open once its test sees it open with audio
enhancements switched on. If a kind that opened before fails with the effect for
a reason that does not tell whether the effect is to blame, or delivers hardly
any audio, the effect stays and the setup says so in its window; `--replace`
looks for a better slot then as well.

If something goes wrong on the way:

* **The window was closed, or the machine went down, in the middle.** The
  audio services are stopped and started several times while `install`
  runs. Closing the window starts them before the program goes; logging
  off does not. `uninstall` puts back whatever was changed up to then;
  `install` does that too and then installs anew, on the same microphone.
  If it was an update, the older installation is kept until the new one is
  whole: `install` brings it back if the new build does not stay, and
  `uninstall` removes it too. It gives the older one up before its first
  change, so a removal that did not get through is finished with `uninstall`.
  `status` says which of the two cases it is.
  If something keeps `install` from going on, it starts the sound, says what
  is in the way, and leaves the rest as it is.
  `start-audio` starts the sound (as does `net start audiosrv` at an
  administrator's command prompt), and a restart of the computer brings
  the sound back in any case. Until then `status` says that something did
  not finish, and not that Deinklang is installed. Ctrl-C is
  ignored while the machine is being changed. Once the setup asks for
  Enter it is done, and its window can be closed in any way: the terminal
  it was started from still says what came of it, and the exit code does.
* **The backup is damaged.** The file and a copy of it, `backup.toml.old`,
  are on the disk before the registry is changed, and they are only
  shortened or removed once the registry with the original values is on
  the disk too. If the file is empty or was cut off, the setup follows the
  copy and says so. If both are damaged, or a newer Deinklang wrote the
  file, nothing is changed.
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
  effects. The backup is kept, and `uninstall` can be run again. In an
  update the older installation is kept as well: then run `install`.
* **The older effect cannot be put back.** If that fails twice, because a
  file is in use or the sound does not start, the microphone is left
  without Deinklang, but the older library and the note of what was
  installed are kept. The setup says so, `status` calls the installation
  unfinished, and the next `install` tries the new build and then the older
  one again. `uninstall` takes everything away instead.
* **Windows switched the microphone's effects off.** It does that by
  itself when an effect failed to start ten times (the registry value
  `Disable_SysFx`, the switch "Audio enhancements" in the sound settings).
  The setup notes what the value was before it began and puts that back
  when it takes an attempt or the installation back. Not every slot obeys
  the switch: on Windows 11 26H2 the endpoint slot ran the effect all the
  same, and the other three did not. So `status` and `selftest` say that
  the switch is off and whether the effect was seen to run. If the same
  build is installed and nothing else is to be done, `install` leaves the
  switch alone if its test sees the effect run. Whenever it installs (the
  first time, an update, a repair, `--replace`, another slot, an older
  effect that is put back, or with `--no-verify`, which tests nothing), it
  switches the effects on, and with them the driver's own; `uninstall`
  puts back what the switch was before the first installation.
* **`%ProgramData%\Deinklang` is refused.** `install` and `uninstall` work
  with administrator rights and follow the backup they find there. So the
  directory and the files in it have to belong to the administrators or
  the system, and may not be links; anything else is named and left
  alone, and nothing is changed. Every account can create a directory of
  that name before the first installation: look at what is there, remove
  it, and run the setup again.

The first time, the effect starts in **probe** mode: it turns the microphone
down by 12 dB and does nothing else, which is easy to hear and to measure.
`mode chain` switches to the voice chain, `mode chain --config config.toml`
with the settings of a Deinklang configuration file (from the Linux program),
`mode bypass` to doing nothing. The switch takes effect at once, in running
calls too. `mode` waits a moment and looks whether mode and settings are what it
wrote: if a program that looks after the settings itself has put its own back, or
somebody else has set something at the same time, it says so. The leveller
is part of the settings of such a file (`levelling_db` under `[macros]`, or in
a file saved in the expert view `enabled = true` under `[settings.leveller]`),
and `status` shows the gain it adds.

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
* The first channel is processed and written to all channels.
* One microphone at a time.
* Programs that open the microphone in exclusive mode bypass every effect
  of Windows, this one included.
* Smart App Control (Windows 11) blocks unsigned libraries and has to be
  off.
* A kind of recording that does not open cannot be tested. If it did not
  open before the installation, the effect stays, but nobody knows whether
  programs that record this way will get it once they can; `selftest` tells
  then. Until then `selftest` goes on to report the kind and ends with a
  failure. It ends with one, and says what to try, whenever a kind does not
  open because of an effect, whosever it is, or for a reason that does not tell
  whether an effect is to blame, also where `install` leaves the installation
  as it is. It does as well if the effect runs for no kind, or if a plain
  recording tells too little.
* What was so before the installation is not known in every case. If a broken
  effect of the driver does no harm because audio enhancements are switched
  off, everything opens before, and the installation has to switch them on:
  what is refused then counts against it, and if that is so in every slot,
  Deinklang does not stay, however often it is tried. Switch "Audio
  enhancements" on in the microphone's Windows sound settings and run `install`
  again: it then sees that the kind does not open anyway. An update goes back to
  the older build and leaves enhancements switched on, so the next `install`
  sees that by itself; until then a program may be without the microphone that
  had it before the update, and has it again once they are switched off. Where
  an interruption left Deinklang's effect on the microphone, and where not even
  a plain recording opens with it there, nothing is compared either, except with
  what the installation before had noted; if that `install` ends without the
  effect, the next one compares again. Such a
  note can be out of date, because a newer driver has cured the kind since, and
  then excuses a new effect that shuts it. The setup tries the noted kinds first
  and excuses none that opens, but it cannot tell if the effect that is on the
  microphone at that moment shuts them.
* A driver update or a larger Windows update can rewrite the microphone's
  effects; then run `install` again.
* There are no meters and no calibration for the effect yet, although it
  measures both. `deinklang-apo-setup status` shows the highest levels since
  the recording began. If several programs record at once, they are those of
  one of the streams; `status` also says how many of the streams it sees
  running have failed (it sees up to 16 at a time).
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
* Only 64-bit Intel/AMD is built and tested.

## How the code is organised

| Crate | Contents |
| --- | --- |
| `deinklang-dsp` | The signal processing: plain arithmetic on samples, no devices, no threads, no operating system |
| `deinklang-engine` | Runs the chain on the audio thread and talks to the audio system |
| `deinklang-service` | What needs no window: the stored settings, the spectrum analysis, the calibration sequence, and the service that windows connect to, with both ends of the line between them |
| `deinklang-text` | Everything the program says, in every language it speaks, and the choice of that language; knows nothing of a window |
| `deinklang` | The window and the command line |
| `deinklang-windows` | What the Windows effect and its setup share: names, and the block of memory through which settings go in and meters and measured frames come out |
| `deinklang-apo` | The Windows effect: the chain as a library for the Windows audio engine |
| `deinklang-apo-setup` | Attaches the effect to a microphone and removes it again |

Every text of the window and the command line is in one table,
`crates/deinklang-text/src/messages.rs`, with its wording in every language
side by side and what it is filled in with as typed arguments. A message that
lacks a language, or a wording whose placeholders do not match, does not
build. Numbers and units are written there too (`numbers.rs`). The service
and the engine report reasons, not sentences; the window and the command line
put them into words. To add a text, add a message and say it with
`Texts::say`; to add a language, add it to the list of languages in `lib.rs`
and follow the compiler. Which languages the user wants is the one question
that is asked differently on every system (`locale.rs`); Linux, other Unix
systems and Windows are asked, macOS not yet, where the program speaks
English unless told otherwise. The Windows setup tool speaks English only
and keeps its own texts.

The service is written once for every operating system, and tested
without any. That part knows no sockets, files or signals: the requests
and reports (`proto.rs`), their form on the line (`wire.rs`: one JSON
document per line of at most 64 KiB, numbers checked after decoding, and
the version of the protocol in the first line of each side), the state
(`core.rs`), who is connected and who is told what (`hub.rs`), the loop
that serves the connections (`server.rs`) and the client's side of the
line (`client.rs`). What differs between systems stands behind the
interfaces of `host/mod.rs`, with one implementation per system: the
claim that makes it one service per user, where the service listens and
how a client gets there, how the process is told to end, and how a
window starts it. On Linux (`host/linux.rs`) that is a lock file and a
Unix socket in `$XDG_RUNTIME_DIR/deinklang`, and the signals TERM, INT
and HUP. A stand-in in memory (`host/memory.rs`) serves the tests. Windows
and macOS each need an implementation of these interfaces and nothing
else; the module documentation says what one has to provide. Until they
have one, the window there is on its own, and would do the processing
itself if it had sound.

What a program with a window needs from the system besides sound is in
`crates/deinklang/src/native`: the console of the prompt, a dialog where
nobody reads the error output, the graphics adapter, the icon, how a path
is written. Hardly anything of it is to be done anywhere but on Windows.
The icon is drawn by the program itself (`icon.rs`), in the window as in
the file Windows needs, `crates/deinklang/assets/deinklang.ico`, which a
test holds against the drawing. That test leaves the file as it should be
in `target/icon`, with a picture of every size: after a change to the
drawing, look at them and copy the file from there.

What is specific to a system about sound is in
`crates/deinklang-engine/src/backend`. A platform has to deliver the
microphone signal and offer the processed signal as a virtual microphone;
the module documentation spells out the three items a new platform module
provides. On Linux this takes no driver: a PipeWire node of the class
`Audio/Source` is a microphone. Windows and macOS do need a virtual audio
device (a signed driver, respectively an Audio Server plug-in), or an
existing virtual cable to play into. The three Windows crates go another
way that needs neither (see above): they put the chain on the real
microphone instead of offering a second one. They build on every platform,
to next to nothing where there is no Windows, so that their logic is
tested everywhere. The service and the window know both ways: the audio
side says which one it goes (`Delivery` in `crates/deinklang-service`),
and with it changes what the window asks the user to select. The second
one runs only in the tests so far, because the service has no audio side
for Windows yet.

## Tests

```sh
cargo test                                         # everything
# pictures of every view in both languages, in target/preview
cargo test -p deinklang render_views -- --ignored
```

Windows has no variables for the language as Linux has. So that a test, or
you, can run the program in another one than the system's, it takes
`DEINKLANG_SYSTEM_LANGUAGES` (language tags such as `de-AT,en`, the most
wanted first) for what the system would answer, on every system.

The interface tests run without a display. Rendering the pictures needs a
graphics adapter. Two of the interface tests look at every view in both
languages: one draws them with all texts from the table marked and fails on a
word or a number that is not (it was written into the interface code, or
handed to a message as a word), the other goes through the scenes the
pictures are taken of and fails when a text is cut off, overlaps another,
stands too close to one or does not fit its control.

The service and its protocol are tested without a sound system: on
connections in memory, with an audio side that plays a script. So is the
window on a line to such a service: connecting, a service that dies and
is replaced, a service of another version, a service that keeps another
configuration file, whose settings count after each way a service can
end, and a window that cannot be seen meanwhile. What Linux adds is tested
on sockets in a temporary directory, their permissions included, and
`crates/deinklang/tests/command_line.rs` runs `service`, `status` and
`quit` as the programs they are, with a runtime directory of their own
and no sound.

The tests of the audio side (`crates/deinklang/tests/sound_system`) start a
PipeWire server of their own for every test, with generated tones as
microphones, and need its programs for that (`sudo apt install
pipewire-bin`). The PipeWire you are logged in to is neither needed nor
touched. They also run the service as a program: the virtual microphone
is there while it runs, whatever windows come and go.

Every pull request is checked for formatting, lints (warnings count as
errors), tests, and the licences and advisories of the dependencies
(`deny.toml`). It also may not lower the share of lines the tests run: there
is no fixed bar, the pull request is measured against the commit it is aimed
at. The run on `main` keeps its measurement of that commit for this; where
there is none, the pull request's run makes it. Two lines are allowed for,
because a few lines in the audio threads run or do not run depending on
timing.

The run leaves a summary as a comment on the pull request and keeps it up
to date: how many tests passed and failed on Linux, by test program, and
the share of lines, functions and regions the tests run, before and now;
the same by crate; and the files with lines that are not run or whose
share changed. The Windows tests have their summary on the page of the
run, and pull requests from forks and from Dependabot get all of it there
only.

What the numbers are a share of: the code that is compiled on Linux, the
unit tests inside the source files included; code that exists only on
Windows is not part of them. Lines are what the check goes by. Regions are
the stretches of code between two points where the program can go one way
or another, so a line can count as run although one of its regions was
not; they stand in for branches, which stable Rust cannot count yet.

To get the summary locally, without the comparison
([cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) and Python
3.10 or later required):

```sh
ci/coverage.sh /tmp/coverage && ci/report.py coverage /tmp/coverage
```

Everything is also built, linted and tested on Windows, but for the three
longest tests of the voice chain, which hear the same code on Linux. The
pictures of the views are drawn there as well and kept with the run
(`views-on-windows`). A test loads the built library, the debug build and the
release build, and drives it the way the audio engine does, on its own and as a
part of another object, once through the `windows` crate and once through slot
numbers taken from Microsoft's headers; two processes exchange settings, meters
and measured frames through the shared block; and the setup's directory is
checked for what it accepts and its lock for who can take it (these tests need
administrator rights and are skipped without `-- --include-ignored`). The
library of the package, which is built on Linux, is loaded and driven the same
way, and the setup of the package is checked for carrying that very file. The
setup's decisions are tested everywhere against a machine in memory: every
single change it makes is let fail once, and the program ended before every
one. Of `docs/windows-trial.md`, the commands, the self-test's output and the
names of slots, registry values and directories are held against the setup's
own; most of the other messages it quotes are not. Attaching to a real
microphone is not tested automatically.

Dependencies are kept up to date by Dependabot (`.github/dependabot.yml`):
once a week it proposes newer crates (also the ones that only come in
through others), actions and the Rust toolchain as pull requests. For
crates it aims for versions that have been out for a week, for actions two
days; a new toolchain is proposed as soon as it is out, because Dependabot
cannot tell how old it is. The lock file in a pull request for crates can
still hold younger releases, so the release dates of everything that
changes are looked at before merging. Fixes for known vulnerabilities in
crates come at once; the actions, pinned by commit, get theirs with the
weekly run, which is why they wait less.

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
* There is one service per user, and one program at a time has the
  virtual microphone: `headless` cannot run next to a service or a window.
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
