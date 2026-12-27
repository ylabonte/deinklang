//! Puts into words what the service and the engine report as reasons.
//!
//! They say what is the case and leave the saying to whoever knows the
//! user's language. That is here, for the window and the command line
//! alike.

use deinklang_engine::Error as AudioError;
use deinklang_engine::identity::NAME;
use deinklang_service::config::{Error as ConfigError, Fault};
use deinklang_text::{Message, Texts};

/// Why there is no audio.
pub fn audio(texts: Texts, error: &AudioError) -> String {
    match error {
        AudioError::Unsupported => texts.say(Message::AudioUnsupported),
        AudioError::AlreadyRunning => texts.say(Message::AlreadyRunning { name: NAME }),
        AudioError::NoAnswer => texts.say(Message::AudioNoAnswer),
        AudioError::ThreadNotStarted(detail) => {
            texts.say(Message::AudioThreadNotStarted { detail })
        }
        AudioError::ThreadEnded => texts.say(Message::AudioThreadEnded),
        AudioError::Format => texts.say(Message::AudioFormat),
        // The words of the audio system: there is nothing to translate.
        AudioError::Backend(words) => words.clone(),
    }
}

/// Why a configuration could not be read or written.
pub fn configuration(texts: Texts, error: &ConfigError) -> String {
    let file = error.path.display().to_string();
    match &error.fault {
        Fault::System(detail) | Fault::Toml(detail) => texts.say(Message::FileProblem {
            file: &file,
            detail,
        }),
        Fault::UnusableNumber(key) => texts.say(Message::UnusableNumber { file: &file, key }),
    }
}

/// What of an audio error is in the words of a system and not in ours: the
/// same in every language.
#[cfg(test)]
pub fn words_of_the_system(error: &AudioError) -> Option<&str> {
    match error {
        AudioError::ThreadNotStarted(words) | AudioError::Backend(words) => Some(words),
        AudioError::Unsupported
        | AudioError::AlreadyRunning
        | AudioError::NoAnswer
        | AudioError::ThreadEnded
        | AudioError::Format => None,
    }
}

/// What of a configuration error is not in our words: the name of the
/// file, and what a system or a library said or the key it is about.
#[cfg(test)]
pub fn names_in(error: &ConfigError) -> [String; 2] {
    let (Fault::System(detail) | Fault::Toml(detail) | Fault::UnusableNumber(detail)) =
        &error.fault;
    [error.path.display().to_string(), detail.clone()]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use deinklang_text::{Language, proof};

    use super::*;

    /// Every reason the engine can give, with words of a system where
    /// there are any.
    fn audio_errors() -> Vec<AudioError> {
        // Without the last arm this does not build: a new reason has to be
        // added to the list below.
        let listed = |error: &AudioError| match error {
            AudioError::Unsupported
            | AudioError::AlreadyRunning
            | AudioError::NoAnswer
            | AudioError::ThreadNotStarted(_)
            | AudioError::ThreadEnded
            | AudioError::Format
            | AudioError::Backend(_) => (),
        };
        let errors = vec![
            AudioError::Unsupported,
            AudioError::AlreadyRunning,
            AudioError::NoAnswer,
            AudioError::ThreadNotStarted("resource temporarily unavailable".into()),
            AudioError::ThreadEnded,
            AudioError::Format,
            AudioError::Backend("PipeWire: connection refused".into()),
        ];
        errors.iter().for_each(listed);
        errors
    }

    fn config_errors() -> Vec<ConfigError> {
        let listed = |fault: &Fault| match fault {
            Fault::System(_) | Fault::Toml(_) | Fault::UnusableNumber(_) => (),
        };
        let faults = vec![
            Fault::System("permission denied".into()),
            Fault::Toml("invalid type".into()),
            Fault::UnusableNumber("macros.warmth".into()),
        ];
        faults.iter().for_each(listed);
        faults
            .into_iter()
            .map(|fault| ConfigError {
                path: PathBuf::from("/somewhere/config.toml"),
                fault,
            })
            .collect()
    }

    #[test]
    fn reasons_come_out_in_the_language_asked_for() {
        let english = Texts::new(Language::En);
        let german = Texts::new(Language::De);
        assert_eq!(
            audio(english, &AudioError::AlreadyRunning),
            "another instance of Deinklang is already running"
        );
        assert_eq!(
            audio(german, &AudioError::AlreadyRunning),
            "es läuft schon eine andere Instanz von Deinklang"
        );
        assert_eq!(
            audio(german, &AudioError::ThreadNotStarted("EAGAIN".into())),
            "der Audio-Thread ließ sich nicht starten: EAGAIN"
        );
        let errors = config_errors();
        assert_eq!(
            configuration(english, &errors[2]),
            "/somewhere/config.toml: macros.warmth is not a number that can be used"
        );
        assert_eq!(
            configuration(german, &errors[2]),
            "/somewhere/config.toml: macros.warmth ist keine Zahl, mit der sich arbeiten lässt"
        );
    }

    #[test]
    fn what_a_system_said_is_passed_on_word_for_word() {
        for language in Language::ALL {
            let texts = Texts::new(language);
            let refused = AudioError::Backend("PipeWire: connection refused".into());
            assert_eq!(audio(texts, &refused), "PipeWire: connection refused");
            let errors = config_errors();
            assert_eq!(
                configuration(texts, &errors[0]),
                "/somewhere/config.toml: permission denied"
            );
            assert_eq!(
                configuration(texts, &errors[1]),
                "/somewhere/config.toml: invalid type"
            );
        }
    }

    #[test]
    fn every_reason_has_words_from_the_tables_in_every_language() {
        for language in Language::ALL {
            let texts = Texts::proof(language);
            for error in audio_errors() {
                let words = audio(texts, &error);
                // Only the program's name and what a system said are not
                // from the tables ...
                let system = words_of_the_system(&error).unwrap_or_default();
                let stray = proof::stray_besides(&words, &[NAME, system]);
                assert_eq!(stray, None, "{error:?}: {words}");
                // ... and what a system said is not taken for ours.
                let first = system
                    .split(|character: char| !character.is_alphanumeric())
                    .find(|word| !word.is_empty())
                    .map(str::to_owned);
                let stray = proof::stray_besides(&words, &[NAME]);
                assert_eq!(stray, first, "{error:?}: {words}");
                assert!(!words.is_empty());
            }
            for error in config_errors() {
                let words = configuration(texts, &error);
                let stray = proof::stray_besides(&words, &names_in(&error));
                assert_eq!(stray, None, "{error:?}: {words}");
                assert!(proof::stray(&words).is_some(), "{error:?}: {words}");
            }
        }
    }
}
