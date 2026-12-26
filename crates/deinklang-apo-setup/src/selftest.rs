//! The self-test: proof, per kind of stream, that the audio engine runs the
//! processing object on a microphone.
//!
//! Registry values only say what was asked for. Whether Windows went along
//! shows in the shared block, where the object counts every block of audio
//! it processes. The test opens the microphone the way programs do, in
//! each of the four combinations that decide which effects Windows
//! applies, and watches that counter. This module holds the judgement;
//! opening the streams is `crate::win::streams`.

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

/// Whether the results prove that the audio engine loaded the object at
/// all. A busy object counts: something is calling it.
pub fn loaded(results: &[ModeResult]) -> bool {
    results
        .iter()
        .any(|result| matches!(result.verdict, Verdict::Ran | Verdict::Busy))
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
        all[3].verdict = Verdict::Unavailable("the microphone does not offer raw mode".to_owned());
        assert_eq!(
            table(&all),
            [
                "  default             the effect ran",
                "  communications      the effect did NOT run",
                "  raw                 not conclusive: the effect was already running for another program",
                "  communications+raw  could not be tested: the microphone does not offer raw mode",
            ]
        );
    }
}
