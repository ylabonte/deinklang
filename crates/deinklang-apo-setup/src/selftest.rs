//! The self-test: proof, per kind of stream, that the audio engine runs the
//! processing object on a microphone.
//!
//! Registry values only say what was asked for. Whether Windows went along
//! shows in the shared block, where the object counts every block of audio
//! it processes. The test opens the microphone the way programs do, in
//! each of the four combinations that decide which effects Windows
//! applies, and watches that counter. This module holds the judgement;
//! opening the streams is `crate::win::streams`.

use deinklang_service::attach::Reach;
use serde::{Deserialize, Serialize};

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

/// Why the microphone could not be recorded from at all; the reasons are
/// for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamFault {
    /// Windows does not let this program use the microphone.
    Denied(String),
    /// It is not there, in use by somebody alone, or delivers nothing.
    Unavailable(String),
}

/// What the test found for one kind of stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The object processed audio while the test stream was open, and had
    /// been idle before.
    Ran,
    /// The stream delivered audio past the object.
    DidNotRun,
    /// The object was processing before the stream was opened: it runs, but
    /// for some other program's stream, so this kind of stream is not
    /// proven.
    Busy,
    /// The microphone does not offer this kind of stream, so no program can
    /// open one. Only raw mode can be missing.
    NotOffered,
    /// The stream could not be opened; the reason is for the user.
    Unavailable(String),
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

/// Judges one stream from the object's call counter: how far it moved in
/// the moment before the stream was opened, and how far while it was open.
pub fn verdict(calls_before: u32, calls_during: u32) -> Verdict {
    if calls_before > 0 {
        Verdict::Busy
    } else if calls_during >= ENOUGH_CALLS {
        Verdict::Ran
    } else {
        Verdict::DidNotRun
    }
}

/// What the results say about the audio engine and the object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judgement {
    /// The engine loaded it. A busy object counts: something is calling it.
    Loaded,
    /// At least one stream delivered audio past it, and none through it.
    NotLoaded,
    /// No stream could be opened, which says nothing about the object:
    /// another slot would be no better.
    Untestable,
}

pub fn judge(results: &[ModeResult]) -> Judgement {
    if loaded(results) {
        Judgement::Loaded
    } else if results
        .iter()
        .any(|result| result.verdict == Verdict::DidNotRun)
    {
        Judgement::NotLoaded
    } else {
        Judgement::Untestable
    }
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
    /// The kind of stream could not be tested, or another program kept the
    /// object busy. Also what anything a later version writes is read as.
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
    pub fn of(results: &[ModeResult]) -> Self {
        let reached = |mode: StreamMode| {
            let result = results.iter().find(|result| result.mode == mode);
            match result.map(|result| &result.verdict) {
                Some(Verdict::Ran) => Reached::Ran,
                Some(Verdict::DidNotRun) => Reached::DidNotRun,
                Some(Verdict::NotOffered) => Reached::NotOffered,
                Some(Verdict::Busy | Verdict::Unavailable(_)) | None => Reached::Unknown,
            }
        };
        Self {
            default: reached(StreamMode::Default),
            communications: reached(StreamMode::Communications),
            raw: reached(StreamMode::Raw),
            communications_raw: reached(StreamMode::CommunicationsRaw),
        }
    }

    /// Only what was seen counts: a kind that could not be tested may leave
    /// a program out. One the microphone does not offer leaves out nobody:
    /// no program can ask for it.
    pub fn reach(&self) -> Reach {
        let all = [
            self.default,
            self.communications,
            self.raw,
            self.communications_raw,
        ];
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
                Verdict::NotOffered => {
                    "nothing to test: the microphone does not offer it".to_owned()
                }
                Verdict::Unavailable(reason) => format!("could not be tested: {reason}"),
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
        assert_eq!(verdict(0, 300), Verdict::Ran);
        assert_eq!(verdict(0, ENOUGH_CALLS), Verdict::Ran);
        assert_eq!(verdict(0, ENOUGH_CALLS - 1), Verdict::DidNotRun);
        assert_eq!(verdict(0, 0), Verdict::DidNotRun);
    }

    #[test]
    fn a_counter_that_moved_before_proves_nothing_about_this_stream() {
        assert_eq!(verdict(1, 300), Verdict::Busy);
        assert_eq!(verdict(40, 0), Verdict::Busy);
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
        assert_eq!(judge(&all), Judgement::NotLoaded);
        // One stream that got past the object is enough to know.
        for result in &mut all[1..] {
            result.verdict = Verdict::Unavailable("in use".to_owned());
        }
        assert_eq!(judge(&all), Judgement::NotLoaded);
        all[0].verdict = Verdict::Unavailable("in use".to_owned());
        assert_eq!(judge(&all), Judgement::Untestable);
        all[3].verdict = Verdict::NotOffered;
        assert_eq!(judge(&all), Judgement::Untestable);
        all[2].verdict = Verdict::Busy;
        assert_eq!(judge(&all), Judgement::Loaded);
    }

    #[test]
    fn every_program_is_reached_only_if_every_kind_of_stream_was_seen_to_be() {
        let all = Reaches::of(&results(&StreamMode::ALL));
        assert_eq!(all.reach(), Reach::Every);
        assert_eq!(Reaches::default().reach(), Reach::NotEvery);
        for (at, mode) in StreamMode::ALL.into_iter().enumerate() {
            let mut results = results(&StreamMode::ALL);
            for (verdict, reached) in [
                (Verdict::DidNotRun, Reached::DidNotRun),
                (Verdict::Busy, Reached::Unknown),
                (Verdict::Unavailable(String::new()), Reached::Unknown),
            ] {
                results[at].verdict = verdict;
                let reaches = Reaches::of(&results);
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
        let reaches = Reaches::of(&results);
        assert_eq!(reaches.reach(), Reach::Every);
        // Kept, and read back as what it is.
        let text = toml::to_string(&reaches).unwrap();
        assert!(text.contains("raw = \"not-offered\""), "{text}");
        assert_eq!(toml::from_str::<Reaches>(&text).unwrap(), reaches);
        // What there is still has to be reached, and be there at all.
        results[1].verdict = Verdict::DidNotRun;
        assert_eq!(Reaches::of(&results).reach(), Reach::NotEvery);
        for result in &mut results {
            result.verdict = Verdict::NotOffered;
        }
        assert_eq!(Reaches::of(&results).reach(), Reach::NotEvery);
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
    }
}
