//! What the setup tells the user in more than a line.

use std::io;

use deinklang_service::attach::Outcome;
use deinklang_windows::Mode;

use crate::retry::in_use;
use crate::seen::Kept;
use crate::selftest::StreamFault;
use crate::shared_block::Installation;

pub const USAGE: &str = "\
Attaches Deinklang's voice processing to a microphone as an effect of Windows.

  deinklang-apo-setup list
      The microphones Windows knows, with their effects.
  deinklang-apo-setup status
      What is installed, and whether the effect is running.
  deinklang-apo-setup install [--endpoint WHICH] [--allow-unsigned]
                              [--mode MODE] [--slot SLOT] [--no-verify]
                              [--replace] [--downgrade] [--library FILE]
      Attaches the effect to one microphone and tests it. An effect of
      another build that is installed is replaced; if the new one does not
      run, the one before comes back.
      --endpoint WHICH  the number, the GUID or a part of the name from
                        `list`. PowerShell needs quotes around a GUID:
                        \"{...}\". If the effect is installed, it stays on its
                        microphone without this, and moves with it.
      --allow-unsigned  set the switch that lets Windows load effects that
                        are not signed by Microsoft (see below)
      --mode MODE       probe, chain or bypass; without this the mode it is
                        in already, or probe the first time
      --slot SLOT       efx, lfx, sfx or mfx: use this effect slot only
                        instead of trying them in turn
      --no-verify       keep the registration without testing it
      --replace         install anew even if everything is in place
      --downgrade       allow an older version in place of a newer one
      --library FILE    install this library instead of the one inside this
                        program, for trying one out
  deinklang-apo-setup uninstall
      Removes the effect and restores what the installation changed.
  deinklang-apo-setup start-audio
      Starts the Windows audio services, if an interrupted installation
      left the computer without sound.
  deinklang-apo-setup selftest
      Opens the microphone in four ways and reports whether the effect ran.
  deinklang-apo-setup mode MODE [--config FILE]
      Switches the running effect: probe turns the microphone down by 12 dB
      and nothing else, chain runs the voice chain, bypass does nothing.
      FILE is a Deinklang configuration (config.toml) to take the settings
      of the chain from.

`install` and `uninstall` change the registry of the machine and restart the
Windows audio services; they and `start-audio` ask for administrator rights.
`install` checks the microphone before it changes anything. Every change is
recorded in %ProgramData%\\Deinklang\\backup.toml before it is made, and
everything that is done is written to %ProgramData%\\Deinklang\\setup.log.
";

/// What the switch is, said when the installation goes on without it.
pub const SWITCH_EXPLAINED: &str = "\
About unsigned effects: Windows can run its audio engine in a protected \
environment that only loads effects signed through Microsoft's hardware \
programme. Deinklang's effect is not signed. The registry value \
DisableProtectedAudioDG, which Microsoft documents as a test setting, takes \
the audio engine out of that environment, for the whole machine and not \
only for this microphone. The price: programs that insist on a protected \
audio path, as some copy-protected (DRM) playback does, may refuse to play \
while it is set. It is not set, and this installation leaves it alone. \
Reports differ on whether current Windows needs it, so the self-test below \
decides. If nothing loads, run `install` again with --allow-unsigned: that \
sets the value, records what it was, and `uninstall` puts it back.";

pub const SWITCH_SET: &str = "\
DisableProtectedAudioDG is set now, as asked with --allow-unsigned: the audio \
engine of this machine loads unsigned effects, and copy-protected (DRM) \
playback may refuse to play until `uninstall` puts the value back.";

pub const SWITCH_ALREADY_SET: &str = "\
DisableProtectedAudioDG is set already (by another program or by hand): \
unsigned effects can load. It is left as it is, also on `uninstall`.";

pub const SWITCH_RESTORED: &str = "\
DisableProtectedAudioDG was put back to what it was before the installation. \
Another unsigned audio effect that was installed since may need it.";

/// `way_on` is what to do about it: [`PUT_BACK`] where `uninstall` says this,
/// and [`finish`] where `install` does.
pub fn undo_incomplete(way_on: &str) -> String {
    format!(
        "Not everything could be put back, so nothing else was removed: the effect stays \
         registered and its library stays where it is, because a microphone that still names an \
         effect Windows cannot find loses all its effects. The backup was kept: it lists what is \
         left. {way_on}"
    )
}

/// Said where the effect is off every microphone, but the audio services were
/// not seen to stop after that. A restart of the computer helps if what kept them
/// running is gone then. It does not if a service that depends on them never takes a
/// stop: then nothing finishes before that one is out of the way.
pub fn still_held(older_kept: bool) -> String {
    let way_on = if older_kept {
        OLDER_KEPT
    } else {
        "Then run `uninstall`: it removes them."
    };
    format!(
        "The effect is off the microphone, but the Windows audio services did not stop after \
         that, so they may still be using it. Its registration and its library stay for now: \
         without them no program might be able to record from the microphone. The backup was \
         kept. Restart the computer. {way_on} If it ends like this again, `setup.log` names the \
         service that does not stop. If it is not one of Windows' own, disable it in the list \
         of services, restart, and try once more."
    )
}

/// What to do about a removal that did not get through.
pub const PUT_BACK: &str = "Run `uninstall`: it puts back what was changed.";

/// The same if the backup names an installation that was to be replaced
/// ([`crate::journal::Backup::keeps_older`]): `uninstall` would cost it.
pub const OLDER_KEPT: &str = "\
The installation that was there before is kept. Run `install`: it tries the \
new build once more and, if that does not stay, brings the one before back if \
it still can. `uninstall` removes that one too.";

/// What to do about an installation or a removal that did not finish. The
/// window gives the same advice (`ProcessorIncomplete` and
/// `ProcessorHalfReplaced` in `deinklang-text`):
/// `install` is right whatever was interrupted, and `uninstall` is for whoever
/// wants it gone.
pub const FINISH: &str = "\
Run `install`: it puts back what was changed and then installs anew. \
`uninstall` only puts it back.";

pub fn finish(older_kept: bool) -> &'static str {
    if older_kept { OLDER_KEPT } else { FINISH }
}

/// What to do if the setup ended before it was done, and the backup tells of
/// nothing unfinished: it had changed nothing yet, or was done but for the
/// last words. Not `uninstall`, which would remove what is installed.
pub const NOTHING_OPEN: &str = "\
Nothing is known that would have to be put back. `status` says what is \
installed now; if that is not what you asked for, run the same command again.";

/// The same if the backup cannot be read, so that it tells nothing.
pub const OPEN_UNKNOWN: &str = "\
Whether anything has to be put back cannot be told, because the backup cannot \
be read. `status` says more.";

/// Said before the audio services stop for the first time. `watched` is
/// whether there is a window in which somebody reads it, and `way_on` what to
/// do if this ends in the middle, as in [`undo_incomplete`].
pub fn sound_pauses(watched: bool, way_on: &str) -> String {
    // It is not kept for good: only until the new one is whole.
    let way_on = if way_on == OLDER_KEPT {
        "Run `install` again then: until this is done the installation that was there before is \
         kept, and `uninstall` would remove it too."
    } else {
        way_on
    };
    let early = if watched {
        "Keep this window open until it says what came of it. If it is closed before that"
    } else {
        "If the setup is ended before it is done"
    };
    format!(
        "The Windows audio services are stopped and started while this runs: sound pauses for a \
         moment, more than once. {early}, the work is left half done. {way_on} A restart of the \
         computer brings the sound back in any case."
    )
}

/// Said where the setup ends without having touched the audio services,
/// which an earlier run may have left stopped.
pub const WITHOUT_SOUND: &str = "\
If this computer has no sound, `start-audio` starts the audio services.";

/// Said when an ordinary recording does not open or not deliver enough to
/// tell by, whatever came of the other kinds.
pub const UNTESTABLE: &str = "\
Not enough audio arrived from the microphone in an ordinary recording, so \
the effect cannot be judged: the microphone may have been unplugged, may start \
slowly or stall, or another program keeps it to itself. No other slot is \
tried, and the installation does not stay without this test. Check that the \
microphone works in another program, and run `install` again. If it works \
there and this ends the same way again, the effect may be the cause.";

/// Said when Windows could not load or start an effect for an ordinary
/// recording, which the microphone delivered without this one. It need not
/// be Deinklang's: where enhancements were switched off, the driver's own
/// come back with it.
pub fn refused(reason: &str) -> String {
    format!(
        "With the effect in this slot an ordinary recording does not open: Windows could not \
         load or start an effect. Its reason: {reason}"
    )
}

/// The same for a kind of recording that was not tried before the
/// installation, in a slot in which the effect ran for others.
pub fn locked_out(kind: &str, reason: &str) -> String {
    format!(
        "The effect runs in this slot, but a recording of the kind \"{kind}\" does not open: \
         Windows could not load or start an effect. Whether it opened before is not known; only \
         an ordinary one was tried. Programs that ask for this kind get no sound from the \
         microphone. Windows' reason: {reason}"
    )
}

/// Said where nobody looks on, when trying the slots has taken too long
/// ([`crate::install::LIMIT`]).
pub const TIME_IS_UP: &str = "\
This has taken at least three minutes, with the sound away for much of it. So no \
further slot is tried, and what follows is about those that were. `install` in \
a terminal tries them all, however long that takes.";

/// Said when all slots were tried and the audio engine ran the effect in
/// none.
pub const NO_SLOT_RUNS: &str = "The audio engine did not run the effect in any slot.";

/// The same when --slot named the only one that was to be tried.
pub const THIS_SLOT_DOES_NOT_RUN: &str = "\
The audio engine did not run the effect in the slot that --slot names. No \
other slot was tried; `install --replace` without --slot tries them in turn.";

/// Said when all slots were tried and the audio engine ran the effect in at
/// least one, but in none without some kind of recording that did not open.
pub const ONLY_LOCKS_OUT: &str = "\
The audio engine ran the effect, but in no slot that leaves every kind of \
recording working (Windows' reasons are in the lines above). It is not kept: \
some programs would be without the microphone. The driver's own effects may be \
the cause as well as this one.";

/// The same when --slot named the only one that was to be tried.
pub const THIS_SLOT_LOCKS_OUT: &str = "\
The audio engine ran the effect in the slot that --slot names, but not every \
kind of recording works there (Windows' reasons are in the lines above). It is \
not kept: some programs would be without the microphone. The driver's own \
effects may be the cause as well as this one. No other slot was tried; \
`install --replace` without --slot tries them in turn.";

/// Why the effect stays in no slot. `ran` is whether it ran in one that
/// keeps some recordings from opening, `one` whether --slot named the only
/// one to try.
pub fn no_slot(ran: bool, one: bool) -> &'static str {
    match (ran, one) {
        (false, false) => NO_SLOT_RUNS,
        (false, true) => THIS_SLOT_DOES_NOT_RUN,
        (true, false) => ONLY_LOCKS_OUT,
        (true, true) => THIS_SLOT_LOCKS_OUT,
    }
}

/// Said when an ordinary recording does not open before the first change,
/// and Deinklang's effect is on the microphone. `certain` is whether the
/// error is one of loading or starting an effect.
pub fn shut_before(name: &str, certain: bool, reason: &str) -> String {
    let why = if certain {
        "Windows could not load or start an effect on it, and Deinklang's is on it"
    } else {
        "Deinklang's effect is on it, and the reason Windows gives does not tell whether that is \
         to blame or the microphone"
    };
    format!(
        "{name} does not open for an ordinary recording: {why}. Installing the effect anew may \
         put that right, so this goes on. Windows' reason: {reason}"
    )
}

/// Said when the microphone cannot be recorded from for any other reason,
/// and what is on it is left of a replacement that did not finish.
pub fn blocked_by_the_unfinished(name: &str, reason: &str) -> String {
    format!(
        "{name} cannot be recorded from: {reason}. Deinklang's effect is still on it from the \
         installation that did not finish, and may be the cause. So this goes on: it takes that \
         one off and, if the new build does not stay, brings the installation that was there \
         before back if it can."
    )
}

/// Added when the same happens without Deinklang's effect on it.
pub const SHUT_BY_ANOTHER: &str = " \
Windows could not load or start an effect that is on it, and Deinklang's is \
not. It may open with \"Audio enhancements\" switched off in its Windows sound \
settings; then run `install` again.";

/// Said when an ordinary recording does not open with the effect, and the
/// error does not tell why. `switch_set` is whether unsigned effects can
/// load, `opened_before` whether it opened before the installation.
pub fn unclear(switch_set: bool, opened_before: bool) -> String {
    let likely = if switch_set {
        "Smart App Control, for one, blocks unsigned libraries and has to be off."
    } else {
        "Windows may refuse it because it is not signed. Then run `install` again with \
         --allow-unsigned (read above what that means)."
    };
    let before = if opened_before {
        "An ordinary recording opened before the installation and does not open with the effect \
         in this slot."
    } else {
        "An ordinary recording does not open with the effect in this slot, and did not before \
         with the one that was there."
    };
    format!(
        "{before} The reason Windows gives, in the lines above, does not tell whether that \
         is the effect's fault or the microphone's. No other slot is tried, and the \
         installation does not stay without a test. Check whether the microphone works in \
         another program once this is done. If it does not, it is the microphone. If it does, \
         it is probably the effect: {likely}"
    )
}

/// Said when the copy of the backup is followed.
pub const BACKUP_RECOVERED: &str = "\
The backup file is damaged. Its copy (backup.toml.old) is used instead: both \
are written before every change.";

/// Said by `install` and `status` where a backup does not name an
/// installation that is whole. `status` cannot tell whether another setup
/// is at work: that takes administrator rights.
pub fn unfinished(older_kept: bool) -> String {
    unfinished_with(finish(older_kept))
}

fn unfinished_with(way_on: &str) -> String {
    format!(
        "An installation or a removal of Deinklang did not finish: it was interrupted, or \
         something could not be put back, or the audio services did not stop (then restart the \
         computer first), or another setup is still at work. {way_on} {WITHOUT_SOUND}"
    )
}

/// Said by `install` in that case, before it goes on.
pub const GOING_ON: &str = "\
An installation or a removal of Deinklang did not finish. The sound is \
started, in case it was left stopped. If this installation can go ahead, it \
then puts back what was changed and installs anew.";

/// Said by `install` in that case when it does not go ahead, after the
/// reason.
///
/// `gave_back` is whether it wrote back what Windows had lost of the formats,
/// which it does before it knows whether it goes ahead.
pub fn still_unfinished(older_kept: bool, gave_back: bool) -> String {
    let nothing = if gave_back {
        "nothing else put back"
    } else {
        "nothing put back"
    };
    format!(
        "So nothing was installed and {nothing}, and what did not finish is still unfinished. \
         Once nothing is in the way: {} {WITHOUT_SOUND}",
        finish(older_kept)
    )
}

/// Said when there is nothing to do.
pub const ALREADY_THERE: &str = "\
Deinklang is installed already, this very build, and everything is in place \
(`install --replace` installs it anew, `uninstall` removes it).";

/// Added to that. Not "nothing": files that an older build left are removed.
pub const INSTALLATION_KEPT: &str = "The installation was not changed.";

/// Said by `install` before it tests an installation that is in place, with
/// the microphone's effects on or off.
pub fn testing(enhancements_off: bool) -> &'static str {
    if enhancements_off {
        "Audio enhancements are switched off for this microphone; all else is in place. Testing \
         whether the effect runs in spite of that."
    } else {
        "Everything is in place. Testing whether it runs."
    }
}

/// The last line of `list`. The GUIDs above it invite to be copied, and without
/// quotes PowerShell takes the braces for code and hands over something else.
pub fn by_number(number: usize, name: &str) -> String {
    format!("To name a microphone, use its number: `install --endpoint {number}` is for {name}.")
}

pub const NO_MICROPHONE_NAMED: &str = "\
Deinklang is not installed yet, so `install` needs --endpoint: the number, \
GUID or name of a microphone from `list`.";

/// Said when the microphone the effect is on is not known to Windows.
pub fn microphone_gone(name: &str) -> String {
    format!(
        "{name}, which Deinklang was installed on, is not there any more. Name another one with \
         --endpoint; `list` shows the ones there are."
    )
}

/// `whole` is whether it is installed; otherwise it was, or was about to
/// be, when something was interrupted.
pub fn newer_installed(installed: &str, ours: &str, whole: bool) -> String {
    let newer = if whole {
        "A newer Deinklang is installed"
    } else {
        "What did not finish was about a newer Deinklang"
    };
    format!(
        "{newer} (version {installed}, this is {ours}). `install --downgrade` puts this one in \
         its place."
    )
}

/// Added when the microphone cannot be tested and the effect is on one:
/// that may be the reason.
pub const SILENT_SINCE: &str = " \
If that has been so since Deinklang was installed, `uninstall` removes it.";

/// Said when the settings of the installation that is replaced cannot be
/// read.
pub const SETTINGS_LOST: &str = "\
The settings of the effect that was there cannot be read (they are missing, \
damaged or of another version) and are not carried over: the voice chain has \
its default settings again.";

/// Said after that when not even the mode is known, and none is asked for.
pub const MODE_LOST: &str = "\
Its mode is not known either, so the new one starts with the voice chain.";

pub const NO_WAY_BACK: &str = "\
The effect that was there before cannot be put back: its library, or the \
microphone it was on, is not there any more, or another version of the setup \
put it in a slot that this one does not know.";

/// Said when the installation before is put back and the self-test cannot
/// tell whether it runs.
pub const BACK_UNTESTED: &str = "\
Whether it works could not be told, but it is in place again. If it does not \
work, `uninstall` takes it away altogether.";

/// Said when the installation before is put back, an ordinary recording does
/// not open with it, and the error does not tell why.
pub const BACK_UNCLEAR: &str = "\
It is in place again, but an ordinary recording does not open now, and \
Windows' reason does not tell whether that is the effect's fault or the \
microphone's. If the microphone does not work in other programs either, \
`uninstall` takes the effect away altogether.";

/// Said when the installation before is put back, an ordinary recording
/// opens, and the effect was not seen to run. `switched_off` is whether the
/// microphone's effects are, `switch_set` whether unsigned effects can load.
pub fn back_not_run(switched_off: bool, switch_set: bool) -> String {
    let unsigned = if switch_set {
        ""
    } else {
        " Windows may also refuse it because it is not signed; then run `install` again with \
         --allow-unsigned (read above what that means)."
    };
    let why = if switched_off {
        "\"Audio enhancements\" are switched off for the microphone, and most effects do not run \
         then."
            .to_owned()
    } else {
        format!(
            "Some machines only pick up an effect after a reboot: restart the computer and run \
             `selftest`.{unsigned}"
        )
    };
    format!(
        "It is in place again, but the test did not see it run, although an ordinary recording \
         opens. {why} `uninstall` takes the effect away altogether."
    )
}

/// Said when the installation before is taken out again.
pub const BACK_SHUT: &str = "\
The effect that was there before does not stay either: with it on the \
microphone Windows could not load or start an effect for an ordinary \
recording, so programs would be without the microphone. An effect of the \
driver may be the cause as well as this one.";

/// Said when a step of putting the installation before back failed twice.
pub const NOT_PUT_BACK: &str = "\
The effect that was there before could not be put back, so Deinklang is on no \
microphone now. It is not lost: its library and the note of what it was are \
kept. Run `install` again: it tries the new build once more and, if that does \
not stay, puts the one before back. `uninstall` takes everything away instead.";

/// Said when the installation before is put back and cannot be watched, and
/// an ordinary recording does not open with it.
pub fn does_not_open(reason: &str) -> String {
    format!("An ordinary recording does not open with it. Windows' reason: {reason}")
}

/// Said when it cannot be watched, and the microphone is not there or
/// delivers nothing.
pub fn not_recorded(reason: &str) -> String {
    format!("The microphone cannot be recorded from at the moment: {reason}.")
}

/// Said when the installation before is put back and its settings are not.
pub fn settings_not_put_back(error: &io::Error) -> String {
    format!(
        "The mode and the settings that the effect had before could not be put back ({error}). It \
         goes by what is in the shared block now: `status` shows the mode, and `mode` sets it."
    )
}

/// Said when the installation before is put back with its settings, but they
/// may not outlive a power failure.
pub fn settings_not_on_the_disk(error: &io::Error) -> String {
    format!(
        "The mode and the settings that the effect had before are back, but Windows could not \
         write them to the disk ({error}): after a power failure they may be gone."
    )
}

/// Said when neither the new installation nor the one before is there.
pub const NONE_LEFT: &str = "\
Deinklang is not installed any more, neither the new build nor the one before.";

/// Said when a file of a build that is not installed cannot be removed: the
/// one before, or the new one after a way back.
pub fn other_file_stays(what: &str, error: &io::Error) -> String {
    format!(
        "The {what} of another build stays for now: {error}. That is no harm; the next \
         `install` or `uninstall` that goes through tries again to remove it."
    )
}

/// Said when what Windows keeps of a microphone's formats was missing after
/// something had failed, and is back ([`crate::formats`]). On a microphone in
/// order Windows drops some of it as well, and nobody has to hear of that.
pub fn formats_put_back(name: &str, count: usize) -> String {
    format!(
        "Windows had lost {count} of its notes on the audio formats of {name}. Without them \
         programs may not be able to record from it. They are put back from the backup."
    )
}

/// The same of a microphone without a record, for what was there until the
/// setup tried effects on it or recorded from it.
pub fn formats_given_back(name: &str, count: usize) -> String {
    format!(
        "While this setup tried {name}, Windows lost {count} of its notes on the microphone's \
         audio formats. Without them programs may not be able to record from it. They are \
         put back as they were before, but the backup has no copy of them: if Windows drops them \
         when its audio services start again, this setup cannot bring them back."
    )
}

/// Said when that fails.
pub fn formats_not_put_back(name: &str, error: &io::Error) -> String {
    format!("Could not put back Windows' notes on the audio formats of {name}: {error}.")
}

/// Said at the end of a microphone that opens now, although a recording that
/// failed was just seen to cost it its formats. What helps was seen in a
/// trial, with an effect that stood in for one of a driver.
pub fn fragile(name: &str) -> String {
    format!(
        "{name} opens for ordinary recordings now, but may stop at the next voice chat. When this \
         setup recorded the way voice chats do, that failed, and Windows lost its notes on the \
         microphone's audio formats, without which no program can record. They are put back, but \
         the same can happen again at any time. An effect of the driver is the likely cause. If no \
         program gets the microphone any more, switch \"Audio enhancements\" off in its Windows \
         sound settings: in a trial that made it open again. A newer driver may help too."
    )
}

/// Said at the end of a microphone that did not open, or did not deliver, when
/// it was last tried ([`crate::seen`]). `on_record` is whether the backup had
/// its formats, and `driver_effect` whether an effect of its driver runs on it.
pub fn shut(name: &str, fault: &StreamFault, on_record: bool, driver_effect: bool) -> String {
    let (StreamFault::Denied(reason)
    | StreamFault::Unavailable(reason)
    | StreamFault::Refused(reason)
    | StreamFault::Unclear(reason)) = fault;
    // Where Windows denies the access, the reason itself says what to do.
    let advice = match fault {
        StreamFault::Denied(_) => String::new(),
        _ => {
            // If it is gone or in use, nothing speaks of an effect.
            let effect = driver_effect && fault.may_be_an_effect();
            let advice = if effect {
                AFTER_SHUT
            } else {
                AFTER_UNAVAILABLE
            };
            if on_record {
                format!(" {advice}")
            } else {
                format!(" {NO_RECORD} {advice}")
            }
        }
    };
    format!(
        "{name} did not open for an ordinary recording when this setup last tried it: \
         {reason}.{advice}"
    )
}

/// Said at the end of a microphone the effect is or was on that nobody tried
/// since; `why` is one of the three reasons below.
pub fn not_looked_at(name: &str, why: &str, on_record: bool) -> String {
    let no_record = if on_record {
        String::new()
    } else {
        format!(" {NO_RECORD}")
    };
    format!(
        "Not looked at in the end: {name}. {why}, so whether it opens for an ordinary recording \
         now is not known.{no_record}"
    )
}

pub const NOT_OFFERED: &str = "Windows does not offer it now";
pub const NO_SOUND: &str = "The audio services do not run";
/// Without the test, or where only a leftover was removed. It may have been
/// tried earlier in the same run, with other effects on it.
pub const NOT_TRIED: &str = "This setup did not try it with the effects that are on it now";

/// Said when an installation is taken back and the backup has nothing of the
/// formats of these microphones. `opens` is whether every microphone it was on
/// was seen to open.
pub fn taken_back_without_a_record(names: &str, opens: bool) -> String {
    let opens = if opens {
        " An ordinary recording opens."
    } else {
        ""
    };
    let notes = notes_not_known(names);
    format!("What the installation changed is taken back.{opens} {notes}")
}

/// The same of microphones without a record alone.
pub fn notes_not_known(names: &str) -> String {
    format!(
        "Whether Windows' notes on the microphone's audio formats are as they were is not known \
         ({names}). {NO_RECORD}"
    )
}

/// What to call a microphone whose name nobody knows.
pub fn unnamed(endpoint: &str) -> String {
    format!("microphone {endpoint} (its name is not known)")
}

/// Added to the reason if the backup has nothing of the formats: an earlier
/// version did not record them, and until somebody records from a microphone
/// Windows may have none.
pub const NO_RECORD: &str = "\
The backup has no copy of Windows' notes on the microphone's audio formats, so \
this setup cannot put them back if Windows has lost them.";

/// Added to the reason if that may be an effect of the driver.
pub const AFTER_SHUT: &str = "\
An effect of the driver may be the cause, or another program may be using it \
alone: a newer driver may help, or \"Audio enhancements\" switched off in the \
microphone's Windows sound settings.";

/// The same if it is something else, but not that Windows denies the access.
pub const AFTER_UNAVAILABLE: &str = "\
Another program may be using it alone, or it may have been unplugged or \
switched off.";

/// Said when the effect is gone and the backup stays, because it may hold the
/// only copy of the formats. [`stays_in_the_backup`] names every microphone
/// that is about: it may be another one than the effect was on last.
pub const FORMATS_KEPT: &str = "\
Deinklang's effect is off the microphone, but the backup was kept. Connect the \
microphones named below, close programs that use them, and run `uninstall` \
again. The backup has a copy of Windows' notes on their audio formats, without \
which no program can record from them, and it is not certain yet that Windows \
keeps its own. If you have none of them any more, delete \
%ProgramData%\\Deinklang\\backup.toml: nothing else in it is needed.";

/// Said by `status` of such a backup, with the microphones it is about.
pub fn kept_for_the_formats(microphones: &[(&str, Option<&str>)]) -> String {
    let names = microphones.iter().map(|(endpoint, name)| match name {
        Some(name) => (*name).to_owned(),
        None => unnamed(endpoint),
    });
    format!(
        "Not installed. The backup is only kept because it may have the only copy of Windows' \
         notes on the audio formats of {}. Connect what is named there, close programs that use \
         it, and run `uninstall` again: that looks whether the copy is still needed.",
        names.collect::<Vec<_>>().join(", ")
    )
}

/// The same where the backup's microphones are not at hand.
pub const FORMATS_WAIT: &str = "\
Deinklang is not installed. The backup is only kept for Windows' notes on the \
audio formats of a microphone; `status` names it and says what to do.";

/// Said at the end of a microphone whose formats have to stay in the backup.
pub fn stays_in_the_backup(name: &str, why: &Kept) -> String {
    let why = match why {
        Kept::NotSeen => "the microphone was not seen to open with the effects that are on it now",
        Kept::NotRestarted => {
            "the audio services did not stop and start again, so Windows has not read the effects \
             anew"
        }
        Kept::DroppedLate => {
            "some of them were missing while the audio services ran. They are put back, but the \
             services have not started since to show whether they stay"
        }
        Kept::NotWritten(error) => error,
    };
    format!(
        "The copy of Windows' notes on the audio formats of {name} stays in the backup: {why}. \
         `uninstall` looks at it again."
    )
}

/// Why a microphone does not open if nothing comes back at all.
pub fn no_answer() -> String {
    format!(
        "the recording did not come back within {} seconds",
        crate::selftest::NO_ANSWER.as_secs()
    )
}

/// Said at the end of a removal that could not remove every file. Which one, and
/// why, is said before.
pub const FILE_LEFT_OVER: &str = "\
A file of it could not be removed and is left, as said above. That is no harm: \
Windows does not use it any more. Once no program has it open, `uninstall` \
removes it.";

/// Said when the console window is closed or the session ends in the middle of
/// the work ([`crate::ending`]).
pub const NOTHING_MORE_IS_BEGUN: &str = "\
Windows is about to end this program: nothing more is begun but starting the \
sound. What was changed so far is in the backup; `status` says what to do.";

/// Said when Windows does not let the program notice that its console window is
/// closed.
pub fn closing_not_noticed(watched: bool, error: &io::Error) -> String {
    if watched {
        format!(
            "Closing this window cannot be noticed ({error}): leave it open until the setup says \
             what came of it, and close it with Enter."
        )
    } else {
        format!("The end of its console cannot be noticed: {error}.")
    }
}

/// Said when Ctrl-C is pressed in the middle of the work.
pub const NOT_STOPPING: &str = "\
Not stopping half-way: the audio services may be down and the registry \
half-changed. This ends by itself, usually within a few minutes.";

/// What Windows shows somebody who logs off or shuts down while the setup
/// works for the window.
pub const SESSION_WAITS: &str = "\
Deinklang is changing the microphone's effects, and Windows' sound may be \
stopped. This ends by itself within a few minutes.";

/// Said by the program the user started when the one with administrator
/// rights is gone without a word.
/// What to do about it follows ([`in_the_first_terminal`]).
pub const STOPPED: &str = "\
The setup ended before it was done. If there is no sound: `start-audio`, or a \
restart of the computer.";

/// Said in a window that closes with the program.
pub const PRESS_ENTER: &str = "Press Enter to close this window.";

/// Added to why a file cannot be read or written, when another program has
/// it open: nothing is wrong with it then.
pub const IN_USE: &str = " \
Another program has the file open, an editor for instance: close it and try \
again.";

/// Why a file cannot be read or written, as a sentence's end, and what to do
/// if that is another program.
pub fn reason(error: &io::Error) -> String {
    format!("{error}.{}", if in_use(error) { IN_USE } else { "" })
}

/// Said by `uninstall` when it cannot note down that it begins.
pub fn not_updated(error: &io::Error) -> String {
    format!("The backup cannot be updated: {}", reason(error))
}

/// What to do about a backup that `error` keeps from being read.
pub fn way_out(error: &io::Error) -> &'static str {
    if in_use(error) {
        IN_USE
    } else if error.kind() == io::ErrorKind::Unsupported {
        // Of a newer version, which the error says.
        ""
    } else {
        " \
The file lists the original registry values; restore them by hand, delete the \
file and run `uninstall` again to remove the rest."
    }
}

/// Added to why a backup could not be begun, when what there is of it
/// cannot be removed either.
pub fn beginning_stays(error: &io::Error) -> String {
    format!(
        "what there is of it could not be removed ({error}), so `status` will call the \
         installation unfinished until the next `install` or `uninstall`"
    )
}

/// Said when everything is done but the backup file cannot be removed.
pub fn backup_stays(error: &io::Error) -> String {
    format!(
        "The backup file could not be removed: {error}. Nothing is left to put back, but \
         `status` may still speak of it until the next `install` or `uninstall`."
    )
}

/// What the setup with administrator rights came to, for the terminal it
/// was started from: its own window, which said more, may be closed by now.
pub fn came_to(outcome: Outcome) -> &'static str {
    match outcome {
        // A removal comes to this also if a microphone does not open after it:
        // that is said of each at the end of the log.
        Outcome::Done { tested: true, .. } => DONE,
        Outcome::Done { tested: false, .. } => {
            "Installed, but not tested. `selftest` tells whether the effect runs."
        }
        Outcome::AlreadyThere => {
            "Deinklang is installed already, and everything is in place. The installation was \
             not changed."
        }
        Outcome::Declined => "Administrator rights were not granted. Nothing was changed.",
        Outcome::NothingLoaded { consent: false } => {
            "The audio engine did not run the effect, so it was taken back. Unless Windows named \
             another reason (it is in setup.log then), the likely one is that it refuses unsigned \
             effects (--allow-unsigned)."
        }
        Outcome::NothingLoaded { consent: true } => {
            "The audio engine did not run the effect although unsigned effects can load. It was \
             taken back. The end of %ProgramData%\\Deinklang\\setup.log says more."
        }
        Outcome::ShutsOut => {
            "The audio engine ran an effect of Deinklang, but some recordings did not open with \
             it, so it was taken back. The end of %ProgramData%\\Deinklang\\setup.log says which."
        }
        Outcome::OutOfTime { consent: false } => {
            "This took too long, so not every slot was tried. The audio engine did not run the \
             effect in those that were, and it was taken back. The end of \
             %ProgramData%\\Deinklang\\setup.log says more. One reason can be that Windows \
             refuses unsigned effects (--allow-unsigned)."
        }
        Outcome::OutOfTime { consent: true } => {
            "This took too long, so not every slot was tried. The audio engine did not run the \
             effect in those that were, although unsigned effects can load. It was taken back. \
             The end of %ProgramData%\\Deinklang\\setup.log says more."
        }
        Outcome::WentBack => {
            "The new effect is not installed. The one before it is back in place. The end of \
             %ProgramData%\\Deinklang\\setup.log says what its test showed, if its mode and \
             settings could not be put back, and if the microphone needs attention."
        }
        Outcome::UndoIncomplete => {
            // What to do follows, see `in_the_first_terminal`.
            "Not everything could be put back. The effect stays registered."
        }
        Outcome::RecordKept => REMOVED_BUT,
        Outcome::SoundNotStarted => AUDIO_NOT_STARTED,
        Outcome::CutShort => {
            "The setup was ended before it was done, and Windows' sound does not run. \
             `deinklang-apo-setup start-audio` starts it."
        }
        Outcome::NoSuchMicrophone => {
            "There is no such microphone; `list` names them. Nothing new was installed."
        }
        Outcome::MicrophoneDenied => {
            "Windows does not let this program use the microphone. Nothing new was installed."
        }
        Outcome::MicrophoneUnavailable => {
            "The microphone could not be tested, so nothing new stays installed on it. It may be \
             unplugged, switched off or in use, or Windows may have refused an effect that was \
             on it. The end of %ProgramData%\\Deinklang\\setup.log says what is known and what \
             to try."
        }
        Outcome::PlaceRefused => "The directory of the setup cannot be used. Nothing was changed.",
        Outcome::NewerInstalled => {
            "The Deinklang on this computer is of a newer version (`install --downgrade` puts \
             this one in its place). Nothing new was installed."
        }
        Outcome::PartMissing => NO_LIBRARY,
        Outcome::Blocked => {
            "Windows did not let the setup start. Smart App Control, a virus scanner or a rule of \
             this computer can be the reason. Nothing was changed."
        }
        Outcome::NotStarted => "Windows did not start the setup. Nothing was changed.",
        Outcome::AlreadyWorking => ALREADY_WORKING,
        Outcome::Unreadable => {
            "The backup of the installation cannot be read. Nothing was changed."
        }
        Outcome::Stopped => STOPPED,
        Outcome::Failed => {
            "The setup failed. `status` shows what is there now, and the end of \
             %ProgramData%\\Deinklang\\setup.log says why."
        }
    }
}

/// The same with what else there is to know: `installation` is what the
/// backup says, and `way_on` what to do if something did not finish: [`PUT_BACK`]
/// for whoever wants everything gone, and [`finish`] otherwise. An outcome that
/// says so by itself only needs that, and nothing is to be done while
/// another setup is at work. `none_left` is whether
/// an installation that was to be replaced is gone too, which no exit code
/// says ([`crate::journal::none_left`]).
pub fn in_the_first_terminal(
    outcome: Outcome,
    installation: Installation,
    way_on: &'static str,
    none_left: bool,
) -> impl Iterator<Item = String> {
    let unfinished = installation == Installation::Unfinished;
    let more = match outcome {
        Outcome::AlreadyWorking => None,
        Outcome::Stopped if !unfinished => Some(
            match installation {
                Installation::InUse | Installation::Unreadable => OPEN_UNKNOWN,
                Installation::FormatsKept => FORMATS_WAIT,
                _ => NOTHING_OPEN,
            }
            .to_owned(),
        ),
        Outcome::UndoIncomplete | Outcome::Stopped => Some(way_on.to_owned()),
        // Whatever else the setup came to, this is to be done.
        _ if installation == Installation::FormatsKept => Some(FORMATS_WAIT.to_owned()),
        _ => unfinished.then(|| unfinished_with(way_on)),
    };
    let kept = outcome == Outcome::Failed && installation == Installation::FormatsKept;
    let first = if kept && way_on == PUT_BACK {
        REMOVED_BUT
    } else {
        came_to(outcome)
    };
    std::iter::once(first.to_owned())
        .chain(none_left.then(|| NONE_LEFT.to_owned()))
        .chain(more)
}

/// Said in place of "failed" after a removal that did all it could.
pub const REMOVED_BUT: &str = "\
Deinklang's effect is removed. One thing is left to do, about a copy in the \
backup; the end of %ProgramData%\\Deinklang\\setup.log says more.";

const DONE: &str = "\
Done. If a microphone needs attention, the end of \
%ProgramData%\\Deinklang\\setup.log names it.";

pub const ALREADY_WORKING: &str = "\
Another setup of Deinklang is at work on this computer. Wait until it is \
done. Nothing was changed.";

/// For the log of the window, which looks with fewer rights than the setup.
pub const NOT_SEEN_IN_THE_WAY: &str = "\
The setup's directory, %ProgramData%\\Deinklang, is not in order. What is in the \
way cannot be seen without administrator rights; `deinklang-apo-setup install` \
in a terminal names it.";

/// For the same log, once Windows has asked for permission.
pub const FRONT_REFUSED: &str = "Windows refused to bring the window to the front";

/// Not a refusal: the window may be there a moment later.
pub const NOT_SEEN_IN_FRONT_YET: &str = "\
Windows agreed to bring the window to the front, but does not show it there yet";

/// For the same log, for a setup that may have ended before it could write its own log.
pub const MAY_NOT_BE_LOGGED: &str = "\
If the end of %ProgramData%\\Deinklang\\setup.log does not say why, the setup \
ended before it could write there. Started in a terminal, `deinklang-apo-setup` \
names the reason.";

/// For the log of a setup that works for the window, before all it says.
pub const FOR_THE_WINDOW: &str = "\
Deinklang's window has this setup work. Nobody sees what it says, nor a window \
to keep open.";

/// Said when the program was built without the effect inside.
pub const NO_LIBRARY: &str = "\
This setup was built without the effect inside, so there is nothing to \
install (ci/build-windows.sh builds one with it; --library names a library \
to install instead).";

pub const AUDIO_NOT_STARTED: &str = "\
The Windows audio services did not start again: there is no sound until \
they run. `deinklang-apo-setup start-audio` tries it again, \
`net start audiosrv` at an administrator's command prompt does the same, and \
a restart of the computer starts them in any case.";

/// Said when starting them failed although they run: Windows may have refused
/// this program both to stop and to start them.
pub fn audio_runs_all_the_same(error: &io::Error) -> String {
    format!(
        "Windows did not let this setup start the audio services: {error}. They run all the same, \
         so there is sound."
    )
}

/// Said at the end of a run that took something back, or saw a microphone not
/// open, of each microphone whose effects are switched off then. The setup only
/// switches them on for an installation.
pub fn enhancements_off(name: &str) -> String {
    format!(
        "\"Audio enhancements\" are switched off for {name} now. Until they are on, most \
         effects do not run on it, neither the driver's nor Deinklang's. You can switch them on \
         in the microphone's Windows sound settings; if programs do not get the microphone then, \
         switch them off again."
    )
}

/// Said by `status` and `selftest` when a microphone's effects are switched
/// off and Deinklang's was not seen to run.
pub const ENHANCEMENTS_OFF: &str = "\
Audio enhancements are switched off for this microphone (the registry \
value Disable_SysFx): in most slots Windows then runs no effect, \
Deinklang's included. Only the endpoint slot (EFX) was seen to run all the \
same, on Windows 11 26H2. \
Windows sets this by itself when an effect failed to start ten times. \
If the effect does not run, `install` switches them on again; `uninstall` \
leaves them off; the switch \
\"Audio enhancements\" in the microphone's Windows sound settings does it \
by hand.";

/// Said by `status`, `selftest` and `install` when they are switched off
/// and Deinklang's effect was seen to run in spite of it.
pub const ENHANCEMENTS_OFF_BUT_RUNS: &str = "\
Audio enhancements are switched off for this microphone (the registry \
value Disable_SysFx), but Deinklang's effect runs all the same. The \
endpoint slot (EFX) was seen to do so on Windows 11 26H2. The switch alone \
is nothing to repair. Should the effect stop running after an update of \
Windows, the switch may be why; it is \"Audio enhancements\" in the \
microphone's Windows sound settings.";

/// Said by `selftest` when some kind of recording did not open because of an
/// effect.
pub const KEEPS_SHUT: &str = "\
Programs whose recordings do not open are without the microphone. `install` \
looks for a slot in which all of them open; `uninstall` takes Deinklang's \
effect away.";

/// Said by `selftest` when an ordinary recording did not open and the error
/// does not tell why.
pub const MAY_KEEP_SHUT: &str = "\
Windows' reason does not tell whether it is the effect's fault or the \
microphone's that an ordinary recording does not open. If the microphone does \
not work in other programs either, `uninstall` takes Deinklang's effect away.";

/// Said by `selftest` when an ordinary recording did not open for a reason
/// that is the microphone's, or hardly delivered, whatever the others did.
pub const TOO_LITTLE_HEARD: &str = "\
Too little arrived from the microphone in an ordinary recording to tell \
whether programs get the effect: it may have been unplugged, may start slowly, \
or another program keeps it to itself. Check that it works in another program, \
close that one, and run `selftest` again. If it works there and this ends the \
same way again, the effect may be the cause; `uninstall` takes it away.";

/// What to do after an installation in which no slot loaded.
pub fn nothing_loaded(switch_set: bool) -> &'static str {
    if switch_set {
        "\
Nothing loaded although the switch was set. Things to check: Smart App \
Control (Windows Security, App & browser control) blocks unsigned libraries \
and has to be off; some machines only pick up a new effect after a reboot \
(`install --allow-unsigned --slot efx --no-verify` keeps the registration, \
`selftest` after the reboot shows the result, `uninstall` removes it); the \
microphone must be allowed for desktop apps in the privacy settings."
    } else {
        "\
Nothing loaded. Unless Windows named another reason above, the likely one is \
that it refuses unsigned effects: run `install` again with --allow-unsigned \
(read above what that means). If that does not help either: Smart App \
Control has to be off, and some machines only pick up a new effect after a \
reboot."
    }
}

/// What the user has now, depending on the mode the effect starts in.
pub fn after_install(mode: Mode) -> &'static str {
    match mode {
        Mode::Probe => {
            "\
The effect is in probe mode: the microphone is 12 dB quieter in every program \
that goes through it, which is how to hear that it works. \
`deinklang-apo-setup mode chain` switches to the voice chain."
        }
        Mode::Chain => {
            "\
The effect runs the voice chain. `deinklang-apo-setup mode probe` switches \
to the plain 12 dB test."
        }
        Mode::Bypass => {
            "\
The effect is in bypass mode and leaves the signal alone. \
`deinklang-apo-setup mode chain` switches to the voice chain."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_code;
    use deinklang_service::attach::Reach;

    #[test]
    fn a_recording_given_up_says_after_how_long() {
        assert!(no_answer().ends_with("within 10 seconds"));
    }

    #[test]
    fn the_time_a_setup_for_the_window_takes_is_the_one_that_is_named() {
        assert_eq!(crate::install::LIMIT.as_secs(), 3 * 60);
        // It is looked at between two slots only.
        assert!(TIME_IS_UP.contains("at least three minutes"));
        let documentation = include_str!("../../../docs/architecture.md");
        let words: Vec<&str> = documentation.split_whitespace().collect();
        assert!(
            words
                .join(" ")
                .contains("no further slot after three minutes")
        );
    }

    #[test]
    fn the_switch_is_explained_with_its_price() {
        for must_say in [
            "DisableProtectedAudioDG",
            "not signed",
            "whole machine",
            "DRM",
            "--allow-unsigned",
            "`uninstall` puts it back",
        ] {
            assert!(SWITCH_EXPLAINED.contains(must_say), "{must_say}");
        }
        assert!(SWITCH_SET.contains("DRM"));
    }

    #[test]
    fn a_failure_says_what_to_try_next() {
        assert!(nothing_loaded(false).contains("--allow-unsigned"));
        assert!(!nothing_loaded(true).contains("again with --allow-unsigned"));
        for switch_set in [false, true] {
            assert!(nothing_loaded(switch_set).contains("Smart App Control"));
            assert!(nothing_loaded(switch_set).contains("reboot"));
        }
    }

    #[test]
    fn what_goes_wrong_comes_with_a_way_out() {
        for way_on in [PUT_BACK, FINISH, OLDER_KEPT] {
            let left = undo_incomplete(way_on);
            assert!(left.contains("backup was kept") && left.ends_with(way_on));
            for said in ["Keep this window open", "`uninstall`", "restart"] {
                assert!(sound_pauses(true, way_on).contains(said), "{said}");
                let unseen = sound_pauses(false, way_on);
                assert_eq!(unseen.contains(said), !said.contains("window"));
            }
        }
        for older_kept in [false, true] {
            for text in [unfinished(older_kept), still_unfinished(older_kept, false)] {
                assert!(text.contains("start-audio"), "{text}");
                assert!(text.contains("`uninstall`") && text.contains("`install`"));
                // The other setup may work out of sight.
                assert!(!text.contains("window"), "{text}");
            }
        }
        let error = io::Error::other("no console");
        assert!(closing_not_noticed(true, &error).contains("leave it open"));
        let unseen = closing_not_noticed(false, &error);
        assert!(unseen.contains("no console") && !unseen.contains("window"));
        assert!(AUDIO_NOT_STARTED.contains("net start audiosrv"));
        for without_sound in [AUDIO_NOT_STARTED, WITHOUT_SOUND, STOPPED] {
            assert!(without_sound.contains("start-audio"), "{without_sound}");
        }
        assert!(backup_stays(&io::Error::other("in use")).contains("removed: in use."));
        assert!(BACKUP_RECOVERED.contains("backup.toml.old"));
        assert!(NO_LIBRARY.contains("--library"));
        assert!(ENHANCEMENTS_OFF.contains("Disable_SysFx"));
        assert!(ENHANCEMENTS_OFF.contains("`uninstall`"));
        assert!(ENHANCEMENTS_OFF_BUT_RUNS.contains("nothing to repair"));
        for switch_set in [false, true] {
            for opened_before in [false, true] {
                let unclear = unclear(switch_set, opened_before);
                assert!(unclear.contains("does not tell whether"), "{unclear}");
                assert_eq!(unclear.contains("--allow-unsigned"), !switch_set);
                assert_eq!(unclear.contains("recording opened before"), opened_before);
            }
        }
        // All that is left to read when the window with the reason is closed.
        for outcome in [
            Outcome::MicrophoneUnavailable,
            Outcome::NothingLoaded { consent: false },
            Outcome::NothingLoaded { consent: true },
            Outcome::ShutsOut,
            Outcome::OutOfTime { consent: false },
            Outcome::OutOfTime { consent: true },
            Outcome::WentBack,
            Outcome::Failed,
        ] {
            assert!(came_to(outcome).contains("setup.log"), "{outcome:?}");
        }
        // Values may have been written back before these.
        for outcome in [
            Outcome::NoSuchMicrophone,
            Outcome::MicrophoneDenied,
            Outcome::NewerInstalled,
        ] {
            assert!(came_to(outcome).ends_with("Nothing new was installed."));
        }
        assert!(came_to(Outcome::MicrophoneUnavailable).contains("refused an effect"));
        // The same exit code as for one that is not connected at all.
        assert!(came_to(Outcome::MicrophoneUnavailable).contains("unplugged"));
        for back in [
            BACK_UNTESTED,
            BACK_UNCLEAR,
            &back_not_run(false, false),
            &back_not_run(false, true),
            NOT_PUT_BACK,
            KEEPS_SHUT,
            MAY_KEEP_SHUT,
        ] {
            assert!(back.contains("`uninstall`"), "{back}");
        }
        for switch_set in [false, true] {
            let not_run = back_not_run(false, switch_set);
            assert!(not_run.contains("reboot") && not_run.contains("`selftest`"));
            assert_eq!(not_run.contains("--allow-unsigned"), !switch_set);
        }
        assert!(NOT_PUT_BACK.contains("Run `install` again"));
        for ran in [false, true] {
            assert!(!no_slot(ran, false).contains("--slot"));
            assert!(no_slot(ran, true).contains("No other slot was tried"));
            assert!(no_slot(ran, true).contains("`install --replace` without --slot"));
        }
        assert!(!back_not_run(true, false).contains("reboot"));
    }

    #[test]
    fn a_backup_somebody_has_open_is_not_for_restoring_by_hand() {
        let says = |kind: io::ErrorKind| way_out(&kind.into());
        assert_eq!(says(io::ErrorKind::ResourceBusy), IN_USE);
        assert!(IN_USE.contains("close it and try again"));
        assert!(says(io::ErrorKind::InvalidData).contains("by hand"));
        assert_eq!(says(io::ErrorKind::Unsupported), "");
        assert!(not_updated(&io::ErrorKind::ResourceBusy.into()).contains(IN_USE));
        let full = not_updated(&io::Error::other("the disk is full"));
        assert!(full.ends_with("updated: the disk is full."), "{full}");
    }

    #[test]
    fn the_first_terminal_hears_what_came_of_the_setup() {
        // Every exit code the setup with administrator rights can leave.
        let says = |code: u32| came_to(exit_code::outcome(code, Reach::NotEvery));
        let known: Vec<_> = (0..=27).filter(|code| ![1, 2].contains(code)).collect();
        for code in &known {
            let same = known.iter().filter(|other| says(**other) == says(*code));
            assert_eq!(same.count(), 1, "{code}: {}", says(*code));
        }
        assert_eq!(says(0), DONE);
        assert!(says(7).contains("`deinklang-apo-setup start-audio`"));
        // Ended by force, or its window closed in the middle.
        for code in [1, 0xC000_013A] {
            assert_eq!(says(code), STOPPED);
        }
    }

    #[test]
    fn the_first_terminal_hears_of_what_is_unfinished_once() {
        let told = |outcome, installation| -> Vec<_> {
            in_the_first_terminal(outcome, installation, FINISH, false).collect()
        };
        let (whole, open) = (Installation::Whole, Installation::Unfinished);
        let newer = Outcome::NewerInstalled;
        assert_eq!(told(newer, whole), [came_to(newer)]);
        assert_eq!(told(newer, open), [came_to(newer), &unfinished(false)]);
        for outcome in [Outcome::Failed, Outcome::Stopped] {
            let kept = told(outcome, Installation::FormatsKept);
            assert_eq!(kept, [came_to(outcome), FORMATS_WAIT]);
        }
        // Not after a removal: that did all it could.
        let removed = |outcome| -> Vec<_> {
            in_the_first_terminal(outcome, Installation::FormatsKept, PUT_BACK, false).collect()
        };
        assert_eq!(removed(Outcome::Failed), [REMOVED_BUT, FORMATS_WAIT]);
        let stopped = Outcome::Stopped;
        assert_eq!(removed(stopped), [came_to(stopped), FORMATS_WAIT]);
        let mut unfinished = in_the_first_terminal(Outcome::Failed, open, PUT_BACK, false);
        assert_eq!(unfinished.next().unwrap(), came_to(Outcome::Failed));
        let undone = Outcome::UndoIncomplete;
        assert_eq!(told(undone, open), [came_to(undone), FINISH]);
        let stopped = Outcome::Stopped;
        assert_eq!(told(stopped, open), [came_to(stopped), FINISH]);
        for certain in [whole, Installation::Nothing] {
            assert_eq!(told(stopped, certain), [came_to(stopped), NOTHING_OPEN]);
        }
        for unknown in [Installation::InUse, Installation::Unreadable] {
            assert_eq!(told(stopped, unknown), [came_to(stopped), OPEN_UNKNOWN]);
        }
        let working = Outcome::AlreadyWorking;
        assert_eq!(told(working, open), [came_to(working)]);
        // Whatever the exit code, it is said if the older one is gone too.
        for outcome in [
            Outcome::NothingLoaded { consent: true },
            Outcome::MicrophoneUnavailable,
            Outcome::Failed,
            Outcome::SoundNotStarted,
        ] {
            let lines: Vec<_> = in_the_first_terminal(outcome, whole, FINISH, true).collect();
            assert_eq!(lines, [came_to(outcome), NONE_LEFT]);
        }
    }

    #[test]
    fn nobody_is_sent_to_remove_an_installation_that_is_kept() {
        for outcome in [
            Outcome::Failed,
            Outcome::SoundNotStarted,
            Outcome::UndoIncomplete,
            Outcome::Stopped,
            Outcome::MicrophoneUnavailable,
        ] {
            let lines: Vec<_> =
                in_the_first_terminal(outcome, Installation::Unfinished, OLDER_KEPT, false)
                    .collect();
            let said = lines.join("\n");
            assert!(said.contains(OLDER_KEPT), "{said}");
            assert!(!said.contains(PUT_BACK), "{said}");
            // Only as what it costs.
            assert_eq!(said.matches("`uninstall`").count(), 1, "{said}");
        }
        for text in [
            unfinished(true),
            still_unfinished(true, false),
            undo_incomplete(OLDER_KEPT),
        ] {
            assert!(text.contains(OLDER_KEPT), "{text}");
            assert_eq!(text.matches("`uninstall`").count(), 1, "{text}");
        }
        for watched in [true, false] {
            let pauses = sound_pauses(watched, OLDER_KEPT);
            assert!(pauses.contains("Run `install` again"), "{pauses}");
            assert!(!pauses.contains(PUT_BACK), "{pauses}");
        }
        assert!(OLDER_KEPT.contains("is kept") && OLDER_KEPT.contains("Run `install`"));
    }

    #[test]
    fn every_mode_says_how_to_get_to_another() {
        assert!(after_install(Mode::Probe).contains("mode chain"));
        assert!(after_install(Mode::Chain).contains("mode probe"));
        assert!(after_install(Mode::Bypass).contains("mode chain"));
    }

    #[test]
    fn the_usage_names_every_command() {
        for command in [
            "list",
            "status",
            "install",
            "uninstall",
            "start-audio",
            "selftest",
            "mode",
        ] {
            assert!(
                USAGE.contains(&format!("deinklang-apo-setup {command}")),
                "{command}"
            );
        }
    }

    #[test]
    fn the_usage_says_that_powershell_needs_quotes_around_a_guid() {
        let usage = USAGE.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(usage.contains("PowerShell needs quotes around a GUID: \"{...}\"."));
    }
}
