# A first trial on a real PC

Deinklang on Windows has run in a virtual machine only. This sheet is for
the first trial with real hardware. It is to answer two questions:

1. Does Windows load the effect on your microphone?
2. Do your voice chat and your games get the processed voice?

"No" is as useful an answer as "yes". Everything here is typed into a
terminal. The window that is in the package too comes last, in section 8: it
writes its own settings into the effect, so leave it closed until then. Half an
hour is enough. **Not during a call,
a recording or a game**: setting up and removing interrupt all sound.

## 1. Look up first

* **The version of Windows.** Press Windows+R, type `winver`, and note the
  version and the OS build ("26H2", "26300.1234"). Only 64-bit Intel or AMD
  is supported.
* **Smart App Control.** Windows Security > App & browser control > Smart
  App Control. If it is on, it blocks this package, which is not signed;
  there is no exception for a single program. Then decide whether the trial
  is worth switching it off for. It protects the whole PC, and not every
  state of Windows 11 lets you switch it on again without setting Windows
  up anew. Read what Windows says when you go to switch it off, and stop
  there if it says that there is no way back. Installing the updates of
  Windows first may change that.
* **Access to the microphone.** Settings > Privacy & security > Microphone:
  "Let desktop apps access your microphone" has to be on.
* **The microphone's format.** Settings > System > Sound > your microphone >
  Format: note the number of channels and the rate. Only the first channel
  is processed and goes to all channels, so on an interface with several
  inputs the microphone has to be plugged into the first.

## 2. Get the package ready

The package is the artifact `deinklang-windows` of a run of the workflow
"CI" on GitHub (it needs a login there and is deleted after 30 days). Take
it from a [run on `main`](https://github.com/ylabonte/deinklang/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush)
(the event has to be "push", not a pull request) in which the job "Windows
package on Windows" is green: there this very library was loaded and tested
on a Windows server.

1. Windows marks what comes from the internet. Right-click the zip file >
   Properties > Unblock, if that is offered.
2. Extract the whole zip file into a folder of its own.
3. Right-click into the folder > Open in Terminal. Every command below is
   typed there.

| File | What it is |
| --- | --- |
| `deinklang-apo-setup.exe` | The setup, a program for the terminal, with the effect inside |
| `deinklang.exe` | The window, for section 8 |
| `windows-trial.txt` | This sheet; its last line names the source |
| `LICENSE.txt` | The licence of Deinklang |
| `third-party-licences.txt` | Those of what is built into it |
| `rust-library-licences.html` | Those of Rust's standard library |

## 3. See what is there

```
.\deinklang-apo-setup list
.\deinklang-apo-setup status
```

Neither changes anything. `list` numbers the microphones and shows whether
each is active and which effects its driver has registered:

```text
1. Microphone (Scarlett 2i2 USB) (active)
   {6b4e9d1c-0001-4a5b-8c7d-112233445566}
   no effects (the driver registers none: no FxProperties key)
```

`status` should begin with `Not installed (there is no backup).` Look at the
line `DisableProtectedAudioDG` as well. If it says `1`, another program has
set the switch of section 5 already.

Keep the text of both; you need it for comparison at the end.

## 4. Install

Close voice chats, games, browsers and recorders. The self-test cannot tell
kinds of stream apart while another program uses the microphone.

```
.\deinklang-apo-setup install --endpoint 1
```

Instead of `1`, take the number that `list` gave your microphone. Windows
asks for administrator rights, and the work goes on in a second window. It
takes one or two minutes. **Leave that window open** until it says
`Press Enter to close this window.` Then it is done and can be closed in any
way; the first window says in short what came of it.

What happens:

* First your microphone is opened once for a moment, before anything is
  changed. If it cannot be recorded from, the setup says why and ends with
  `Nothing was changed.`, or `Nothing else was changed.` if it had to put
  something back that Windows had lost.
* **All sound stops** for a few seconds, at least once and again for every
  place in which the effect is tried (four at most). Programs that were
  playing or recording may have to be started again.
* In every such place your microphone is opened four times for a moment, or
  for up to five seconds if it starts slowly. Nothing it hears is kept.
* If the effect runs, it stays. If not, everything is taken back by itself.

This is what success looks like. The line `Installed as ...` names the place
the effect got; there are also `legacy pre-mix effect (LFX)`, `stream effect
(SFX)` and `mode effect (MFX)`:

```text
  default             the effect ran
  communications      the effect ran
  raw                 the effect ran
  communications+raw  the effect ran
Installed as endpoint effect (EFX).
```

Other answers for a kind of stream:

* `the effect did NOT run`: the microphone delivered, and its audio did not
  pass through the effect.
* `not conclusive: hardly any audio arrived from the microphone`: there was
  nothing the effect could have worked on. This says nothing about the
  effect.
* `not conclusive: the effect was already running for another program`.
* `nothing to test: the microphone does not offer it`. Many microphones
  offer no raw mode; that is no fault, and no program misses the effect
  because of it.
* `did NOT open, Windows could not load or start an effect`, with Windows'
  reason. The microphone is not to blame. If the first kind, `default`,
  says so, the setup adds `With the effect in this slot an ordinary
  recording does not open`. If it is another kind and the effect ran for
  the rest, it adds `The effect runs in this slot, but a recording of the
  kind` and names it. Either way it tries the next place: no place is kept
  in which programs may be left without the microphone. Note the reason.
* `could not be tested`, with the reason.

The first kind, `default`, is how an ordinary program records. If hardly any
audio arrived there, or it could not be tested, no further place is tried,
whatever the other kinds showed, and everything is taken back. The setup then
says one of these:

* `Not enough audio arrived from the microphone`. This comes after `hardly any
  audio arrived from the microphone`, and after `could not be tested` if
  Windows' reason is that the microphone is gone or in use. Check that it
  works in another program, for instance the Windows sound settings, and
  install again.
* `An ordinary recording opened before the installation and does not open`.
  This comes after `could not be tested` with any other reason, for instance
  that access is denied. Such a reason fits the effect as well as the
  microphone, and the setup says how to find out which it is.

Installed? Go on with section 6.

## 5. If nothing loaded

Then it says `The audio engine did not run the effect in any slot.` and
`Everything is as it was before.` You can stop here; that is a result.
`The registry is as it was before.` in place of the second line means that a
microphone did not open or could not be tried, and
`What the installation changed is taken back.` that the setup cannot tell
whether Windows still has all its notes on the microphone. Lines near the end
then name each microphone and what was seen of it: that it
`did not open for an ordinary recording when this setup last tried it`, with
the reason, or `Not looked at in the end`. If a later line says that the
microphone `opened for an ordinary recording when this setup last tried it`, that
one counts. After
`Deinklang's effect is off the microphone, but the backup was kept` it is not
certain that every microphone will open; the last lines name each this is about
(`stays in the backup`). Send `setup.log` (section 10); if the
backup was kept, run `uninstall` too.

Windows keeps notes on the audio formats of every microphone, and without them no
program can record from it. If an effect of the driver is broken, Windows can lose
them. The setup has a copy, puts them back and says so: `Windows had lost`, with
their number. If a line at the end says that the microphone
`may stop at the next voice chat`, they are back, but that effect can make Windows
lose them again. That line says what to do then. Send `setup.log` (section 10)
in both cases.

If it says `The audio engine ran the effect, but in no slot that leaves every
kind of recording working` instead, everything was taken back as well, but the
rest of this section does not help: the effect did load. The driver's own
effects may be the cause. Send `setup.log` (section 10).

Unless Windows named another reason in the lines above, the likely one is
that it refuses effects that are not signed by Microsoft. There is a switch
for that, `DisableProtectedAudioDG`. It is never set unless you ask for it.
**What it costs:**

* It counts for the whole PC, not only for this microphone.
* Films, music or programs with copy protection may refuse to play while it
  is set.
* The audio engine then loads unsigned effects of any other program too, if
  one was installed with administrator rights.

`uninstall` puts the switch back to what it was. If you accept that:

```
.\deinklang-apo-setup install --endpoint 1 --allow-unsigned
```

If that loads nothing either, some machines take up a new effect only after
a restart. This leaves the effect in place without testing it:

```
.\deinklang-apo-setup install --endpoint 1 --allow-unsigned --slot efx --no-verify
```

Restart the PC, then see whether it runs:

```
.\deinklang-apo-setup selftest
```

If it still did not run anywhere, remove it (section 9).

## 6. Who gets the effect?

After the installation the effect is in probe mode: it makes the microphone
12 dB quieter and does nothing else. That is easy to hear, and these two
commands switch it at once, also while a program is recording:

```
.\deinklang-apo-setup mode bypass
.\deinklang-apo-setup mode probe
```

`bypass` leaves the signal alone. If either says that something is wrong
with the shared block, note the message: it also says what helps.

Try a recorder first, then your voice chat, then the voice chat of one game,
**one at a time with the others closed**:

1. Switch off what the program does to the volume by itself (automatic gain
   control, noise suppression, automatic input sensitivity). It would even
   out the difference you are listening for.
2. Use its own microphone test, or record yourself.
3. Speak evenly and switch between `bypass` and `probe`. Does the voice get
   clearly quieter with `probe`? Then this program gets the effect.
4. While it is recording, run `status` and keep the text:

```
.\deinklang-apo-setup status
```

It should say `The effect is processing audio right now: probe mode, 12 dB
quieter`. `Last stream` shows the rate and the number of channels the effect
works with.

A program that opens the microphone in exclusive mode gets past every effect
of Windows. How the cheat protection of games takes to an effect in the
Windows audio engine has not been tried; if you want to be careful, take a
game without one.

## 7. How does it sound?

```
.\deinklang-apo-setup mode chain
```

This runs the voice chain with its default settings, which know neither your
microphone nor your room. For a fair impression use a configuration that was
calibrated on Linux with the same microphone, the same interface and the
same position of its gain knob. There it is in
`~/.config/deinklang/config.toml`; copy the file into the folder of the
package:

```
.\deinklang-apo-setup mode chain --config config.toml
```

Listen to a recording of yourself: hum, crackling, gaps, cut-off beginnings
of words, a voice that is too loud or too quiet? If there is silence, look
whether the microphone is on the first input. If `status` says `NOT the voice
chain`, the microphone runs at a rate the chain does not support; the line
names those it does.

Then run `status` three times and keep the text: while a program records, a
moment after it was closed, and with everything closed.

You may leave the effect installed for a few days, also across restarts of
the PC. It goes on in the mode and with the settings it was given last.

## 8. The window

Start `deinklang.exe`. It takes over at once: the effect runs the voice chain
with the window's settings, whatever `mode` said before, and `mode` cannot
change that while the window is open. Look at these:

* Next to the status is the name of your microphone. The status says
  `Active` while another program records, and `Ready` otherwise.
* The levels and the spectrum move when you speak, also while your voice chat
  is using the microphone. For that the window records by itself for as long
  as it is open; Windows shows that the microphone is in use. It stops while the
  window is minimised or the screen is locked, unless it calibrates, and not
  while others cover it.
* `Calibrate` measures your room and your voice. Then listen to a recording of
  yourself once more.
* `Hear original` lets every program hear the untreated microphone until you
  switch it off or close the window. Closing it ends that at once: whoever
  listens hears the processed voice again.
* Start the program a second time: it should say that it is already open.

Closing the window leaves the voice processed, with the settings it has then.

If something of this is different, `%LOCALAPPDATA%\deinklang\window.log` may
say why.

## 9. Take everything back

Close the window and what uses the microphone. All sound stops once more for a few seconds.

```
.\deinklang-apo-setup uninstall
```

Windows asks for administrator rights again, and the work goes on in a
second window. There the line `Deinklang's effect is removed.` should
appear. Then run `list` and `status` again and compare them with section 3.
If it says `Not everything could be put back` or
`Deinklang's effect is off the microphone, but the backup was kept`, run
`uninstall` again, with the microphone plugged in and no other program using
it; the record of what is left is kept, and `status` begins with
`Not installed. The backup is only kept` if it is only that. The second line can
also come if the microphone is in order but unplugged. The last lines name every
microphone this is about, which may be one the effect was on before. If it says
so a second time, send `setup.log` (section 10). While it works, it records from the
microphone for a moment, to see whether it opens, and the sound may stop a
second time. If a line at the end says that a microphone
`did not open for an ordinary recording when this setup last tried it`, it has
the reason too. Send `setup.log` (section 10). `Not looked at in the end` names a
microphone that nobody tried, mostly because Windows did not offer it: plug it
in and try it in another program.

What the installation changes, and what `uninstall` does with it:

| What | Afterwards |
| --- | --- |
| `%ProgramFiles%\Deinklang\deinklang_apo-….dll` (the effect; the name says which build) | removed |
| `%ProgramData%\Deinklang\shared-3.bin` (mode, settings, levels) | removed |
| `%ProgramData%\Deinklang\backup.toml`, `backup.toml.old` (the values before, and a copy of them) | removed |
| `%ProgramData%\Deinklang\progress.toml` (how far the setup is) | removed; there only while it works |
| `%ProgramData%\Deinklang\setup.log` | **stays**, see below |
| `%ProgramData%\Deinklang\setup.lock` (empty) | **stays** |
| Registry: the effects of this one microphone (`FxProperties`) | as before, but see section "If something goes wrong" on "Audio enhancements" |
| Registry: Windows' notes on the audio formats (`Properties`) | Windows' own; missing ones are put back |
| Registry: two keys that make the effect known to Windows | removed |
| Registry: `DisableProtectedAudioDG`, with `--allow-unsigned` only | as before |

A registry value that something else has changed in the meantime is left
alone and named. The two keys are, below `HKEY_LOCAL_MACHINE`:

```text
SOFTWARE\Classes\CLSID\{00FC2DDE-A6EB-4EA6-AD32-98820846177C}
SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{00FC2DDE-A6EB-4EA6-AD32-98820846177C}
```

When you have copied `setup.log`, you can delete `%ProgramData%\Deinklang`
and the folder of the package. If you switched Smart App Control off for the
trial, switch it on again.

## If something goes wrong

* **No sound.** Type the command below, or restart the PC. In a terminal
  that was started as administrator, `net start audiosrv` does the same.

```
.\deinklang-apo-setup start-audio
```

* **The window was closed in the middle, or the PC went down.** Run `status`.
  If its first line says `did not finish`, run `install`; the window says the
  same. It puts back what was changed up to then and installs anew. If an
  earlier package was being replaced, it brings that back should the new one
  not stay; `uninstall` would remove both. If it says
  `The backup cannot be read`, it cannot be told whether anything has to be
  put back; it names the reason.
  If it says neither, nothing has to be put back.
* **The microphone is silent or sounds wrong.** `mode bypass` takes the
  processing out at once, `uninstall` the whole effect.
* **`Deinklang is installed already`.** This very build is, and it runs;
  there is nothing to do. `install --replace` installs it anew.
* **`Audio enhancements are switched off for this microphone`.** That is the
  switch in the microphone's Windows sound settings; Windows also sets it by
  itself after an effect failed to start ten times. In most places Windows
  then runs no effect. The endpoint effect (EFX) was seen to run all the
  same, on one version of Windows 11; the rest of the message says whether
  yours was seen to run. If it does not run, `install` switches the
  enhancements on again. Installing another build or with `--replace` does
  that in any case. `uninstall` puts the switch back to what it was before, and
  looks whether the microphone opens with that. If it does not, or cannot be
  tried because it is unplugged or in use, the enhancements stay off, and it
  says `They stay off`. Where nothing is installed any more, the setup leaves
  the switch alone.
* **The microphone does not open any more in any program.** If Windows cannot
  load the installed effect, for instance after an update of Windows,
  `install` notices that and installs it anew. `uninstall` removes it.
* **An earlier package is still installed.** `install` replaces it, and
  keeps the microphone, the mode and the settings. If the new effect does
  not run, the setup puts the earlier one back and says so. It then stays,
  even if its test did not show that it works; the second window says what
  was seen:
  * `It is in place again, but the test did not see it run`: restart the PC
    and run `selftest`.
  * `It is in place again, but an ordinary recording does not open now`: try
    the microphone in another program. If it does not work there either, run
    `uninstall`.
  * `Whether it works could not be told`: listen for yourself.
  * `The mode and the settings that the effect had before could not be put
    back`: it runs with what is there instead. `status` shows the mode, and
    `mode` sets it.

  Only if Windows says that it could not load or start an effect for an
  ordinary recording with the earlier one too, or if its library or its
  microphone is gone, it goes as well. Both windows then say `Deinklang is
  not installed any more, neither the new build nor the one before.` If the
  second window says `The effect that was there before could not be put back`,
  nothing is on the microphone, but the earlier one is not lost: run
  `install` again.
* **`The library of another build stays for now`.** That is no harm: some
  program still had the old file open, and the next `install` or `uninstall`
  tries again.
* **`The setup ended before it was done`.** The second window was closed too
  early or ended by force. Do what the next lines say, and run `start-audio`
  if there is no sound. After `Nothing is known that would have to be put
  back`, do not run `uninstall` unless you want to remove what is installed.
  After `Whether anything has to be put back cannot be told`, run `status`: it
  says why the backup cannot be read.
* **`An installation or a removal of Deinklang did not finish`.** If no other
  window of the setup is open, run `install`; it puts back what was changed and
  then installs anew. `uninstall` only puts it back. If there is no sound, run
  `start-audio`.
* **`The installation that was there before is kept`.** An earlier package
  was being replaced. Run `install`: it brings the earlier one back if the
  new one does not stay. `uninstall` removes both. Once you have run that, the
  earlier one does not come back: if it did not get through, run `uninstall`
  again.
* **`Another setup of Deinklang is at work`.** Another window of the setup
  is still open and working. Wait for it.
* **The microphone `cannot be recorded from`.** Windows does not let desktop
  apps use it: see "Access to the microphone" in section 1.
* **Windows says that it blocked the program.** Smart App Control is on, or
  the zip file was not unblocked (sections 1 and 2). Nothing was changed.

## 10. What to send back

* The version of Windows, and whether Smart App Control was on.
* The microphone or interface, the format from section 1, and the last line
  of `windows-trial.txt`, which names the build.
* The text of `list` and `status` from sections 3, 6, 7 and 9, and of
  `selftest` if you ran it.
* `setup.log`: type `%ProgramData%\Deinklang` into the address bar of the
  Explorer. It holds everything `install` and `uninstall` said and did.
* For each program you tried: did it get quieter in probe mode?
* How it sounded, in your own words.
* What in the window was not as section 8 says, with `window.log`.

**Before you send it**, look through the text; issues on GitHub are public.

* `list` names every microphone Windows knows, also earlier ones. The name
  of a headset or a phone can contain a person's name. The log names the
  microphone you installed on. Replace what you do not want to show.
* The long numbers in braces below the names stand for the devices of this
  one PC. You can shorten them.
* Copy only what the setup printed: the terminal's own prompt usually
  contains your user name.
* Write the version of Windows down instead of sending a picture of the
  `winver` window, which can show who Windows is licensed to.
* Do not send `config.toml` or a recording of your voice; neither is needed.
