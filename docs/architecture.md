# Architecture

How the parts of Deinklang fit together, for somebody who is new to the
code. What the program does for its user is in the [README](../README.md);
how to build, test and change it is in [development.md](development.md).
The details of a part are in the text at the head of its source file, and
this document names the file instead of repeating it.

## The crates

| Crate | Contents |
| --- | --- |
| `deinklang-dsp` | The signal processing: plain arithmetic on samples, no devices, no threads, no operating system |
| `deinklang-engine` | Runs the chain on the audio thread and talks to the audio system |
| `deinklang-service` | What needs no window: the stored settings, the spectrum analysis, the calibration sequence, and the service that windows connect to, with both ends of the line between them |
| `deinklang-text` | Everything the program says, in every language it speaks, and the choice of that language; knows nothing of a window |
| `deinklang` | The window and the command line |
| `deinklang-windows` | What the Windows effect and its setup share: names, and the block of memory through which settings go in and meters and measured frames come out; and, for the service as well, who may use a file or a pipe |
| `deinklang-apo` | The Windows effect: the chain as a library for the Windows audio engine |
| `deinklang-apo-setup` | Attaches the effect to a microphone and removes it again |
| `deinklang-effect` | The service's audio side on Windows: looks after the effect in place of an engine of its own |

Two ideas run through all of them:

* **Decide in plain code, touch the system behind a small interface.** What
  is the same everywhere is written once, and tested on a stand-in in
  memory. The Windows crates build on every platform, to next to nothing
  where there is no Windows, so that their logic is tested everywhere.
* **Reasons, not sentences.** The service and the engine report enums. Only
  the window and the command line put them into words.

## What runs where

**Linux.** One background service per user runs the chain and offers the
result as a virtual microphone. The window and the commands are its clients.

```
microphone -> PipeWire -> deinklang-engine -> PipeWire -> voice chat
                          (VoiceChain, 48 kHz)
                                 |
                          deinklang-service -- config.toml
                                 |
                     Unix socket, one JSON object per line
                                 |
                  window / status / quit  (crate deinklang)
```

`deinklang headless` runs the same core in its own process, without the
service. `deinklang process` only puts a file through the chain.

**Windows.** The chain runs as an audio effect (an "audio processing
object", APO) on the real microphone, inside the process of the Windows
audio engine. There is no virtual microphone.

```
microphone -> Windows audio engine (audiodg.exe) -> voice chat
                 deinklang-apo (VoiceChain, the microphone's rate)
                                 |
              %ProgramData%\Deinklang\shared-N.bin, mapped memory
                    |                          |
    deinklang (Effect, Core, window)   deinklang-apo-setup
```

There is no service on Windows yet: the window does its work in its own
process, on the [audio side for Windows](#the-audio-side-for-windows). Because
two of them would write each other's settings over, it takes the lock of the
service first (`arranged` in `crates/deinklang/src/line.rs`), and a second one
says that the program is open already and ends. The settings are read once the
lock is held (`claimed_then_read` in `crates/deinklang/src/main.rs`), because
until then another one may still save them.

The window has the setup do what takes administrator rights: put the effect on a
microphone, replace one of another version, repair one that did not get to its
end or that Windows does not run, put it on another microphone, start Windows'
sound and take the effect off again
([how](#the-setup-as-a-helper-of-the-window)). The steps to the service are the
checklist in
[a comment on issue 9](https://github.com/ylabonte/deinklang/issues/9#issuecomment-8139740682).

**The two ways of delivery.** A virtual microphone does not need a driver
on Linux: a PipeWire node of the class `Audio/Source` is a microphone.
Windows and macOS do need a virtual audio device (a signed driver,
respectively an Audio Server plug-in), or an existing virtual cable to play
into. The Windows crates go another way that needs neither: they put the
chain on the real microphone instead of offering a second one. The service
and the window know both ways: the audio side says which one it goes
(`Delivery` in `crates/deinklang-service/src/proto.rs`), and with it changes
what the window asks the user to select. The second one, `Direct`, is that of
the [audio side for Windows](#the-audio-side-for-windows).

## The voice chain

`VoiceChain` in `crates/deinklang-dsp/src/chain.rs` has three callers: the
engine on Linux, the Windows effect, and `deinklang process`. A change to
the signal processing reaches all three. The order in which the signal
passes the stages:

```
input gain > low cut > noise suppression > leveller > gate
  > EQ (mud) > compressor > EQ (warmth, presence, air) > de-esser
  > output gain > limiter > crossfade with the original
```

What is not obvious from that list:

* The equaliser is one stage for the user and stands on both sides of the
  compressor.
* The gate goes by the signal in front of the leveller, so that it opens
  and closes as it would without that stage.
* The leveller goes by the voice probability of the noise suppression's
  network. With the leveller on and the noise suppression off, the network
  runs on unheard.
* Only the noise suppression and the limiter delay the signal.
  `Settings::latency_samples` is the one place that says by how much.
* The chain has two ways around it. Its own bypass (`set_bypass`, the
  crossfade at the end) is for a moment's comparing: the stages run on, and
  the way back is as short as the fade. A caller that stops giving it the
  signal calls `restart` before it goes on. That makes most stages anew, but
  cannot clear the network of the noise suppression without allocating, so
  the chain then has to run unheard for `warmup_samples`.
* A stage that delays the signal comes and goes in a crossfade, and runs
  unheard for a while before it comes in (`Insert` in `chain.rs`). The Windows
  effect uses the same for the chain as a whole.
* Only the noise suppression is tied to 48 kHz, and converts for itself.
  Everything else works out its coefficients at the rate of the stream.
  Whoever has audio at a rate of its own asks `supports()` first.

**On the audio path** (everything that `VoiceChain::process`,
`set_settings`, `set_bypass` and `restart`, the engine's `AudioCallback` and
the effect's `Core::process` reach) nothing may allocate, take a lock, wait,
call the system or panic, nor go on for as long as another program likes.
`VoiceChain::new` allocates all the chain will ever need.
The noise suppression library is the exception to work around: it allocates
on the first frame it runs on a thread. So engine and effect put a frame
through a denoiser nobody hears in their first block (`WARM` in
`crates/deinklang-engine/src/engine.rs` and
`crates/deinklang-apo/src/processing.rs`). Tests with an allocator that
counts hold this, in both crates; `deinklang-dsp` has none of its own.
Whoever calls `process` hands over two buffers of the same length: it
asserts that, and a failed assertion is a panic.

## How settings reach the chain

`Config` (`crates/deinklang-service/src/config.rs`) is what the file holds.
For the chain that is the calibration, the simple controls (`macros`), the
switches of the stages, the expert parameters (`settings`), and which of the
two views is in charge. The microphone, the language and what closing the
last window does (`on_close`) are in the file as well and are nothing to the
chain.

```
simple view:  macros + calibration -> Settings, then the switches
expert view:  the stored settings as they are
both:         -> within_limits() -> the chain
```

`Config::effective_settings()` does all of this and is the only thing to ask
for what the chain is to run with. The file and the protocol keep the number
that was set; the limits (`limits` in
`crates/deinklang-dsp/src/settings.rs`) apply on the way to the chain.
`VoiceChain` does not bring its settings within them.

From there, on Linux, the settings go to the audio thread by value through a
queue without locks, and the newest is applied at the start of the next
block. For the Windows effect the audio side for Windows writes them into the
[shared block](#the-windows-effect-and-its-setup), as does the setup (`install`
and `mode`), always the whole set together with the mode, and the effect takes
them over at its next block of audio.

**The way back.** The engine publishes its meters in atomics
(`crates/deinklang-engine/src/shared.rs`), and copies the raw and the
processed signal into two queues that drop what nobody reads. The service
makes the spectrum from the processed signal. The calibration measures the
raw one, before the input gain it is to find, in frames
(`crates/deinklang-dsp/src/calibration.rs`). The service reads the meters
and works out the spectrum only while a client has said that it shows them.
The engine goes on collecting the extremes meanwhile, which is why the core
throws away what has piled up when somebody begins to look.

The Windows effect measures meters and frames as well and leaves them in the
shared block, the frames from in front of the chain and in every mode. The
setup's `status` shows the meters. The audio side for Windows hands both to
the service (`FrameReader` in `crates/deinklang-windows/src/block.rs` follows
the frames).

## The service

The service is written once for every operating system, and tested without
any. From the inside out, all in `crates/deinklang-service/src`:

| File | Knows |
| --- | --- |
| `audio.rs` | The audio side as an interface: the real engine, or one that plays a script for the tests |
| `core.rs` | The state and what can be done to it. No threads, no sockets, no clock |
| `hub.rs` | Who is connected, who is told what, and whether the service goes on once its last window has gone. No threads, sockets or clock either |
| `server.rs` | The loop that serves the connections |
| `client.rs` | The client's side of the line: finds, starts and replaces services |
| `proto.rs` | The requests and reports, as types |
| `wire.rs` | Their form on the line, and every check of what arrives |
| `host/` | What differs between systems |

**The protocol** is one JSON document per line of at most 64 KiB, with the
version of the protocol in the first line of each side. The versions have to
be equal. When the number has to be raised is said in `wire.rs` under
"Growing"; see also
[development.md](development.md#versions-of-formats).

**The window does not know whether there is a service.** It talks to a
`Link` (`link.rs`), and `crates/deinklang/src/line.rs` decides which: the
line to a service, or, where there is no place for one, the same hub and
core inside the window's process. So what is added in `core.rs` or `hub.rs`
works both ways, and what is added in `server.rs` or `client.rs` only with a
service.

**Whether a service goes on** once its last window has gone is one rule,
`goes_on_alone` in `hub.rs`, for every service, whoever started it. It goes
by what the user has set (`on_close` in the configuration), by whether an
icon in the tray stands for the program, and by whether a window started the
service or somebody who wants it to stay. The hub decides three seconds after
the window went, and holds to it until another has come and gone. Nothing
shows such an icon yet: `Hub::set_tray` is there for it, and only tests call
it. What a user sees of the rule is in the README under
[What closing the window does](../README.md#what-closing-the-window-does).

**Whose settings count** when a window comes to a service is one rule in
several places: `App::arrive` (`crates/deinklang/src/app.rs`) explains it,
`Hub::take_over` and `Config::with_changes` carry it out. What a user sees
of it is in the README under
[Building and running](../README.md#building-and-running).

## The window and its words

`crates/deinklang/src/app.rs` holds the state. Its `pass` takes in what the
service reports and sends what was changed; it runs also while the window
cannot be seen. Drawing (`draw`, `panels.rs`, `widgets.rs`) runs only when
there is a picture to make, and never changes the configuration by itself.
Controls change the window's copy of the configuration, and the next `pass`
notices the difference and sends it.

What is set once, if ever, and is no part of the sound is behind the gear in
the top bar (`menu.rs`): the language, what closing the window does, and the
way to the folder with the logs. The last two are there only where they mean
something: with an icon in the tray, which nothing shows yet, and on a system
where the program keeps logs, so far Windows. Without a service nothing can
be set. Where there are logs the settings open all the same, for the way to
them, with the rest dimmed.

Every text of the window and the command line is in one table,
`crates/deinklang-text/src/messages.rs`, with its wording in every language
side by side and what it is filled in with as typed arguments. Numbers and
units are written there too (`numbers.rs`).
`crates/deinklang/src/explain.rs` turns the reasons of service and engine
into messages. Which languages the user wants is the one question that is
asked differently on every system (`locale.rs`); Linux, other Unix systems
and Windows are asked, macOS not yet, where the program speaks English
unless told otherwise. The Windows setup tool speaks English only and keeps
its own texts.

The icon is drawn by the program itself (`icon.rs`), in the window as in the
file Windows needs, `crates/deinklang/assets/deinklang.ico`.

## The Windows effect and its setup

**The effect** (`crates/deinklang-apo`) is split in two.
`processing.rs` has the work on the audio and is free of COM, so it is
tested everywhere. `com.rs`, on Windows only, is the object the audio engine
talks to; its head explains why the tables of functions are written by hand.
No panic may leave a function the engine calls: it would end the process all
sound runs through.

What a running stream does when it is switched is decided in `processing.rs`:

* **Between chain and bypass** it fades over 20 ms, for each channel to and
  from that channel's own input. It reports `State::Chain` until the fade is
  over, because `com.rs` goes by that when the microphone falls silent: what
  the chain still lets out is then handed on as sound. On the way back the
  chain is restarted, and the microphone passes untouched for the warm-up
  (the chain's longest delay and 200 ms).
* **The probe**, being a measurement, begins and ends at once, without a fade.
  From it into the chain there is the same warm-up as from bypass.
* **The original** goes through the chain's own bypass, so it is the first
  channel on all of them, and the state stays `State::Chain`. It counts only
  while the service's beat moves: once that has stood still for five seconds
  of the stream's audio (`SERVICE_PATIENCE_S` in `block.rs`), the stream fades
  back to the chain. Otherwise a crash of the service would leave everybody
  with the untreated voice. A stream that begins has the chain until it has
  seen the beat move.

No stream reports whether it follows that wish. The setup's `status` therefore
says only that the original is asked for and whether the beat moves, for which
it waits up to about two seconds.

**The shared block** (`crates/deinklang-windows`) is a small file of 32-bit
words that all sides map into memory. The number in its name,
`shared-N.bin`, is the version of its layout (`BLOCK_FILE` in `identity.rs`).

* Settings and mode go in as one whole set with a checksum, without a lock.
  Several programs may write at the same time. The one that ends last is in
  force, and one that the others keep from ending gives up and says so. The
  effect takes only a set that is whole. Without one, a running stream keeps
  the settings it has, and a new one passes the audio on as it came.
* Reports come out. Windows may make one object of the effect for each
  stream. Each has an entry of its own for its state, as long as there is
  room, and all add to the same counters. Meters and measured frames come
  from only one of them, the reporter.
* Every user of the machine may write the file, so nothing read from it is
  trusted, and the checksum protects from nobody: the effect brings the
  settings within the limits again and bounds what it puts out.
* There is a place in it for the wish to hear the microphone as it is
  (`original`), and one for the beat of a service that looks after the
  settings. The effect goes by both. The audio side for Windows sets them, and
  with it the window.

| File | Has |
| --- | --- |
| `block.rs` | The layout, and how settings are written and read |
| `wire.rs` | The order of the settings within a set |
| `instance.rs` | What the effect does with the block while a stream runs |
| `older.rs` | What the blocks of earlier versions hold, so that the setup can carry mode and settings over and see an older effect run |
| `mapping.rs` | The file: who may do what with it, opening and mending it. On Windows only |

**The setup** (`crates/deinklang-apo-setup`) writes the registry entries
that attach the effect. The rules, in the heads of `lib.rs` and
`install.rs`: every change is in the backup file before it is made; the
audio engine is shown to run the effect by a self-test, and the registry is
never taken as proof; whatever fails is taken back. What Windows loads the
effect with only goes after the audio services were seen down with the effect off
every microphone: until then they may still hold it (`let_go` in `install.rs`).
In an update the installation that was there then comes back, also if the
self-test does not see it run. It is given up only if its library, its
microphone or its slot is not to be had, or if Windows cannot load or start
an effect for an ordinary recording with it. If putting it back fails twice,
it stays on record for the next `install`. All decisions are made against
the interfaces `Registry`, `System`, `Manager` and `Files`, and only
`src/win` calls Windows. What to do in what order is therefore tested
everywhere, against a machine in memory. The backup and the effect's library
are written by plain code outside `src/win`, which the tests run on
directories of their own.

**The setup as a helper of the window.** The window has no administrator
rights and gets none: it starts the setup with them, out of sight, and watches
it. What the two say to each other fits every platform and is in
`crates/deinklang-service/src/attach.rs`: a `Job`, the `Stage` it is at, and
the `Outcome`. An `Attacher` begins a job, on a thread of its own, and never
keeps the window waiting. For Windows that is `Setup` in
`crates/deinklang-apo-setup`, which is a library as well, for this and for the
[audio side for Windows](#the-audio-side-for-windows). The parts:

| File | Has |
| --- | --- |
| `helper.rs` | The order of it: the command line, waiting, the stages, what the exit code means, what is in the way if the setup refuses its directory, and at the end whether Windows' sound runs, unless the setup never ran |
| `exit_code.rs` | The number for each outcome |
| `progress.rs` | The file `progress.toml`, which a setup at work keeps up to date, at least once a second. A setup in a terminal does that too |
| `place.rs` | Reading in the setup's directory without administrator rights: only what the setup itself can have put there. The audio side reads through it too |
| `paths.rs` | The files the setup keeps. Their paths are only to be had after a look at whose they are, by every command: `read` in `win/mod.rs` is the way in for those that change nothing, `enter` for the others |
| `win/helper.rs` | Starting the setup, its process, and the audio services, asked without special rights |
| `win/foreground.rs` | Where the window is, and bringing it to the front |
| `services.rs` | Stopping and starting the audio services, and getting them going in the last moments of the setup |
| `ending.rs` | What the setup does not begin any more once those have begun |
| `win/session.rs` | The window nobody sees through which Windows tells the setup that the user logs off |

With `--for-window` the setup shows nothing and waits for no key, takes a
microphone by its GUID only and no library but its own, and begins no further
slot after three minutes. What it then comes to is `OutOfTime`, or `ShutsOut`
if the effect ran in one of those that were tried. That is looked at between
two slots only, so the whole can take longer: five minutes were seen with a
library that was slow to load. While the older effect is put back, the stage
is `putting-back` throughout, its test included.

If the user logs off meanwhile, the setup asks Windows to wait. On Windows 11
that was seen to work for logging off, restarting and shutting down: Windows
shows the reason with "Sign out anyway" and "Cancel", waits without ending
anything, and goes on by itself when the setup is done. If the user goes all
the same, Windows leaves the setup about one second, and about five if the end
is forced. It uses them for the sound alone (`Work::rescue`), and the thread
that changes the machine stops before its next change (`UntilTheEnd`), so that
nothing is cut off half-way that need not be; the backup has the rest. Nor
does that thread wait any more for a service to stop that has taken the request
up: the other one starts it as soon as it is down. If the service hangs while it
takes the request up, the request itself does not return before that. The sound
does not suffer, but the line in the log that nothing more is begun comes late,
or not at all. A service that was just asked to stop still says that it runs, so
it is not believed until it was seen to stop. The same goes for a console window
that is closed, for which Windows leaves about five seconds. What cannot be helped: if
an audio service takes longer to stop than Windows waits, it stays stopped,
also after the next sign-in, until `start-audio`, the next `install` or
`uninstall`, or a restart. Services of the sound card's maker that were stopped
along with the audio services stay stopped until Windows is restarted if the
setup is ended in the middle, because only that process knew of them.

A second trial on Windows 11, with the audio service held up on purpose, saw
this: let go 0.5 and 0.8 seconds after "Sign out anyway", the service was asked
to start about 25 milliseconds after it had stopped, and there was sound after
the next sign-in; let go after 2.5 seconds, it stayed stopped, and `start-audio`,
`install` and `uninstall` each brought it back. The line that nothing more is
begun was in the log 40 to 120 milliseconds after the click, if the request was
not held up. With a console window that was closed, the sound came back from a
service that was 2 and 4 seconds late, and not from one that was 7. If the
session goes on after all, the setup ends by itself about ten seconds after the
sound is seen to, for which it looks for up to thirty. That it waits for the
sound there came after the trial and is tested in memory only.

What the setup says is in `setup.log`, also what it said before it could open
that (`log.rs`), if it gets as far as writing there. It does not if the
directory is not its own or another setup is at work, nor if it ends before
there is a log it may write, for instance without administrator rights. Where
the exit code leaves the reason open, the log of the window says how to learn
it. What the window offers in which state, and what after a job, is one
table without a word or a line of drawing in it: `attach/offer.rs` in
`crates/deinklang-service`. A test of the setup runs every errand in it on every
machine its tests can make, by the command line the window uses. `Scripted` in
`attach.rs` stands in for the setup where there is none.
`crates/deinklang-apo-setup/examples/for_window.rs` does what the window does,
from a terminal.

**The window's side** is in two files of `crates/deinklang`. `attach.rs` is the
model, without a line of drawing: which page of the one dialog is on display,
what it says, which buttons it has, and what a press does. `setting_up.rs` draws
that, and the card of the first start. The rules of the model:

* One thing at a time. While a setup works, its own or somebody else's, the page
  has no button and cannot be closed, and no other job begins.
* A page, and a button that turns up on one, takes no press for 0.6 seconds: the
  second click of a double click must not agree to something.
* What came of the job is the setup's word. What is in place now is only ever
  read from the state, and not before the audio side can have seen the result:
  after two seconds at the earliest, and after eight at the latest. There is one
  exception: a removal after which the state still speaks of an unfinished
  installation has not worked, whatever the setup said.
* That Windows' sound does not run goes before whatever else came of a setup,
  with two exceptions. One that was cut short (`Outcome::CutShort`) is said to
  have been, with the sound beside it, because the job is still to be done. And
  the reason why a setup never ran (`Outcome::never_ran`) comes first: no
  permission, a part missing, or Windows did not start it. The page then gives
  that reason, and says beside it that there is no sound, and that a restart of
  the computer can bring it back.
* If the state then tells that the sound does run, whoever has started it, the
  page says that instead, and offers what helps in that state
  (`Ended::with_sound`). Not every state tells: one that is unfinished is told
  before the sound that is off (`tells_of_sound`).
* A question goes when there is nothing left to ask about, for instance because
  Deinklang was removed in a terminal meanwhile.
* A click beside the dialog closes no page. It is how the window comes to the
  front, and what came of a job is nowhere else. The same goes for the
  calibration and what it has measured (`panels::dialog`), also on Linux.
* The consent to unsigned effects is given on its page, for that errand and for
  trying the same again, and for nothing else.
* A repair goes by the setup's own record. If one has taken everything back,
  there is none any more, and to try it again is to set up the same microphone,
  by its name (`once_more` in `offer.rs`).
* What has come to the same twice is not offered a third time, but for two
  things that are up to the user: the permission (`Declined`) and the access to
  the microphone (`MicrophoneDenied`) can be given at any time, so *Try again*
  stays. A repair or an update that leaves the state it began from is not
  offered again until another one has changed something, or the effect works or
  is gone. One that Windows did not start, or that was ended from outside, does
  not count: it has tried nothing, or nobody knows what.
* If the setup says that it has put back what was there (`Outcome::WentBack`),
  that counts at once, whatever the state says then. What counts is the trouble
  the job was for, also if it is the second try and the state was another one
  when that began (`wrong_in` in the window's `attach.rs`). That Windows does
  not run the effect is only seen while something records, and until then the
  state is `Ready`: that does not end it here, but a recording that gets the
  processed voice does. The window's own counts as well: the state stays `Ready`
  with it, but the meters tell that the effect has processed audio.

The model is looked after also while the window is not drawn. It asks for a
picture four times a second while a setup works, and for one a second where the
processor draws. The displays do not get more than that either while somebody
talks meanwhile, whatever the state is: Windows may still be asking, and the
effect running as before; only what the user does with the pointer or the keyboard is
answered at once.

**When the window comes to the front** is one small table, `call` in
`attach.rs` of `crates/deinklang-service`. Right after Windows' question it takes
the front, whatever the answer was, because Windows gives that to whatever had it
before, such as the folder the window was started from. The thread that waits for
the setup does this as soon as the question is gone (`show_the_window` in
`helper.rs`, `win/foreground.rs`), and not the window, whose next picture can be
a second away. It looks once more a quarter of a second later, because the other
window can come up late. If the window is minimised, if it is still not seen in
front, or if a job ends while it is not there, its button in the taskbar flashes,
and nothing else happens: the user may be typing somewhere. The window's log
tells whether Windows refused, or agreed and did not show the window in front yet.

**Another microphone.** Where the effect can leave its microphone (`moves` in
`offer.rs`), the name in the top bar is a button. It leads to the same page as the
banner over a microphone that is gone and the page after a job that did not work.
The list leaves out the microphone the effect is on, and nothing is picked in
advance. The job names the microphone; the setup then does not try first the slot
that worked on the one before, because that was a matter of the other driver. The
microphone that was left is not looked at again.

In a window that can send the setup no sentence names a
command (`processor_here` in `explain.rs`).

**Effects that are switched off.** Windows switches the "Audio enhancements" of a
microphone off by itself once an effect has failed to start about ten times. So
`NotRunning` soon turns into `SwitchedOff`, and whoever then switches them on by
hand sees them go off again within a tenth of a second. The user can have
switched them off as well, perhaps because an effect of the driver is broken.
Both set the same value in the registry (`Disable_SysFx`), so the window does not
guess: *Repair* is offered in both states, and where the effects are off its page
says what cannot be told, that a repair switches them on, and has the button to
Windows' sound settings too. It has that button also where they are on and the
effect does not run: Windows 11 has a list there, the effect runs only with
"Device Default Effects", and a repair does not change what is chosen. That
another entry is chosen looks to the window like an effect that fails, so the
page names the right one. For a repair in vain the two states are one trouble
(`does_not_run` in the window's `attach.rs`), because the setup's own tests can
use up the ten failures.

This was seen in trials on Windows 11, with `for_window` and with the window:

* **After "Cancel" nobody hears the outcome.** The program that had started
  the setup was ended about 0.2 seconds after the sign-out began, before the
  user had chosen, while the setup went on. The window goes the same way: it has
  nothing to say against the sign-out, and Windows ends such a program without
  waiting for the others. It could only stay by holding the sign-out up itself,
  for which it has no reason. When it starts and finds `progress.toml`
  with a beat that goes up, a setup is at work that it did not begin, and the
  backup says afterwards what is installed. The audio side goes by both
  already: once it has seen the beat go up, it says that a setup is at work
  and how far that is, while the backup names no slot or the sound is off.
  Before that it is connecting, because the file may have been left behind.
  Then it says how the installation is. It does not say what came of the job.
  The file can be empty for a moment just after it is made. `progress::read`
  then returns nothing, as if there were no file, so one look is not enough to
  say that no setup is at work.
* **The question for administrator rights may open behind other windows**, as
  a button in the taskbar only. It then has no time-out (six minutes were
  seen), and the job stays at `Asking`. In front it is taken for declined
  after about two minutes. With the window as its owner (`Setup::new`) it came
  in front every time.
* **After the question another window is in front.** The owner does not get the
  front back by itself. `SetForegroundWindow` right after `ShellExecuteExW` has
  returned gave it back in a small program; in the window itself this has still
  to be tried.
* **`MicrophoneUnavailable` can also mean that the older effect is back**,
  because the new one could not be tested. Only the backup tells that from a
  microphone without the effect. The audio side goes by it, so its state is
  another one in each of the two.
* **`Done` after a removal does not say that a file is left**, because some
  program has the library open. It does no harm, the log says so, and the
  next `uninstall` removes it.

## The audio side for Windows

`Effect` in `crates/deinklang-effect` is to the service what the engine is on
Linux, behind the same interface (`Audio` in
`crates/deinklang-service/src/audio.rs`). It processes nothing. It keeps the
user's settings in the shared block, says how the effect is doing, and hands
out the meters and frames that are in there.

Everything it wants to know of Windows it asks of `Senses` (`senses.rs`), which
does not keep the window waiting. Behind it are threads (`threads.rs`): one looks
at the machine twice a second (`looking.rs`), one records (`recorder.rs`), and
the shared block is opened on one of its own each time, because another
program can hold that up. What they ask of Windows, and nothing else, is in
`win.rs`, most of it with the code of the setup; the tests put a machine they
make up in its place. None of it runs on the window's thread, which is lent to
the part of Windows that the clipboard and dragging need (`OleInitialize`) and
is refused the audio API.

* **Who may write.** Only the process that has the claim, for the user who is in
  front of the machine, and only while the installation is whole. Everybody
  else holds neither the block nor a recording. What somebody else wrote there
  is put right within a second or so.
* **What is installed** is read from the setup's backup (`installation.rs`),
  if directory and file are the setup's (`place.rs` in the setup's crate).
  One that names no slot is being changed as long as that file has changed, or
  the beat in `progress.toml` next to it has gone up, within five seconds, and
  was left behind otherwise. One that a newer version has made or left is told
  by the rule by which the setup refuses to touch it (`replace::newer_than`).
* **Its own recording** runs only while somebody looks or calibrates, because
  the effect works only while a program records. It is of a kind the self-test
  saw go through the effect (`recording.rs`), and the spectrum is made of it.
  The calibration takes the effect's frames instead.
* **Sound that is off** (`Silence`) is said once it has been off for five
  seconds with no setup at work, and before whatever is wrong with the
  microphone, which nobody can judge without sound. Only an installation that is
  unfinished goes before it: the setup that repairs it starts the sound first.
  While a setup starts the sound, the state says that a setup is at work, also
  if it is the window's own.
* **How it is doing** is one table (`state.rs`), read from the top. That the
  microphone is unplugged goes before an older effect on it, because an update
  cannot be tested then and would come to nothing. What stands still is only
  known by watching it (`motion.rs`): that Windows does not run the effect is
  said after two seconds in which it should have run. If Windows
  has the effects of the microphone switched off, only a stream that began
  after that proves that ours runs all the same: Windows may let one that ran
  before keep it until it ends. So an effect that does run in spite of the
  switch can be called switched off until Windows makes a new instance of it.
  In the endpoint slot all recordings are expected to share one, the program's
  own among them: while the window records, it can stay that way however many
  calls begin.
* **At the end** it switches the effect to bypass if somebody asked the program
  to end, which gives the microphone back. If the shared block is still being
  opened at that moment, or failed to open, it goes on trying for 15 seconds;
  the window stands still for that long. If the block cannot be had by then, or
  other programs write to it all the time, the voice stays processed, and the
  log says so. It says so at once if the installation is damaged, unfinished,
  of another version of the block or being changed by a setup, because it can
  tell that one nothing. It writes nothing where there is nothing of its user's
  to give back. If the window is closed with `on_close = "background"`, the
  voice stays processed, and it writes only if the original was to be heard:
  then that this has ended. The hub does the same on every system when its last
  window goes (`Hub::disconnect`). If the block was not open yet, the effect
  goes on as it was told before, which the log says. Logging off ends the
  process without any of this: nothing is written, and an original that was to
  be heard ends when the effect has missed the beat for some five seconds.
* **At rest.** While one measurement looks like the last (`still.rs` in
  `crates/deinklang-service`), whoever watches is told once a second. The window
  on Windows is the clock of its own hub, and eframe draws a frame for each time
  it looks. So it looks once a second then, too, and the thread that records
  wakes it when the sound becomes louder or quieter. What the effect holds back
  is not in that recording and shows with the next look.

## The platform layers

| What | Where | Linux | Windows | Others |
| --- | --- | --- | --- | --- |
| Microphone in, virtual microphone out | `crates/deinklang-engine/src/backend` | PipeWire | none: the effect takes its place, see [above](#the-audio-side-for-windows) | none |
| One service per user, the way to it, starting and ending it | `crates/deinklang-service/src/host` | lock file, Unix socket, signals | lock file, named pipe; not told to end yet, and only the lock in use | none |
| Attaching to a microphone, where that is a step of its own (`Attacher`) | `crates/deinklang-apo-setup` | nothing to attach | the setup, started with administrator rights | none |
| Console, dialog, window options, graphics adapter, showing the folder with the logs and pages of the system's settings, whether the screen is locked; which audio side it is, and what makes a program without a service the only one | `crates/deinklang/src/native` | shared `other.rs` | `windows.rs` | shared `other.rs` |
| What Windows says of its microphones, its sessions and its user | `crates/deinklang-effect/src/threads.rs` (`Platform`) | none | `win.rs` | none |
| Language the user wants | `crates/deinklang-text/src/locale.rs` | variables | Windows' list | variables on Unix, not macOS |
| Place of the files | `crates/deinklang-service/src/paths.rs` | XDG directories | `%APPDATA%`, `%LOCALAPPDATA%` | macOS its own, else XDG |

Outside these places (and the Windows crates) no code should ask which
system it is on. What a new platform has to provide is in the texts at the
head of `backend/mod.rs` and `host/mod.rs`, under "Porting", and of
`native/mod.rs`. A platform without a layer still builds: `unsupported.rs`
takes its place, and the window says that there is no sound.

The service has a layer for Linux (`host/linux.rs`), one for Windows
(`host/windows.rs`), and a stand-in in memory for the tests (`host/memory.rs`).
What they have in common is there once: starting the program again as a service
(`host/program.rs`), and the tests of what each has to do (`host/contract.rs`).
On Windows a locked file makes a service the only one of its user, and a named
pipe with the user's identifier in its name leads to it. Who may open the pipe
is described in the same terms as for the files of the shared block
(`security.rs` in `deinklang-windows`), and both ends check it before a word
is said.

The Windows layer is tested. But for its lock, though, the program still takes
`unsupported.rs` there: a service that nobody tells of the end of the session
would lose what was changed last.

## Where a change belongs

So that every platform gets it, put it as far inside as it will go:

| Change | Place |
| --- | --- |
| How the voice sounds | `deinklang-dsp`, never in a caller of the chain |
| What is remembered, or how a control works on the parameters | `Config` in `deinklang-service`, `Macros` in `deinklang-dsp` |
| What the program does without being asked, or for several windows | `core.rs`, or `hub.rs` if it depends on who is connected |
| What is shown | `deinklang`, with its words in `deinklang-text` |
| Which button a state has, and what follows a job of the setup | `attach/offer.rs` in `deinklang-service` |
| Something only one system does | Behind the interface of the layer above, with the same question answered for every system |

**A new parameter of the chain** touches the most places. The compiler
finds some of them, because the structs are taken apart by name; the others
are listed here:

1. The settings struct of the stage in `deinklang-dsp`, with a default, so
   that older files load, and its range in `within_limits`.
2. The configuration has a new key: raise `PROTOCOL` in
   `crates/deinklang-service/src/wire.rs`. A test there fails until it is
   done, and says what else to bring up to date.
3. The words for the Windows effect: `crates/deinklang-windows/src/wire.rs`
   (at the end, so that the words before keep their places). The sets in
   `block.rs` have room for exactly these words, so `SET` grows with them,
   which the compiler asks for. The block gets a new version, and
   `older.rs` has to give the parameter its default where an older block
   lacks it. What else belongs to that is in
   [development.md](development.md#versions-of-formats).
4. The control in `crates/deinklang/src/panels.rs`, with its texts. If its
   range is new, the test
   `the_extremes_of_the_program_s_controls_cross_unchanged` in
   `crates/deinklang-windows/src/wire.rs` has to know it.

**A new stage** also has to be made anew in `VoiceChain::restart`, or what it
heard before a pause is heard after it. The compiler does not ask for that. The
test `a_restart_leaves_nothing_of_the_past_in_any_stage` does, if the settings
it uses switch the stage on. If the stage delays the signal, its delay belongs
in `Settings::latency_samples` and `VoiceChain::warmup_samples`.

**A new meter** goes through `Meters` (`chain.rs`), `merge` in the engine,
`shared.rs` (`MeterSnapshot::of` is for both audio sides), the service's `proto.rs` and `wire.rs` (with a new `PROTOCOL`,
unless the field may be missing there), `both` in `app.rs` and, for the
effect, `Levels` in `block.rs`, `Instance::publish` in `instance.rs` and
`extremes` in `crates/deinklang-effect/src/effect.rs`, with a new [version](development.md#versions-of-formats) of the block. Every user
of the machine can read it there: the README under
[Known limits](../README.md#known-limits) and `SECURITY.md` say what they
learn.

**A new request** goes through `proto.rs`, `wire.rs` (with a new `PROTOCOL`)
and `Hub::handle`; a new report through `proto.rs`, `wire.rs`, `mailbox.rs`
and `App::pass`.
