//! The self-test: proof, per kind of stream, that the audio engine runs the
//! processing object on a microphone.
//!
//! Registry values only say what was asked for. Whether Windows went along
//! shows in the shared block, where the object counts every block of audio
//! it processes. The test opens the microphone the way programs do, in
//! each of the four combinations that decide which effects Windows
//! applies, and watches that counter. This module holds the judgement;
//! opening the streams is `crate::win::streams`.
//!
//! A kind of recording that Windows refuses because of an effect speaks
//! against the slot only if it is worse than before: a broken effect of the
//! driver may have been refusing it all along, in every slot. So the same
//! kinds are tried before the first change, and [`judge`] is given what came
//! of it ([`Baseline`]):
//!
//! | Before | With the effect | |
//! | --- | --- | --- |
//! | opened | refused | [`Judgement::LocksOut`] |
//! | not known | refused | the same: nobody knows that it is no worse |
//! | refused, or no telling why | refused, and nothing else is wrong | [`Judgement::NoWorse`] |
//! | anything | no telling why | [`Judgement::GoodEnough`] |
//! | opened | no audio, or the microphone is away | the same |
//! | opened, or in the legacy slot not known | not offered, and nothing else is unclear | [`Judgement::KindLost`] |
//! | anything | opened | [`Judgement::Loaded`], if that is so of every kind |
//!
//! What opened and now does not, or delivers nothing, with no telling why, is
//! named all the same ([`maybe_worse`]), and so is what is not offered any more
//! ([`not_offered_now`]).
//!
//! The ordinary recording is not measured by that. Without it an
//! installation is of no use, whoever is to blame.

use std::time::Duration;

use deinklang_service::attach::Reach;
use serde::{Deserialize, Serialize};

use crate::plan::Slot;

/// How a program can ask for a microphone in shared mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamMode {
    /// No category and no options: recorders, most games.
    Default,
    /// The communications category, which voice chats set.
    Communications,
    /// "Raw": the program asks Windows to leave the signal alone. Only the
    /// endpoint effect runs for such a stream.
    Raw,
    /// Both, which is what Chromium does when the microphone offers raw
    /// mode.
    CommunicationsRaw,
}

impl StreamMode {
    pub const ALL: [Self; 4] = [
        Self::Default,
        Self::Communications,
        Self::Raw,
        Self::CommunicationsRaw,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Communications => "communications",
            Self::Raw => "raw",
            Self::CommunicationsRaw => "communications+raw",
        }
    }

    pub fn communications(self) -> bool {
        matches!(self, Self::Communications | Self::CommunicationsRaw)
    }

    pub fn raw(self) -> bool {
        matches!(self, Self::Raw | Self::CommunicationsRaw)
    }
}

/// Why the microphone could not be recorded from; the reasons are for the
/// user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamFault {
    /// Windows does not let this program use the microphone.
    Denied(String),
    /// It is not there, in use by somebody alone, or delivers nothing.
    Unavailable(String),
    /// Windows could not load or start an effect that is on it.
    Refused(String),
    /// The error fits the microphone as well as an effect.
    Unclear(String),
    /// The microphone does not offer this kind of stream. Only raw mode can
    /// be missing.
    NotOffered(String),
}

/// What the test found for one kind of stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The object processed audio while the test stream was open, and had
    /// been idle before.
    Ran,
    /// The stream delivered audio past the object.
    DidNotRun,
    /// The stream was opened, but hardly any audio arrived. Whether the
    /// object processed some makes no difference: a program that records in
    /// this way has no microphone.
    NoAudio,
    /// The object was processing before the stream was opened: it runs, but
    /// for some other program's stream, so this kind of stream is not
    /// proven.
    Busy,
    /// The microphone does not offer this kind of stream, so no program can
    /// open one. Only raw mode can be missing.
    NotOffered,
    /// The stream could not be opened, because the microphone is gone or
    /// somebody else's; the reason is for the user.
    Unavailable(String),
    /// The stream could not be opened, because Windows could not load or
    /// start an effect on it. That is no fault of the microphone.
    Refused(String),
    /// The stream could not be opened, and the error fits the microphone as
    /// well as an effect.
    Unclear(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeResult {
    pub mode: StreamMode,
    pub verdict: Verdict,
}

/// Blocks of audio the object has to process within the test time to count
/// as running. A stream delivers a hundred a second; a handful rules out a
/// stray call.
pub const ENOUGH_CALLS: u32 = 5;

/// Packets of audio that have to arrive from a stream before it says
/// anything. The engine hands on one for every block it has processed, so
/// this is well over [`ENOUGH_CALLS`]: a fifth of a second.
pub const ENOUGH_PACKETS: u32 = 20;

/// How long a test stream runs at least, and how long it is waited for a
/// microphone that starts slowly. Bluetooth headsets take a second or more
/// to switch to their microphone.
const OPEN: Duration = Duration::from_millis(700);
const LONGEST: Duration = Duration::from_secs(5);

/// Whether so many packets show that the microphone delivers. One or two do
/// not: a stream can stall right after them.
pub fn delivers(packets: u32) -> bool {
    packets >= ENOUGH_PACKETS
}

/// Whether a recording that waits for the microphone to deliver is over.
pub fn waited_enough(elapsed: Duration, packets: u32) -> bool {
    delivers(packets) || elapsed >= LONGEST
}

/// Whether a test stream that has run for `elapsed` can be judged, or is
/// not worth waiting for any longer.
pub fn ran_enough(elapsed: Duration, packets: u32) -> bool {
    elapsed >= OPEN && waited_enough(elapsed, packets)
}

/// Judges one stream from the object's call counter (how far it moved in
/// the moment before the stream was opened, and how far while it was open)
/// and from how many packets of audio arrived.
///
/// The packets come first: behind an effect of the driver that is too slow
/// the object was called all the time, and one packet arrived in five seconds
/// (seen on Windows 11 26H2).
pub fn verdict(calls_before: u32, calls_during: u32, packets: u32) -> Verdict {
    if !delivers(packets) {
        Verdict::NoAudio
    } else if calls_before > 0 {
        Verdict::Busy
    } else if calls_during >= ENOUGH_CALLS {
        Verdict::Ran
    } else {
        Verdict::DidNotRun
    }
}

/// Why a stream could not be opened, from the error's number
/// (an `HRESULT`); `reason` is what Windows says about it.
///
/// The audio engine passes on why it could not load an effect, so the kind
/// of error tells an effect from a microphone that was taken away: a text
/// file in place of the library gave `0x800700C1`, and a library that is no
/// effect `0x800401F9` (seen on Windows 11 26H2). The others are sorted by
/// what they mean and have not been seen here: those of loading a library
/// or starting an effect, and those of a device that is gone or in use.
/// Whatever is in neither list is not guessed at.
pub fn stream_fault(code: u32, reason: String) -> StreamFault {
    use StreamFault::{Denied, NotOffered, Refused, Unavailable, Unclear};
    match code {
        // E_ACCESSDENIED.
        0x8007_0005 => Denied(reason),
        // No such class, no such library, an error in it (REGDB_E_CLASSNOTREG,
        // CLASS_E_CLASSNOTAVAILABLE, CO_E_DLLNOTFOUND, CO_E_ERRORINDLL).
        0x8004_0154 | 0x8004_0111 | 0x800401F8 | 0x800401F9
        // The errors of the audio effects themselves (APOERR_...), and those
        // about signatures (TRUST_E_..., CERT_E_...).
        | 0x887D_0000..=0x887D_FFFF
        | 0x800B_0000..=0x800B_FFFF => Refused(reason),
        // AUDCLNT_E_DEVICE_INVALIDATED, _DEVICE_IN_USE,
        // _ENDPOINT_CREATE_FAILED and _RESOURCES_INVALIDATED.
        0x8889_0004 | 0x8889_000A | 0x8889_000F | 0x8889_0026 => Unavailable(reason),
        // AUDCLNT_E_RAW_MODE_UNSUPPORTED.
        0x8889_0027 => NotOffered(reason),
        // The errors of Windows itself, as an HRESULT.
        0x8007_0000..=0x8007_FFFF => match code & 0xFFFF {
            // A module or a function in it is missing, the file is no
            // library or one for another processor, it holds a virus, its
            // signature is not good, its start failed, a policy or Smart App
            // Control forbids it, its manifest is broken.
            126 | 127 | 193 | 216 | 225 | 577 | 1114 | 1154 | 1260 | 4551 | 4556..=4559
            | 4580..=4582 | 14001 => Refused(reason),
            // No such device, not connected, not found, removed.
            433 | 1167 | 1168 | 1617 => Unavailable(reason),
            _ => Unclear(reason),
        },
        _ => Unclear(reason),
    }
}

/// The same as what the self-test makes of it. The microphone could be
/// recorded from before, so that access is denied now can be about an effect
/// as well.
pub fn not_opened(code: u32, reason: String) -> Verdict {
    stream_fault(code, reason).into()
}

impl From<StreamFault> for Verdict {
    fn from(fault: StreamFault) -> Self {
        match fault {
            StreamFault::Refused(reason) => Self::Refused(reason),
            StreamFault::Unavailable(reason) => Self::Unavailable(reason),
            StreamFault::Denied(reason) | StreamFault::Unclear(reason) => Self::Unclear(reason),
            StreamFault::NotOffered(_) => Self::NotOffered,
        }
    }
}

/// What is known of a kind of recording from before the first change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Earlier {
    Opened,
    /// It did not open, because of an effect or for a reason that may be
    /// one.
    Shut,
    /// The microphone does not offer it, and Deinklang is not the cause. Programs
    /// then record in another way, and would run into it only once it is.
    NotOffered,
    /// Not tried, or the microphone was away or delivered nothing.
    #[default]
    Unknown,
}

impl Earlier {
    pub fn of(verdict: &Verdict) -> Self {
        match verdict {
            Verdict::Ran | Verdict::DidNotRun | Verdict::Busy => Self::Opened,
            Verdict::Refused(_) | Verdict::Unclear(_) => Self::Shut,
            Verdict::NotOffered => Self::NotOffered,
            Verdict::NoAudio | Verdict::Unavailable(_) => Self::Unknown,
        }
    }
}

/// The same for every kind, in the order of [`StreamMode::ALL`]: what the
/// results with the effect are measured by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Baseline {
    kinds: [Earlier; 4],
    /// Whether the results to come are from the legacy slot ([`Slot::PreMix`]).
    legacy: bool,
}

impl Baseline {
    /// A self-test of what was there.
    pub fn of(results: &[ModeResult]) -> Self {
        let mut baseline = Self::default();
        for result in results {
            baseline.note(result.mode, Earlier::of(&result.verdict));
        }
        baseline
    }

    /// The kinds that did not open before an installation that was kept all
    /// the same.
    pub fn kept_with(reaches: Option<Reaches>) -> Self {
        let mut baseline = Self::default();
        baseline.recall(reaches);
        baseline
    }

    /// The same for results from this slot.
    pub fn in_slot(mut self, slot: Slot) -> Self {
        self.legacy = slot == Slot::PreMix;
        self
    }

    /// For what was seen with Deinklang in the legacy slot, which may be why a
    /// kind is not offered.
    pub fn doubt_what_is_not_offered(&mut self) {
        for earlier in &mut self.kinds {
            if *earlier == Earlier::NotOffered {
                *earlier = Earlier::Unknown;
            }
        }
    }

    /// Whether the microphone offers this kind without Deinklang. Where nobody
    /// knows, the legacy slot is suspect: it was seen to cost raw mode every
    /// time, and no other slot ever did.
    fn offers(&self, mode: StreamMode) -> bool {
        match self.earlier(mode) {
            Earlier::Opened => true,
            Earlier::Unknown => self.legacy,
            Earlier::Shut | Earlier::NotOffered => false,
        }
    }

    /// Adds the kinds that did not open even before the installation that is
    /// there now, by its note, and returns them. What was seen goes before
    /// what is remembered: a kind that opened just now is never among them.
    /// Not even while the microphone's effects are switched off, although the
    /// installation switches them on and may so bring back what shuts it. The
    /// programs that ask for it have the microphone now and would lose it, and
    /// in another slot they may not. What it noted as not offered is added too.
    pub fn recall(&mut self, noted: Option<Reaches>) -> Vec<StreamMode> {
        let noted = noted.unwrap_or_default();
        let mut kinds = noted.still_shut();
        kinds.retain(|mode| matches!(self.earlier(*mode), Earlier::Unknown | Earlier::NotOffered));
        for mode in &kinds {
            self.note(*mode, Earlier::Shut);
        }
        for mode in noted.noted_as(Reached::NotOffered) {
            if self.earlier(mode) == Earlier::Unknown {
                self.note(mode, Earlier::NotOffered);
            }
        }
        kinds
    }

    /// The kinds that did not open.
    pub fn shut(&self) -> Vec<StreamMode> {
        let shut = |mode: &StreamMode| self.earlier(*mode) == Earlier::Shut;
        StreamMode::ALL.into_iter().filter(shut).collect()
    }

    pub fn note(&mut self, mode: StreamMode, earlier: Earlier) {
        self.kinds[mode as usize] = earlier;
    }

    pub fn earlier(&self, mode: StreamMode) -> Earlier {
        self.kinds[mode as usize]
    }

    /// Whether it does not count that this kind is refused.
    fn excuses(&self, mode: StreamMode) -> bool {
        mode != StreamMode::Default && self.earlier(mode) == Earlier::Shut
    }
}

/// What the results say about the audio engine and the object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judgement {
    /// The engine loaded it, the stream that every slot serves delivered, and
    /// none was kept from opening by an effect. A busy object counts:
    /// something is calling it.
    Loaded,
    /// The same, but some other kind of stream does not open because of an
    /// effect, and did not before either. That is all that is wrong. A slot to
    /// keep, unless one is looked for in which every kind opens.
    NoWorse,
    /// The same, but raw mode, which opened before, is not offered any more.
    /// That is certain, and a loss of the slot: the legacy one was seen to cost
    /// it every time, so there it counts also if nothing is known from before.
    /// A slot to keep only if no other is looked for, or none is better.
    KindLost,
    /// The same, but some other kind of stream does not open, and the error
    /// does not tell whether an effect is to blame. Or it opened before and
    /// delivers nothing now, or its error is one of the microphone, from which
    /// an ordinary recording was heard all the same. A slot to keep in any
    /// case: nobody knows that another one is a cure, and one was seen in which
    /// nothing opened any more, not even after the effect was taken out of it.
    GoodEnough,
    /// The engine loaded it, but because of an effect some kind of stream
    /// does not open that was not seen shut before: the one that every slot
    /// serves, or another while that one was heard. The programs that ask for
    /// that kind would have no microphone, which is worse than one without
    /// this effect.
    LocksOut,
    /// A stream that every slot serves went past it or did not open because
    /// of an effect, or all streams there are did, and none went through it.
    NotLoaded,
    /// Too little was heard to tell: the stream that every slot serves did
    /// not open, because the microphone is gone or somebody else's, or hardly
    /// delivered. The object may well run in this slot, so trying another
    /// could end in one that serves fewer programs. As for
    /// [`Judgement::Unclear`], other streams make no difference.
    Untestable,
    /// The stream that every slot serves did not open, and the error does not
    /// tell whether that is the microphone's fault or an effect's. Whether
    /// other streams went through the object makes no difference: without
    /// this one the installation is of no use.
    Unclear,
}

pub fn judge(results: &[ModeResult], before: &Baseline) -> Judgement {
    let missed =
        |result: &&ModeResult| matches!(result.verdict, Verdict::DidNotRun | Verdict::Refused(_));
    if loaded(results) {
        let plain_unheard = results
            .iter()
            .any(|result| result.mode == StreamMode::Default && unheard(result));
        // First what is not known of the stream that counts: with that,
        // nothing certain can be said about the slot.
        return if unclear(results) {
            Judgement::Unclear
        } else if plain_unheard {
            Judgement::Untestable
        } else if worse(results, before).is_some() {
            Judgement::LocksOut
        } else if maybe_worse(results, before).is_empty()
            && not_offered_now(results, before).is_empty()
            && Baseline::of(results).shut().is_empty()
        {
            Judgement::Loaded
        } else if results.iter().any(unheard) {
            Judgement::GoodEnough
        } else if !not_offered_now(results, before).is_empty() {
            Judgement::KindLost
        } else {
            Judgement::NoWorse
        };
    }
    // Some slots leave out raw streams, or those of voice chats, and work
    // all the same: that such a stream missed the object says nothing as
    // long as another kind was not heard. No slot leaves out this one.
    let plain = results
        .iter()
        .filter(missed)
        .any(|result| result.mode == StreamMode::Default);
    let all_heard = results.iter().any(|result| missed(&result)) && !results.iter().any(unheard);
    if plain || all_heard {
        Judgement::NotLoaded
    } else if unclear(results) {
        Judgement::Unclear
    } else {
        Judgement::Untestable
    }
}

/// The same where nothing is known from before, as for `selftest`: a kind that
/// the microphone offers counts as one that should open and deliver.
pub fn judge_alone(results: &[ModeResult]) -> Judgement {
    let mut every = Baseline::default();
    for result in results {
        if result.verdict != Verdict::NotOffered {
            every.note(result.mode, Earlier::Opened);
        }
    }
    judge(results, &every)
}

/// Whether nothing certain came of a stream: it delivered nothing, or did not
/// open for a reason other than an effect.
fn unheard(result: &ModeResult) -> bool {
    matches!(
        result.verdict,
        Verdict::NoAudio | Verdict::Unavailable(_) | Verdict::Unclear(_)
    )
}

/// Whether an ordinary recording did not open and the error does not tell why.
pub fn unclear(results: &[ModeResult]) -> bool {
    results.iter().any(|result| {
        result.mode == StreamMode::Default && matches!(result.verdict, Verdict::Unclear(_))
    })
}

/// The first kind of stream that did not open because of an effect, and
/// Windows' reason. The ordinary one, which every slot serves, comes first.
pub fn refusal(results: &[ModeResult]) -> Option<(StreamMode, &str)> {
    worse(results, &Baseline::default())
}

/// The same without the kinds that did not open before either.
pub fn worse<'a>(results: &'a [ModeResult], before: &Baseline) -> Option<(StreamMode, &'a str)> {
    let counts = |mode: &StreamMode| !before.excuses(*mode);
    StreamMode::ALL.into_iter().filter(counts).find_map(|mode| {
        results.iter().find_map(|result| match &result.verdict {
            Verdict::Refused(reason) if result.mode == mode => Some((mode, reason.as_str())),
            _ => None,
        })
    })
}

/// The kinds of stream that opened before and do not now, or deliver nothing,
/// for a reason that does not tell whether an effect is to blame.
pub fn maybe_worse(results: &[ModeResult], before: &Baseline) -> Vec<StreamMode> {
    of_the(results, |result| {
        unheard(result) && before.earlier(result.mode) == Earlier::Opened
    })
}

/// The kinds of stream that are not offered any more: they opened before, or
/// nothing is known of that in the slot that was seen to cost them.
pub fn not_offered_now(results: &[ModeResult], before: &Baseline) -> Vec<StreamMode> {
    of_the(results, |result| {
        result.verdict == Verdict::NotOffered && before.offers(result.mode)
    })
}

fn of_the(results: &[ModeResult], which: impl Fn(&ModeResult) -> bool) -> Vec<StreamMode> {
    let which = results.iter().filter(|result| which(result));
    which.map(|result| result.mode).collect()
}

/// Whether the results prove that the audio engine loaded the object at
/// all.
pub fn loaded(results: &[ModeResult]) -> bool {
    results
        .iter()
        .any(|result| matches!(result.verdict, Verdict::Ran | Verdict::Busy))
}

/// Whether the object ran for one kind of stream, as the backup keeps it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reached {
    Ran,
    DidNotRun,
    /// There is no such stream on this microphone.
    NotOffered,
    /// It does not open, because of an effect or for a reason that may be
    /// one, and did not before the installation either. Kept so that the next
    /// `install` does not take it for something to repair. A setup from
    /// before there was this reads it as unknown.
    StillShut,
    /// Another program kept the object busy. A setup from before there was
    /// this reads it as unknown.
    Busy,
    /// The kind of stream could not be tested, delivered nothing to tell
    /// by, or is not offered any more.
    /// Also what anything a later version writes is read as.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The same for all four kinds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Reaches {
    pub default: Reached,
    pub communications: Reached,
    pub raw: Reached,
    pub communications_raw: Reached,
}

impl Reaches {
    pub fn of(results: &[ModeResult], before: &Baseline) -> Self {
        let reached = |mode: StreamMode| {
            let result = results.iter().find(|result| result.mode == mode);
            match result.map(|result| &result.verdict) {
                Some(Verdict::Ran) => Reached::Ran,
                Some(Verdict::Refused(_) | Verdict::Unclear(_)) if before.excuses(mode) => {
                    Reached::StillShut
                }
                Some(Verdict::DidNotRun | Verdict::Refused(_)) => Reached::DidNotRun,
                Some(Verdict::NotOffered) if !before.offers(mode) => Reached::NotOffered,
                Some(Verdict::Busy) => Reached::Busy,
                Some(
                    Verdict::NotOffered
                    | Verdict::NoAudio
                    | Verdict::Unavailable(_)
                    | Verdict::Unclear(_),
                )
                | None => Reached::Unknown,
            }
        };
        Self::each(reached)
    }

    fn each(reached: impl Fn(StreamMode) -> Reached) -> Self {
        Self {
            default: reached(StreamMode::Default),
            communications: reached(StreamMode::Communications),
            raw: reached(StreamMode::Raw),
            communications_raw: reached(StreamMode::CommunicationsRaw),
        }
    }

    /// The kinds that did not open, neither before the installation nor
    /// with it.
    pub fn still_shut(&self) -> Vec<StreamMode> {
        self.noted_as(Reached::StillShut)
    }

    /// The kinds that opened and went past the object.
    pub fn missed(&self) -> Vec<StreamMode> {
        self.noted_as(Reached::DidNotRun)
    }

    /// The kinds that could not be told from what another program recorded.
    pub fn busy(&self) -> Vec<StreamMode> {
        self.noted_as(Reached::Busy)
    }

    /// The kinds of which the test told nothing certain.
    pub fn unknown(&self) -> Vec<StreamMode> {
        self.noted_as(Reached::Unknown)
    }

    fn noted_as(&self, reached: Reached) -> Vec<StreamMode> {
        let is = |mode: &StreamMode| self.all()[*mode as usize] == reached;
        StreamMode::ALL.into_iter().filter(is).collect()
    }

    /// The same note after a later test: what did not open then and does now
    /// is no longer called shut.
    pub fn updated(&self, results: &[ModeResult]) -> Self {
        let seen = Baseline::of(results);
        let now = Self::of(results, &seen);
        let still = self.still_shut();
        Self::each(|mode| {
            let opens = still.contains(&mode) && seen.earlier(mode) == Earlier::Opened;
            let from = if opens { &now } else { self };
            from.all()[mode as usize]
        })
    }

    /// By kind, in the order of [`StreamMode::ALL`].
    fn all(&self) -> [Reached; 4] {
        [
            self.default,
            self.communications,
            self.raw,
            self.communications_raw,
        ]
    }

    /// Only what was seen counts: a kind that could not be tested may leave
    /// a program out. One the microphone does not offer leaves out nobody:
    /// no program can ask for it.
    pub fn reach(&self) -> Reach {
        let all = self.all();
        let missed = |reached| !matches!(reached, Reached::Ran | Reached::NotOffered);
        if all.contains(&Reached::Ran) && !all.into_iter().any(missed) {
            Reach::Every
        } else {
            Reach::NotEvery
        }
    }
}

/// The results as lines for the user.
pub fn table(results: &[ModeResult]) -> Vec<String> {
    results
        .iter()
        .map(|result| {
            let verdict = match &result.verdict {
                Verdict::Ran => "the effect ran".to_owned(),
                Verdict::DidNotRun => "the effect did NOT run".to_owned(),
                Verdict::Busy => {
                    "not conclusive: the effect was already running for another program".to_owned()
                }
                Verdict::NoAudio => {
                    "not conclusive: hardly any audio arrived from the microphone".to_owned()
                }
                Verdict::NotOffered => {
                    "nothing to test: the microphone does not offer it".to_owned()
                }
                Verdict::Unavailable(reason) | Verdict::Unclear(reason) => {
                    format!("could not be tested: {reason}")
                }
                Verdict::Refused(reason) => {
                    format!("did NOT open, Windows could not load or start an effect: {reason}")
                }
            };
            format!("  {:<19} {verdict}", result.mode.label())
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Results in which the modes named ran and the others did not.
    pub fn results(ran: &[StreamMode]) -> Vec<ModeResult> {
        StreamMode::ALL
            .into_iter()
            .map(|mode| ModeResult {
                mode,
                verdict: if ran.contains(&mode) {
                    Verdict::Ran
                } else {
                    Verdict::DidNotRun
                },
            })
            .collect()
    }

    #[test]
    fn a_counter_that_moves_with_the_stream_is_proof() {
        assert_eq!(verdict(0, 300, 300), Verdict::Ran);
        assert_eq!(verdict(0, ENOUGH_CALLS, ENOUGH_PACKETS), Verdict::Ran);
        let few = ENOUGH_CALLS - 1;
        assert_eq!(verdict(0, few, ENOUGH_PACKETS), Verdict::DidNotRun);
        assert_eq!(verdict(0, 0, 300), Verdict::DidNotRun);
    }

    #[test]
    fn an_object_that_was_given_nothing_to_process_is_not_said_not_to_run() {
        assert_eq!(verdict(0, 0, 0), Verdict::NoAudio);
        assert_eq!(verdict(0, 0, ENOUGH_PACKETS - 1), Verdict::NoAudio);
        // As seen in a machine whose sound system stalled: one packet, and
        // that went through the object.
        assert_eq!(verdict(0, 1, 1), Verdict::NoAudio);
        // As seen behind a slow effect of the driver. That the object was
        // called gives nobody a microphone.
        assert_eq!(verdict(0, 300, 1), Verdict::NoAudio);
        assert_eq!(verdict(0, 300, ENOUGH_PACKETS - 1), Verdict::NoAudio);
        assert_eq!(verdict(40, 300, 1), Verdict::NoAudio);
    }

    #[test]
    fn a_self_test_by_itself_misses_every_kind_that_does_not_deliver_but_none_that_is_not_there() {
        let gone = || Verdict::Unavailable("in use".to_owned());
        for (verdict, wanted) in [
            (Verdict::Ran, Judgement::Loaded),
            (Verdict::DidNotRun, Judgement::Loaded),
            (Verdict::Busy, Judgement::Loaded),
            (Verdict::NotOffered, Judgement::Loaded),
            (Verdict::NoAudio, Judgement::GoodEnough),
            (gone(), Judgement::GoodEnough),
            (no_library(), Judgement::LocksOut),
        ] {
            let mut all = results(&StreamMode::ALL);
            all[2].verdict = verdict;
            assert_eq!(judge_alone(&all), wanted, "{all:?}");
        }
    }

    #[test]
    fn a_microphone_that_starts_slowly_is_waited_for_but_not_for_ever() {
        let just = |time: Duration| time - Duration::from_millis(1);
        // One that delivers at once is watched for a moment all the same.
        assert!(!ran_enough(just(OPEN), 70));
        assert!(ran_enough(OPEN, 70));
        assert!(!ran_enough(OPEN, ENOUGH_PACKETS - 1));
        assert!(!ran_enough(just(LONGEST), 0));
        assert!(ran_enough(just(LONGEST), ENOUGH_PACKETS));
        assert!(ran_enough(LONGEST, 0));
        // Whether it delivers at all is known as soon as it does.
        assert!(!waited_enough(Duration::ZERO, 1));
        assert!(waited_enough(Duration::ZERO, ENOUGH_PACKETS));
        assert!(!waited_enough(just(LONGEST), 0));
        assert!(waited_enough(LONGEST, 0));
    }

    #[test]
    fn a_counter_that_moved_before_proves_nothing_about_this_stream() {
        assert_eq!(verdict(1, 300, 300), Verdict::Busy);
    }

    #[test]
    fn one_stream_that_reached_the_object_shows_it_is_loaded() {
        assert!(!loaded(&[]));
        assert!(!loaded(&results(&[])));
        assert!(loaded(&results(&[StreamMode::Raw])));
        assert!(loaded(&results(&StreamMode::ALL)));

        let mut busy = results(&[]);
        busy[0].verdict = Verdict::Busy;
        assert!(loaded(&busy));
        let mut broken = results(&[]);
        broken[1].verdict = Verdict::Unavailable("no access".to_owned());
        assert!(!loaded(&broken));
    }

    #[test]
    fn a_microphone_that_does_not_open_says_nothing_about_the_object() {
        let mut all = results(&[]);
        assert_eq!(judge(&all, &Baseline::default()), Judgement::NotLoaded);
        // One stream that got past the object is enough to know.
        for result in &mut all[1..] {
            result.verdict = Verdict::Unavailable("in use".to_owned());
        }
        assert_eq!(judge(&all, &Baseline::default()), Judgement::NotLoaded);
        all[0].verdict = Verdict::Unavailable("in use".to_owned());
        assert_eq!(judge(&all, &Baseline::default()), Judgement::Untestable);
        all[3].verdict = Verdict::NotOffered;
        assert_eq!(judge(&all, &Baseline::default()), Judgement::Untestable);
        // Another program keeps the object busy, but an ordinary recording
        // is what the installation is for.
        all[2].verdict = Verdict::Busy;
        assert_eq!(judge(&all, &Baseline::default()), Judgement::Untestable);
        all[0].verdict = Verdict::Busy;
        assert_eq!(judge(&all, &Baseline::default()), Judgement::Loaded);
    }

    #[test]
    fn a_slot_is_only_given_up_when_enough_was_heard_to_say_that_it_does_not_work() {
        let judged = |verdicts: [Verdict; 4]| {
            let results: Vec<_> = StreamMode::ALL
                .into_iter()
                .zip(verdicts)
                .map(|(mode, verdict)| ModeResult { mode, verdict })
                .collect();
            judge(&results, &Baseline::default())
        };
        let gone = || Verdict::Unavailable("in use".to_owned());
        use Verdict::{DidNotRun, NoAudio, NotOffered, Ran};
        assert_eq!(
            judged([NoAudio, NoAudio, NoAudio, NoAudio]),
            Judgement::Untestable
        );
        // An ordinary stream goes through the object in every slot.
        assert_eq!(
            judged([DidNotRun, NoAudio, NoAudio, gone()]),
            Judgement::NotLoaded
        );
        // Others may miss it in a slot that works.
        for unheard in [NoAudio, gone()] {
            assert_eq!(
                judged([unheard, DidNotRun, DidNotRun, DidNotRun]),
                Judgement::Untestable
            );
        }
        // With nothing left to hear, that is all there is to go by.
        assert_eq!(
            judged([NotOffered, DidNotRun, NotOffered, NotOffered]),
            Judgement::NotLoaded
        );
        assert_eq!(judged([Ran, NoAudio, NoAudio, NoAudio]), Judgement::Loaded);
        for unheard in [NoAudio, gone()] {
            assert_eq!(judged([unheard, Ran, Ran, Ran]), Judgement::Untestable);
        }
    }

    /// What Windows says of a file that is no library.
    pub fn no_library() -> Verdict {
        let words = "%1 is not a valid Win32 application. (0x800700C1)";
        not_opened(0x8007_00C1, words.to_owned())
    }

    #[test]
    fn the_error_tells_an_effect_from_a_microphone_or_is_not_guessed_at() {
        let says = |code| not_opened(code, "words".to_owned());
        let words = || "words".to_owned();
        let windows = |numbers: &[u32]| -> Vec<u32> {
            numbers.iter().map(|number| 0x8007_0000 | number).collect()
        };
        let effects = [
            0x8007_00C1, // seen: a text file
            0x8004_01F9, // seen: a library that is no effect
            0x8004_0154, // the class is not registered
            0x8004_0111,
            0x8004_01F8,
            0x800B_0000, // signatures, the first, "none" and the last
            0x800B_0100,
            0x800B_FFFF,
            0x887D_0000, // from the effect, the same
            0x887D_0003,
            0x887D_FFFF,
        ];
        let loading = windows(&[
            126, 127, 193, 216, 225, 577, 1114, 1154, 1260, 4551, 4556, 4557, 4558, 4559, 4580,
            4581, 4582, 14001,
        ]);
        for effect in effects.into_iter().chain(loading) {
            assert_eq!(says(effect), Verdict::Refused(words()), "{effect:#X}");
            let fault = stream_fault(effect, words());
            assert_eq!(fault, StreamFault::Refused(words()), "{effect:#X}");
        }
        let microphones = [0x8889_0004, 0x8889_000A, 0x8889_000F, 0x8889_0026];
        let devices = windows(&[433, 1167, 1168, 1617]);
        for microphone in microphones.into_iter().chain(devices) {
            let gone = Verdict::Unavailable(words());
            assert_eq!(says(microphone), gone, "{microphone:#X}");
            let fault = stream_fault(microphone, words());
            assert_eq!(fault, StreamFault::Unavailable(words()), "{microphone:#X}");
        }
        // Raw mode is not supported.
        assert_eq!(says(0x8889_0027), Verdict::NotOffered);
        // Access denied, file not found, unspecified, the audio service is
        // not running, out of memory.
        for either in [
            0x8007_0005,
            0x8007_0002,
            0x8000_4005,
            0x8889_0010,
            0x8007_000E,
        ] {
            assert_eq!(says(either), Verdict::Unclear(words()), "{either:#X}");
            // Before there is an effect to blame, the first is about the
            // microphone.
            let wanted = if either == 0x8007_0005 {
                StreamFault::Denied(words())
            } else {
                StreamFault::Unclear(words())
            };
            assert_eq!(stream_fault(either, words()), wanted, "{either:#X}");
        }
    }

    #[test]
    fn a_stream_an_effect_keeps_from_opening_counts_against_the_slot() {
        use Verdict::{DidNotRun, NoAudio, Ran};
        let gone = || Verdict::Unavailable("gone".to_owned());
        let unclear = || Verdict::Unclear("access denied".to_owned());
        for (verdicts, wanted) in [
            // As seen in the mode slot, and in the endpoint slot.
            (
                [no_library(), no_library(), DidNotRun, DidNotRun],
                Judgement::NotLoaded,
            ),
            (
                [no_library(), no_library(), no_library(), no_library()],
                Judgement::NotLoaded,
            ),
            // The microphone is taken away after that, or before it.
            ([no_library(), gone(), gone(), gone()], Judgement::NotLoaded),
            ([gone(), gone(), gone(), gone()], Judgement::Untestable),
            // Another stream may have failed by an effect of the driver.
            (
                [NoAudio, no_library(), NoAudio, NoAudio],
                Judgement::Untestable,
            ),
            // It runs, and yet programs would lose the microphone.
            ([no_library(), no_library(), Ran, Ran], Judgement::LocksOut),
            ([Ran, no_library(), Ran, Ran], Judgement::LocksOut),
            ([Ran, Ran, Ran, no_library()], Judgement::LocksOut),
            ([Ran, gone(), NoAudio, DidNotRun], Judgement::Loaded),
            ([Ran, gone(), NoAudio, unclear()], Judgement::GoodEnough),
            ([gone(), Ran, Ran, Ran], Judgement::Untestable),
            ([gone(), gone(), Ran, Ran], Judgement::Untestable),
            (
                [unclear(), unclear(), unclear(), unclear()],
                Judgement::Unclear,
            ),
            ([unclear(), DidNotRun, gone(), gone()], Judgement::Unclear),
            ([gone(), unclear(), gone(), gone()], Judgement::Untestable),
            ([unclear(), Ran, Ran, Ran], Judgement::Unclear),
            // Another kind is refused, but the ordinary one tells nothing.
            ([NoAudio, Ran, no_library(), Ran], Judgement::Untestable),
            ([gone(), Ran, no_library(), Ran], Judgement::Untestable),
            ([unclear(), Ran, no_library(), Ran], Judgement::Unclear),
        ] {
            let results: Vec<_> = StreamMode::ALL
                .into_iter()
                .zip(verdicts)
                .map(|(mode, verdict)| ModeResult { mode, verdict })
                .collect();
            assert_eq!(judge(&results, &Baseline::default()), wanted, "{results:?}");
            let refused = results
                .iter()
                .find(|result| matches!(result.verdict, Verdict::Refused(_)))
                .map(|result| result.mode);
            assert_eq!(refusal(&results).map(|(mode, _)| mode), refused);
        }
    }

    #[test]
    fn a_kind_that_did_not_open_before_does_not_count_unless_it_is_the_ordinary_one() {
        let results = |verdicts: [Verdict; 4]| -> Vec<ModeResult> {
            StreamMode::ALL
                .into_iter()
                .zip(verdicts)
                .map(|(mode, verdict)| ModeResult { mode, verdict })
                .collect()
        };
        use Judgement::{
            GoodEnough, KindLost, Loaded, LocksOut, NoWorse, NotLoaded, Unclear, Untestable,
        };
        use Verdict::{Busy, DidNotRun, NoAudio, NotOffered, Ran};
        let gone = || Verdict::Unavailable("gone".to_owned());
        let unclear = || Verdict::Unclear("access denied".to_owned());
        for (before, earlier, refused_now) in [
            (Ran, Earlier::Opened, LocksOut),
            (DidNotRun, Earlier::Opened, LocksOut),
            (Busy, Earlier::Opened, LocksOut),
            (no_library(), Earlier::Shut, NoWorse),
            (unclear(), Earlier::Shut, NoWorse),
            (NoAudio, Earlier::Unknown, LocksOut),
            (gone(), Earlier::Unknown, LocksOut),
            (NotOffered, Earlier::NotOffered, LocksOut),
        ] {
            let baseline = Baseline::of(&results([Ran, Ran, before, Ran]));
            assert_eq!(baseline.earlier(StreamMode::Raw), earlier);
            let shut = baseline.shut() == [StreamMode::Raw];
            let opened = earlier == Earlier::Opened;
            // It is taken away without a word on why, though the ordinary
            // recording shows that the microphone is there.
            let silent_now = if opened { GoodEnough } else { Loaded };
            assert_eq!(shut, earlier == Earlier::Shut);
            for (now, wanted) in [
                ([Ran, Ran, no_library(), Ran], refused_now),
                // Better, or nothing certain.
                ([Ran, Ran, Ran, Ran], Loaded),
                ([Ran, Ran, DidNotRun, Ran], Loaded),
                ([Ran, Ran, unclear(), Ran], GoodEnough),
                ([Ran, Ran, NoAudio, Ran], silent_now),
                ([Ran, Ran, gone(), Ran], silent_now),
                // That is certain, unless something else is not.
                (
                    [Ran, Ran, NotOffered, Ran],
                    if opened { KindLost } else { Loaded },
                ),
                ([Ran, NoAudio, NotOffered, Ran], GoodEnough),
                // Something else is not clear.
                (
                    [Ran, Ran, no_library(), NoAudio],
                    if refused_now == NoWorse {
                        GoodEnough
                    } else {
                        LocksOut
                    },
                ),
                // Another kind is worse, or the ordinary one is.
                ([Ran, no_library(), no_library(), Ran], LocksOut),
                ([no_library(), Ran, no_library(), Ran], LocksOut),
                // What says more comes first.
                ([gone(), Ran, no_library(), Ran], Untestable),
                ([unclear(), Ran, no_library(), Ran], Unclear),
                ([DidNotRun, DidNotRun, no_library(), DidNotRun], NotLoaded),
            ] {
                let now = results(now);
                assert_eq!(judge(&now, &baseline), wanted, "{earlier:?}, {now:?}");
                let kept = Reaches::of(&now, &baseline);
                let unclear = matches!(now[2].verdict, Verdict::Unclear(_));
                let still = (unclear || matches!(now[2].verdict, Verdict::Refused(_))) && shut;
                assert_eq!(kept.raw == Reached::StillShut, still);
                let maybe = maybe_worse(&now, &baseline).contains(&StreamMode::Raw);
                let not_offered = now[2].verdict == NotOffered;
                assert_eq!(maybe, unheard(&now[2]) && opened);
                let lost = not_offered_now(&now, &baseline) == [StreamMode::Raw];
                assert_eq!(lost, not_offered && opened);
                // What was there before is not called missing.
                assert_eq!(kept.raw == Reached::NotOffered, not_offered && !opened);
                assert_eq!(Baseline::kept_with(Some(kept)).shut().len(), still as usize);
            }
        }
        // Whatever was before, without ordinary recordings it is of no use.
        let shut = results([no_library(), no_library(), Ran, Ran]);
        let baseline = Baseline::of(&shut);
        assert_eq!(judge(&shut, &baseline), LocksOut);
        assert_eq!(worse(&shut, &baseline).unwrap().0, StreamMode::Default);
        let kept = Reaches::of(&shut, &baseline);
        assert_eq!(kept.default, Reached::DidNotRun);
        assert_eq!(kept.reach(), Reach::NotEvery);
        let text = toml::to_string(&kept).unwrap();
        assert!(text.contains("communications = \"still-shut\""), "{text}");
        assert_eq!(toml::from_str::<Reaches>(&text).unwrap(), kept);
        assert_eq!(Baseline::kept_with(None), Baseline::default());
    }

    #[test]
    fn a_noted_kind_is_taken_for_shut_only_if_it_was_not_seen_to_open() {
        let noted = Reaches {
            default: Reached::Ran,
            communications: Reached::StillShut,
            ..Reaches::default()
        };
        let chats = StreamMode::Communications;
        for (verdict, adds, later) in [
            (Verdict::Ran, false, Reached::Ran),
            (Verdict::DidNotRun, false, Reached::DidNotRun),
            (Verdict::NoAudio, true, Reached::StillShut),
            (Verdict::NotOffered, true, Reached::StillShut),
            (no_library(), false, Reached::StillShut),
        ] {
            let mut results = results(&[]);
            results[1].verdict = verdict;
            let mut baseline = Baseline::of(&results);
            let added = baseline.recall(Some(noted));
            assert_eq!(added == [chats], adds, "{results:?}");
            assert_eq!(baseline.excuses(chats), later == Reached::StillShut);
            // Of the others the note says what it did.
            let updated = Reaches {
                communications: later,
                ..noted
            };
            assert_eq!(noted.updated(&results), updated, "{results:?}");
        }
    }

    #[test]
    fn every_program_is_reached_only_if_every_kind_of_stream_was_seen_to_be() {
        let all = Reaches::of(&results(&StreamMode::ALL), &Baseline::default());
        assert_eq!(all.reach(), Reach::Every);
        assert_eq!(Reaches::default().reach(), Reach::NotEvery);
        for (at, mode) in StreamMode::ALL.into_iter().enumerate() {
            let mut results = results(&StreamMode::ALL);
            for (verdict, reached) in [
                (Verdict::DidNotRun, Reached::DidNotRun),
                (Verdict::Busy, Reached::Busy),
                (Verdict::NoAudio, Reached::Unknown),
                (Verdict::Unavailable(String::new()), Reached::Unknown),
                (Verdict::Unclear(String::new()), Reached::Unknown),
                (Verdict::Refused(String::new()), Reached::DidNotRun),
            ] {
                results[at].verdict = verdict;
                let reaches = Reaches::of(&results, &Baseline::default());
                assert_eq!(reaches.reach(), Reach::NotEvery);
                let kept = match mode {
                    StreamMode::Default => reaches.default,
                    StreamMode::Communications => reaches.communications,
                    StreamMode::Raw => reaches.raw,
                    StreamMode::CommunicationsRaw => reaches.communications_raw,
                };
                assert_eq!(kept, reached);
            }
        }
    }

    #[test]
    fn a_microphone_without_raw_mode_leaves_no_program_out() {
        let mut results = results(&StreamMode::ALL);
        for result in &mut results {
            if result.mode.raw() {
                result.verdict = Verdict::NotOffered;
            }
        }
        let reaches = Reaches::of(&results, &Baseline::default());
        assert_eq!(reaches.reach(), Reach::Every);
        // Kept, and read back as what it is.
        let text = toml::to_string(&reaches).unwrap();
        assert!(text.contains("raw = \"not-offered\""), "{text}");
        assert_eq!(toml::from_str::<Reaches>(&text).unwrap(), reaches);
        // What there is still has to be reached, and be there at all.
        results[1].verdict = Verdict::DidNotRun;
        assert_eq!(
            Reaches::of(&results, &Baseline::default()).reach(),
            Reach::NotEvery
        );
        for result in &mut results {
            result.verdict = Verdict::NotOffered;
        }
        assert_eq!(
            Reaches::of(&results, &Baseline::default()).reach(),
            Reach::NotEvery
        );
    }

    #[test]
    fn the_four_kinds_of_stream_are_what_programs_ask_for() {
        let asks: Vec<(bool, bool)> = StreamMode::ALL
            .into_iter()
            .map(|mode| (mode.communications(), mode.raw()))
            .collect();
        assert_eq!(
            asks,
            [(false, false), (true, false), (false, true), (true, true)]
        );
    }

    #[test]
    fn the_results_read_as_a_table() {
        let mut all = results(&[StreamMode::Default]);
        all[2].verdict = Verdict::Busy;
        all[3].verdict = Verdict::NotOffered;
        assert_eq!(
            table(&all),
            [
                "  default             the effect ran",
                "  communications      the effect did NOT run",
                "  raw                 not conclusive: the effect was already running for another program",
                "  communications+raw  nothing to test: the microphone does not offer it",
            ]
        );
        all[0].verdict = Verdict::Unavailable("in use".to_owned());
        assert_eq!(
            table(&all)[0],
            "  default             could not be tested: in use"
        );
        all[0].verdict = Verdict::Unclear("access denied".to_owned());
        assert_eq!(
            table(&all)[0],
            "  default             could not be tested: access denied"
        );
        all[0].verdict = no_library();
        assert_eq!(
            table(&all)[0],
            "  default             did NOT open, Windows could not load or start an effect: \
             %1 is not a valid Win32 application. (0x800700C1)"
        );
        all[0].verdict = Verdict::NoAudio;
        assert_eq!(
            table(&all)[0],
            "  default             not conclusive: hardly any audio arrived from the microphone"
        );
    }
}
