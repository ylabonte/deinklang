//! The recording this program makes itself while somebody looks at the
//! displays or calibrates. The effect only runs while a program records, and
//! the spectrum is made of what comes out of it, so both take a stream of our
//! own.

use deinklang_apo_setup::selftest::{Reached, Reaches, StreamMode};

/// The kinds to record in, the best first. The last one only if no other goes
/// through the effect: for it Windows turns down all other sound, as it does
/// for a call.
const ORDER: [StreamMode; 4] = [
    StreamMode::Default,
    StreamMode::Raw,
    StreamMode::CommunicationsRaw,
    StreamMode::Communications,
];

/// The kind to record in: one the self-test saw go through the effect. If it
/// saw none, an ordinary recording shows what an ordinary program gets.
pub fn kind(reaches: Option<&Reaches>) -> StreamMode {
    let ran =
        |mode: &StreamMode| reaches.is_some_and(|reaches| reaches.reached(*mode) == Reached::Ran);
    ORDER.into_iter().find(ran).unwrap_or(StreamMode::Default)
}

/// A recording to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    /// The installation it is for ([`crate::senses::Seen::changes`]). With
    /// another one it is another recording, also if the rest is the same.
    pub installation: u32,
    /// The microphone, as the audio API names it.
    pub endpoint: String,
    pub mode: StreamMode,
}

/// Why Windows does not let this program record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The user has not allowed it to programs like this one.
    Denied,
    /// Another program has the microphone to itself.
    InUse,
    /// Anything else, in Windows' words.
    Other(String),
}

impl Refusal {
    /// By the error's number (an `HRESULT`); `words` is what Windows says
    /// about it.
    pub fn of(code: u32, words: String) -> Self {
        match code {
            // E_ACCESSDENIED.
            0x8007_0005 => Self::Denied,
            // AUDCLNT_E_DEVICE_IN_USE.
            0x8889_000A => Self::InUse,
            _ => Self::Other(words),
        }
    }
}

/// How that recording is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hearing {
    /// There is none, or it is being opened for the first time.
    Closed,
    /// `rate` is that of the samples it delivers.
    Open { rate: u32 },
    /// The last try to open it failed. That stands until one succeeds, also
    /// while the next is under way.
    Failed(Refusal),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_is_of_a_kind_the_effect_was_seen_to_run_for() {
        use Reached::{DidNotRun, NotOffered, Ran, Unknown};
        let reaches = |[default, raw, communications_raw, communications]: [Reached; 4]| Reaches {
            default,
            raw,
            communications_raw,
            communications,
        };
        for (found, mode) in [
            ([Ran, Ran, Ran, Ran], StreamMode::Default),
            ([DidNotRun, Ran, Ran, Ran], StreamMode::Raw),
            (
                [Unknown, NotOffered, Ran, Ran],
                StreamMode::CommunicationsRaw,
            ),
            // Turns other sound down, so only for want of anything else.
            (
                [DidNotRun, NotOffered, Unknown, Ran],
                StreamMode::Communications,
            ),
            ([Unknown; 4], StreamMode::Default),
            ([DidNotRun; 4], StreamMode::Default),
        ] {
            assert_eq!(kind(Some(&reaches(found))), mode, "{found:?}");
        }
        assert_eq!(kind(None), StreamMode::Default, "nobody has tested it");
    }

    #[test]
    fn a_refusal_is_known_by_its_number() {
        let of = |code| Refusal::of(code, "words".to_owned());
        assert_eq!(of(0x8007_0005), Refusal::Denied);
        assert_eq!(of(0x8889_000A), Refusal::InUse);
        for other in [0, 0x8889_0004, 0x8000_4005] {
            assert_eq!(of(other), Refusal::Other("words".to_owned()));
        }
    }
}
