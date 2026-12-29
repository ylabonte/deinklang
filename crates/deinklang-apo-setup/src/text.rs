//! What the setup tells the user in more than a line.

use std::io;

use deinklang_service::attach::Outcome;
use deinklang_windows::Mode;

use crate::install::OtherSlots;
use crate::retry::in_use;
use crate::selftest::{Earlier, StreamMode};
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
                        `list`. If the effect is installed, it stays on its
                        microphone without this, and moves with it.
      --allow-unsigned  set the switch that lets Windows load effects that
                        are not signed by Microsoft (see below)
      --mode MODE       probe, chain or bypass; without this the mode it is
                        in already, or probe the first time
      --slot SLOT       efx, lfx, sfx or mfx: use this effect slot only
                        instead of trying them in turn
      --no-verify       keep the registration without testing it
      --replace         install anew even if everything is in place, and
                        look for a slot in which every kind of recording
                        opens, if Windows says that an effect keeps one shut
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

pub fn undo_incomplete(older_kept: bool) -> String {
    format!(
        "Not everything could be put back, so nothing else was removed: the effect stays \
         registered and its library stays where it is, because a microphone that still names an \
         effect Windows cannot find loses all its effects. The backup was kept: it lists what is \
         left. {}",
        way_on(older_kept)
    )
}

/// What to do about a backup of something that did not finish.
pub const PUT_BACK: &str = "Run `uninstall`: it puts back what was changed.";

/// The same if the backup names an installation that was to be replaced
/// ([`crate::journal::Backup::keeps_older`]): `uninstall` would cost it.
pub const OLDER_KEPT: &str = "\
The installation that was there before is kept. Run `install`: it tries the \
new build once more and, if that does not stay, brings the one before back if \
it still can. `uninstall` removes that one too.";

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

fn way_on(older_kept: bool) -> &'static str {
    if older_kept { OLDER_KEPT } else { PUT_BACK }
}

/// Said before the audio services stop for the first time.
pub fn keep_open(older_kept: bool) -> String {
    let closed = if older_kept {
        "run `install` again: until this is done the installation that was there before is kept, \
         and `uninstall` would remove it too. A"
    } else {
        "`uninstall` puts everything back, and a"
    };
    format!(
        "The Windows audio services are stopped and started while this runs: sound pauses for a \
         moment, more than once. Keep this window open until it says what came of it. If it is \
         closed before that, {closed} restart of the computer brings the sound back in any case."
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
slowly or stall, or another program keeps it to itself. No further slot is \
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

/// The same for another kind of recording that was not seen shut before, in
/// a slot in which the effect ran for others.
pub fn locked_out(kind: &str, earlier: Earlier, reason: &str) -> String {
    let before = if earlier == Earlier::Opened {
        "It opened before the installation."
    } else {
        "Whether it opened before is not known: it was not tried, or that told nothing."
    };
    format!(
        "The effect runs in this slot, but a recording of the kind \"{kind}\" does not open: \
         Windows could not load or start an effect. {before} Programs that ask for this kind get \
         no sound from the microphone. Windows' reason: {reason}"
    )
}

/// The names of kinds of recording in a sentence.
fn named(kinds: &[StreamMode]) -> String {
    let quoted: Vec<_> = kinds
        .iter()
        .map(|kind| format!("\"{}\"", kind.label()))
        .collect();
    quoted.join(" and ")
}

/// What there is to look at where the driver's effects may be to blame.
const LOOK_AT_THE_DRIVER: &str = "\
For an effect of the driver a newer driver may help, or its own settings. \
Switching \"Audio enhancements\" off in the Windows sound settings \
shows whether it is an effect, but in most slots Deinklang's does not run then, \
and every installation switches them on.";

/// Said before the first change, after the lines with Windows' reasons, of
/// the kinds of recording that do not open. `ours` is whether Deinklang's
/// effect is on the microphone.
pub fn shut_from_the_start(kinds: &[StreamMode], ours: bool) -> String {
    let whose = if ours {
        "The cause may be Deinklang's effect, which is on the microphone already, or one of the \
         driver."
    } else {
        "Deinklang's effect is not on the microphone, so as far as can be told this is not its \
         doing, but may be that of an effect of the driver."
    };
    format!(
        "Nothing was changed yet, and recordings of the kind {} do not open. {whose} \
         {LOOK_AT_THE_DRIVER} This goes on: what does not open now is not held against the new \
         effect.",
        named(kinds)
    )
}

/// The same of kinds that hardly deliver, or fail with an error of the
/// microphone, although an ordinary recording was heard.
pub fn unheard_from_the_start(kinds: &[StreamMode]) -> String {
    format!(
        "Nothing was changed yet, and recordings of the kind {} do not open or deliver hardly any \
         audio. By the reason above the microphone may be in use or away for a moment, but an \
         effect that is on it can be the cause as well. This goes on. If Windows refuses them \
         because of an effect once the new one is there, that counts against it, because nothing \
         is known from before.",
        named(kinds)
    )
}

/// Said before the first change of kinds that are taken for shut because the
/// installation that is there has noted so ([`crate::selftest::Baseline::recall`]),
/// and that were not seen to open now.
pub fn known_to_be_shut(kinds: &[StreamMode]) -> String {
    format!(
        "Recordings of the kind {} did not open when the installation that was there was tested, \
         and not before it either. That is not held against the new effect. Whether they would \
         open without Deinklang now is not known.",
        named(kinds)
    )
}

/// Said in a slot that is good enough, of kinds that opened before and do
/// not now, or deliver nothing, if that does not tell why.
pub fn maybe_locked_out(kinds: &[StreamMode]) -> String {
    format!(
        "Recordings of the kind {} opened before the first change and, with the effect in this \
         slot, do not open or deliver hardly any audio. The lines above do not tell whether the \
         effect is to blame, so that does not speak against the slot.",
        named(kinds)
    )
}

/// The same of kinds that are not offered any more. That is no riddle, and
/// speaks against the slot where there is a choice.
pub fn not_offered_now(kinds: &[StreamMode]) -> String {
    format!(
        "The microphone does not offer recordings of the kind {} with the effect in this slot. \
         They opened before the first change, or nothing is known of that. The legacy slot (LFX) \
         was seen to cost them every time. Programs that would ask for them have to record in \
         another way.",
        named(kinds)
    )
}

/// Said when the effect stays in a slot that may have cost a kind of recording,
/// and a search leaves the others alone or did not get to all of them.
pub const ANOTHER_SLOT_BY_HAND: &str = "\
If programs are without the microphone from now on, another slot can be tried \
by hand: `install --replace --slot SLOT` (efx, lfx, sfx or mfx) tries that one \
and no other, with the mode and the settings there are, and its test shows \
what opens there. The effect stays in that slot if it runs there. Try mfx \
before sfx: with a broken effect of the driver in the mode slot (MFX, `list` \
shows it), the stream slot was seen to leave the microphone without any \
recording, also after Deinklang was taken out of it. \
%ProgramData%\\Deinklang\\setup.log has the result for each \
kind of recording.";

/// Said in a slot in which the effect runs and some kinds stay as shut as
/// they were.
pub fn still_shut(kinds: &[StreamMode]) -> String {
    format!(
        "Recordings of the kind {} do not open with the effect in this slot. They did not before \
         the installation either, so that does not speak against the slot.",
        named(kinds)
    )
}

/// Added to that where the other slots are tried all the same.
pub const LOOKING_ON: &str = "\
The other slots are tried first, for one in which every kind of recording opens.";

/// Said instead of the outcome when that search comes to a slot of which the
/// test does not tell enough.
pub const SEARCH_ENDED: &str = "\
The test does not tell clearly what is wrong in this slot, and the microphone \
may be to blame. So no further slot is tried, and the one that was \
found good enough is taken if it still is.";

/// Said when that search has tried every slot in vain.
pub const SEARCH_COMPLETE: &str = "\
All slots were tried, and in none did the test show that the effect runs and \
every kind of recording opens. The one that was found good enough is taken if \
it still is.";

/// What became of the search for a better slot, or why there was none.
pub fn other_slots(others: OtherSlots) -> &'static str {
    match others {
        OtherSlots::NotNeeded => {
            "The test showed nothing that speaks against this slot, so the search for one in which \
             every kind of recording opens ended here."
        }
        OtherSlots::AllTried => {
            "All slots were tried, and none was found in which the effect runs and all four kinds \
             open."
        }
        OtherSlots::CutShort => {
            "The search for a slot in which all four kinds open ended before every slot was tried, \
             because a test did not tell enough. `install --replace` without --slot begins it \
             anew."
        }
        OtherSlots::Untried => {
            "`install --replace` without --slot tries the slots in turn for one in which all four \
             kinds open, with a pause of the sound for each."
        }
        OtherSlots::LeftAlone => {
            "No further slot is tried for one in which all four kinds open, not even with \
             --replace: the test does not tell clearly that an effect is to blame, and with a \
             broken effect of the driver another slot can leave the microphone without any \
             recording at all."
        }
    }
}

/// Said when an installation stays, or is in place, although some kinds of
/// recording do not open.
pub fn kept_though_shut(kinds: &[StreamMode], others: OtherSlots) -> String {
    let other_slots = other_slots(others);
    format!(
        "Recordings of the kind {} do not open on this microphone, and did not before this \
         installation either. Programs that ask for them are without it as before, and whether \
         they would get the effect cannot be tested. {other_slots} An effect of the driver may \
         be the cause. {LOOK_AT_THE_DRIVER} If Deinklang was on the microphone before this \
         installation, it may be the cause as well: run `uninstall`, and the next `install` says \
         before its first change which kinds do not open without it.",
        named(kinds)
    )
}

/// The same in short, for the terminal the setup was started from.
pub fn was_shut_before(kinds: &[StreamMode]) -> String {
    format!(
        "Recordings of the kind {} did not open when this installation was tested, and not before \
         it either, so it stayed all the same. %ProgramData%\\Deinklang\\setup.log says what to \
         look at.",
        named(kinds)
    )
}

/// Said in that terminal of the kinds that open in the slot the effect got, but
/// go past it.
pub fn goes_past(kinds: &[StreamMode]) -> String {
    format!(
        "Recordings of the kind {} go past the effect in the slot it is in now: programs that \
         ask for them get the microphone unprocessed.",
        named(kinds)
    )
}

/// Said in that terminal of the kinds that the test could not tell from what
/// another program recorded.
pub fn was_busy(kinds: &[StreamMode]) -> String {
    format!(
        "Another program was recording from the microphone during the test, through the effect. \
         So whether recordings of the kind {} go through it as well could not be told: close that \
         program and run `selftest`.",
        named(kinds)
    )
}

/// Said in that terminal of the kinds of which the test of an installation that
/// stays told nothing certain, or that they are not offered any more. Which is
/// not in the backup, only in the log.
pub fn not_told(kinds: &[StreamMode]) -> String {
    format!(
        "The test told nothing certain of recordings of the kind {}, or that the microphone does \
         not offer them any more. %ProgramData%\\Deinklang\\setup.log says what it showed.",
        named(kinds)
    )
}

/// Said when a search came back to the slot that was good enough and it is not
/// any more. Nothing of unsigned effects: this one was loaded.
pub const NOT_ANY_MORE: &str = "\
The slot that was found good enough does not work any more now that it was \
tried again (the lines above say how the search ended, and what the test showed \
now). So this build stays in none. It ran in that slot a moment before, so \
Windows does load it. Going through other slots can have cost the microphone \
what Windows keeps for it: check whether it works in another program once this \
is done. If it does, run `install` without --replace, which looks for no better \
slot than the first that will do. If it does not, switch \"Audio enhancements\" \
off in its Windows sound settings.";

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
recording working (Windows' reasons are in the lines above; a kind other than \
the ordinary one does not count if it was seen not to open before). It is not \
kept: some programs would be without the microphone. The driver's own effects \
may be the cause as well as this one.";

/// The same when --slot named the only one that was to be tried.
pub const THIS_SLOT_LOCKS_OUT: &str = "\
The audio engine ran the effect in the slot that --slot names, but not every \
kind of recording works there (Windows' reasons are in the lines above; a \
kind other than the ordinary one does not count if it was seen not to open \
before). It is not kept: some programs would be without the microphone. The \
driver's own effects may be the cause as well as this one. No other slot was \
tried; `install --replace` without --slot tries them in turn.";

/// Added to that where an interruption left the effect on the microphone, and
/// where an ordinary recording did not open before: nothing else was tried
/// then.
pub const NOT_MEASURED: &str = "\
It was not tried first which kinds of recording open without the new effect, \
because an earlier installation or removal had not finished and had left \
Deinklang's effect on the microphone, or because an ordinary recording did not \
open either. If only other kinds were refused in some slot, run `install` once \
more: once it can try them first, those that do not open anyway do not count.";

/// The same where everything was tried first, but with audio enhancements
/// switched off: a broken effect of the driver does no harm then, and comes
/// back with every slot.
pub const MEASURED_WHILE_OFF: &str = "\
Audio enhancements were switched off for this microphone before, and the \
effect cannot be tried without switching them on. An effect of the driver, \
which did no harm while they were off, may be what refuses recordings then. \
If only other kinds than the ordinary one were refused in some slot, switch \
\"Audio enhancements\" on in the microphone's Windows sound settings and run \
`install` again: what does not open even then, before its first change, does \
not count. Programs that record in such a way are without the microphone from \
then on, with or without Deinklang, until the driver's effect is put right.";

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
/// load, `opened_before` whether it opened before the installation, `ran`
/// whether the effect ran in a slot that was tried before this one.
pub fn unclear(switch_set: bool, opened_before: bool, ran: bool) -> String {
    let likely = if ran {
        "It ran in a slot that was tried before, so Windows does load it, but an effect of the \
         driver may be at odds with it."
    } else if switch_set {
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
         is the effect's fault or the microphone's. No further slot is tried, and the \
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
    let or_install = if older_kept {
        ""
    } else {
        " Or run `install`: it does the same and then installs anew."
    };
    format!(
        "An installation or a removal of Deinklang did not finish: it was interrupted, or \
         something could not be put back, or another window of the setup is still at work. \
         {}{or_install} {WITHOUT_SOUND}",
        way_on(older_kept)
    )
}

/// Said by `install` in that case, before it goes on.
pub const GOING_ON: &str = "\
An installation or a removal of Deinklang did not finish. The sound is \
started, in case it was left stopped. If this installation can go ahead, it \
then puts back what was changed and installs anew.";

/// Said by `install` in that case when it does not go ahead, after the
/// reason.
pub fn still_unfinished(older_kept: bool) -> String {
    let or_install = if older_kept {
        ""
    } else {
        " `install` does the same and then installs, once nothing is in its way."
    };
    format!(
        "So nothing was installed and nothing put back, and what did not finish is still \
         unfinished. \
         {}{or_install} {WITHOUT_SOUND}",
        way_on(older_kept)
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
/// opens, and the effect was not seen to run. `switch_set` is whether
/// unsigned effects can load.
pub fn back_not_run(switch_set: bool) -> String {
    let unsigned = if switch_set {
        ""
    } else {
        " Windows may also refuse it because it is not signed; then run `install` again with \
         --allow-unsigned (read above what that means)."
    };
    format!(
        "It is in place again, but the test did not see it run, although an ordinary recording \
         opens. Some machines only pick up an effect after a reboot: restart the computer and \
         run `selftest`.{unsigned} `uninstall` takes the effect away altogether."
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

/// Said when the installation before is put back, and audio enhancements were
/// switched off before the first change.
pub const BACK_WITH_ENHANCEMENTS: &str = "\
Audio enhancements were switched off for this microphone before and are on \
now. If a program has no microphone since, it gets it back once they are \
switched off again in the microphone's Windows sound settings, but in most \
slots Deinklang's effect does not run then.";

/// Said when Ctrl-C is pressed in the middle of the work.
pub const NOT_STOPPING: &str = "\
Not stopping half-way: the audio services may be down and the registry \
half-changed. This ends by itself within a minute or two.";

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
        "The backup file could not be removed: {error}. Nothing is left to put back, but the \
         next `install` will look into it once more."
    )
}

/// What the setup with administrator rights came to, for the terminal it
/// was started from: its own window, which said more, may be closed by now.
pub fn came_to(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Done { tested: true, .. } => "Done.",
        Outcome::Done { tested: false, .. } => {
            "Installed, but not tested. `selftest` tells whether the effect runs."
        }
        Outcome::AlreadyThere => {
            "Deinklang is installed already, and everything is in place. The installation was \
             not changed."
        }
        Outcome::Declined => "Administrator rights were not granted. Nothing was changed.",
        Outcome::NothingLoaded { consent: false } => {
            "The audio engine did not run the effect, or some recordings did not open with it, \
             so it was taken back. The end of %ProgramData%\\Deinklang\\setup.log says which. If \
             it ran in no slot and Windows named no other reason, the likely one is that it \
             refuses unsigned effects (--allow-unsigned)."
        }
        Outcome::NothingLoaded { consent: true } => {
            "The audio engine did not run the effect although unsigned effects can load, or some \
             recordings did not open with it. It was taken back. The end of \
             %ProgramData%\\Deinklang\\setup.log says more."
        }
        Outcome::WentBack => {
            "The new effect is not installed. The one before it is back in place. The end of \
             %ProgramData%\\Deinklang\\setup.log says what its test showed, and if its mode and \
             settings could not be put back."
        }
        Outcome::UndoIncomplete => {
            // What to do follows, see `in_the_first_terminal`.
            "Not everything could be put back. The effect stays registered."
        }
        Outcome::SoundNotStarted => AUDIO_NOT_STARTED,
        Outcome::NoSuchMicrophone => {
            "There is no such microphone; `list` names them. Nothing was changed."
        }
        Outcome::MicrophoneDenied => {
            "Windows does not let this program use the microphone. Nothing was changed."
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
             this one in its place). Nothing was changed."
        }
        Outcome::PartMissing => NO_LIBRARY,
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
/// backup says, and `older_kept` whether it
/// names an installation that was to be replaced. An outcome that says so by
/// itself only needs what to do about it, and nothing is to be done while
/// another setup is at work. `none_left` is whether
/// an installation that was to be replaced is gone too, which no exit code
/// says ([`crate::journal::none_left`]).
pub fn in_the_first_terminal(
    outcome: Outcome,
    installation: Installation,
    older_kept: bool,
    none_left: bool,
) -> impl Iterator<Item = String> {
    let unfinished = installation == Installation::Unfinished;
    let more = match outcome {
        Outcome::AlreadyWorking => None,
        Outcome::Stopped if !unfinished => Some(
            match installation {
                Installation::InUse | Installation::Unreadable => OPEN_UNKNOWN,
                _ => NOTHING_OPEN,
            }
            .to_owned(),
        ),
        Outcome::UndoIncomplete | Outcome::Stopped => Some(way_on(older_kept).to_owned()),
        _ => unfinished.then(|| self::unfinished(older_kept)),
    };
    std::iter::once(came_to(outcome).to_owned())
        .chain(none_left.then(|| NONE_LEFT.to_owned()))
        .chain(more)
}

pub const ALREADY_WORKING: &str = "\
Another setup of Deinklang is at work on this computer. Wait until it is \
done. Nothing was changed.";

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

/// Said when the value that switches a microphone's effects off was put
/// back to what it held before the installation.
pub const ENHANCEMENTS_RESTORED: &str = "\
Audio enhancements had been switched off for this microphone, which they \
were not before the installation: Windows does that by itself when an \
effect failed to start ten times (and a user can, in the sound settings). \
They are on again, as they were.";

/// Said by `status` and `selftest` when a microphone's effects are switched
/// off and Deinklang's was not seen to run.
pub const ENHANCEMENTS_OFF: &str = "\
Audio enhancements are switched off for this microphone (the registry \
value Disable_SysFx): in most slots Windows then runs no effect, \
Deinklang's included. Only the endpoint slot (EFX) was seen to run all the \
same, on Windows 11 26H2. \
Windows sets this by itself when an effect failed to start ten times. \
If the effect does not run, `install` switches them on again; `uninstall` \
puts back what was there before the installation; the switch \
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
Programs whose recordings do not open are without the microphone. `install \
--replace` looks for a slot in which all of them open; `uninstall` takes \
Deinklang's effect away.";

/// Said by `selftest` when an ordinary recording was heard and another kind
/// does not open or hardly delivers, and that does not tell why.
pub const MAY_KEEP_ANOTHER_SHUT: &str = "\
An ordinary recording works, but not every other kind opens and delivers, and \
the lines above do not tell whether an effect is to blame. Programs that record \
that way may be without the microphone. Run `selftest` again, in case it was \
only for a moment. If it stays like that, `uninstall` takes Deinklang's effect \
away, which shows whether it is the cause; if it is not, an effect of the \
driver may be, for which a newer driver may help.";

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
        for older_kept in [false, true] {
            assert!(undo_incomplete(older_kept).contains("backup was kept"));
            for way_out in ["Keep this window open", "`uninstall`", "restart"] {
                assert!(keep_open(older_kept).contains(way_out), "{way_out}");
            }
            for text in [unfinished(older_kept), still_unfinished(older_kept)] {
                assert!(text.contains("start-audio"), "{text}");
                assert!(text.contains("`uninstall`") && text.contains("`install`"));
            }
        }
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
                let ran = unclear(switch_set, opened_before, true);
                assert!(!ran.contains("unsigned") && ran.contains("does load it"));
                let unclear = unclear(switch_set, opened_before, false);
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
            Outcome::WentBack,
            Outcome::Failed,
        ] {
            assert!(came_to(outcome).contains("setup.log"), "{outcome:?}");
        }
        assert!(came_to(Outcome::MicrophoneUnavailable).contains("refused an effect"));
        // The same exit code as for one that is not connected at all.
        assert!(came_to(Outcome::MicrophoneUnavailable).contains("unplugged"));
        for back in [
            BACK_UNTESTED,
            BACK_UNCLEAR,
            &back_not_run(false),
            &back_not_run(true),
            NOT_PUT_BACK,
            KEEPS_SHUT,
            MAY_KEEP_SHUT,
            MAY_KEEP_ANOTHER_SHUT,
        ] {
            assert!(back.contains("`uninstall`"), "{back}");
        }
        for switch_set in [false, true] {
            let not_run = back_not_run(switch_set);
            assert!(not_run.contains("reboot") && not_run.contains("`selftest`"));
            assert_eq!(not_run.contains("--allow-unsigned"), !switch_set);
        }
        assert!(NOT_PUT_BACK.contains("Run `install` again"));
        for ran in [false, true] {
            assert!(!no_slot(ran, false).contains("--slot"));
            assert!(no_slot(ran, true).contains("No other slot was tried"));
            let excuses = no_slot(ran, false).contains("a kind other than the ordinary one");
            assert_eq!(excuses, ran);
            assert!(no_slot(ran, true).contains("`install --replace` without --slot"));
        }
        assert!(ENHANCEMENTS_RESTORED.contains("on again"));
        let back = came_to(Outcome::WentBack);
        assert!(
            !back.contains("enhancements"),
            "nobody knows that they were off"
        );
        assert!(BACK_WITH_ENHANCEMENTS.contains("were switched off for this microphone before"));
    }

    #[test]
    fn what_was_shut_before_comes_with_whose_doing_it_is_and_what_to_look_at() {
        let kinds = &StreamMode::ALL[1..3];
        for ours in [false, true] {
            let said = shut_from_the_start(kinds, ours);
            assert!(said.contains("\"communications\" and \"raw\""), "{said}");
            assert_eq!(said.contains("this is not its doing"), !ours);
            assert_eq!(said.contains("is on the microphone already"), ours);
            // One sentence on the cause, not two.
            assert_eq!(said.matches("cause").count(), usize::from(ours), "{said}");
            assert!(said.contains("Audio enhancements"), "{said}");
        }
        for others in [
            OtherSlots::Untried,
            OtherSlots::LeftAlone,
            OtherSlots::CutShort,
            OtherSlots::AllTried,
            OtherSlots::NotNeeded,
        ] {
            let said = kept_though_shut(kinds, others);
            let helps = matches!(others, OtherSlots::Untried | OtherSlots::CutShort);
            assert_eq!(said.contains("`install --replace`"), helps);
            // Not where one may be left.
            let none = said.contains("All slots were tried");
            assert_eq!(none, others == OtherSlots::AllTried, "{said}");
            assert!(said.contains("newer driver") && said.contains("cannot be tested"));
            assert!(said.contains("Deinklang") && said.contains("`uninstall`"));
        }
        assert!(known_to_be_shut(kinds).contains("is not known"));
        assert!(not_told(kinds).contains("setup.log"));
        assert!(was_shut_before(kinds).contains("setup.log"));
        assert!(KEEPS_SHUT.contains("`install --replace` looks"));
        // It would not: nobody knows that an effect is to blame.
        assert!(!MAY_KEEP_ANOTHER_SHUT.contains("--replace"));
        assert!(unheard_from_the_start(kinds).contains("is known from before"));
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
        let known: Vec<_> = (0..=20).filter(|code| ![1, 2].contains(code)).collect();
        for code in &known {
            let same = known.iter().filter(|other| says(**other) == says(*code));
            assert_eq!(same.count(), 1, "{code}: {}", says(*code));
        }
        assert_eq!(says(0), "Done.");
        assert!(says(7).contains("`deinklang-apo-setup start-audio`"));
        // Ended by force, or its window closed in the middle.
        for code in [1, 0xC000_013A] {
            assert_eq!(says(code), STOPPED);
        }
    }

    #[test]
    fn the_first_terminal_hears_of_what_is_unfinished_once() {
        let told = |outcome, installation| -> Vec<_> {
            in_the_first_terminal(outcome, installation, false, false).collect()
        };
        let (whole, open) = (Installation::Whole, Installation::Unfinished);
        let newer = Outcome::NewerInstalled;
        assert_eq!(told(newer, whole), [came_to(newer)]);
        assert_eq!(told(newer, open), [came_to(newer), &unfinished(false)]);
        for enough in [Outcome::UndoIncomplete, Outcome::Stopped] {
            assert_eq!(told(enough, open), [came_to(enough), PUT_BACK]);
        }
        let stopped = Outcome::Stopped;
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
            let lines: Vec<_> = in_the_first_terminal(outcome, whole, false, true).collect();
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
                in_the_first_terminal(outcome, Installation::Unfinished, true, false).collect();
            let said = lines.join("\n");
            assert!(said.contains(OLDER_KEPT), "{said}");
            assert!(!said.contains(PUT_BACK), "{said}");
            // Only as what it costs.
            assert_eq!(said.matches("`uninstall`").count(), 1, "{said}");
        }
        for text in [
            unfinished(true),
            still_unfinished(true),
            undo_incomplete(true),
        ] {
            assert!(text.contains(OLDER_KEPT), "{text}");
            assert_eq!(text.matches("`uninstall`").count(), 1, "{text}");
        }
        assert!(keep_open(true).contains("run `install` again"));
        assert!(!keep_open(true).contains("puts everything back"));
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
}
