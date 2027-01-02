//! Puts into words what the service and the engine report as reasons.
//!
//! They say what is the case and leave the saying to whoever knows the
//! user's language. That is here, for the window and the command line
//! alike.

use deinklang_engine::identity::NAME;
use deinklang_engine::{Error as AudioError, InputDevice};
use deinklang_service::config::{Error as ConfigError, Fault};
use deinklang_service::host::{Fault as HostFault, NoPlace};
use deinklang_service::link::Outage;
#[cfg(test)]
use deinklang_service::proto::Trouble;
use deinklang_service::proto::{ProcessorTrouble, Unread};
use deinklang_service::wire::PROTOCOL;
use deinklang_text::{Amount, Message, Texts};

/// The program that sets up a microphone for being processed in place, as
/// it is called on a command line.
pub const SETUP: &str = "deinklang-apo-setup";

/// Its file, which is what Windows calls it when it asks for permission.
pub const SETUP_FILE: &str = "deinklang-apo-setup.exe";

/// The file of the package that says what to do by hand (`docs/windows-trial.md`,
/// which `ci/build-windows.sh` puts there). Not the README, which is not in it.
pub const SHEET: &str = "windows-trial.txt";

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

/// What a microphone that is processed in place is called.
pub fn processed(texts: Texts, microphone: Option<&InputDevice>) -> String {
    microphone
        .map(|device| device.name.clone())
        .filter(|name| !name.trim().is_empty())
        // Known by no name, and still the microphone.
        .unwrap_or_else(|| texts.say(Message::Microphone))
}

/// What is wrong with a `microphone` that is processed in place: a
/// sentence that stands for itself. What helps is said by the commands of the
/// setup, for a terminal.
pub fn processor(
    texts: Texts,
    trouble: &ProcessorTrouble,
    microphone: Option<&InputDevice>,
) -> String {
    let (name, setup) = (NAME, SETUP);
    match trouble {
        ProcessorTrouble::Outdated => texts.say(Message::ProcessorOutdated { name, setup }),
        ProcessorTrouble::Newer => texts.say(Message::ProcessorNewer { name, setup }),
        ProcessorTrouble::Incomplete => texts.say(Message::ProcessorIncomplete { name, setup }),
        ProcessorTrouble::HalfReplaced => texts.say(Message::ProcessorHalfReplaced { name, setup }),
        ProcessorTrouble::Unreadable(Unread::InUse) => texts.say(Message::ProcessorUnreadableInUse),
        ProcessorTrouble::Unreadable(Unread::Newer) => {
            texts.say(Message::ProcessorUnreadableNewer { name })
        }
        ProcessorTrouble::Unreadable(Unread::Foreign) => {
            texts.say(Message::ProcessorForeign { name, setup })
        }
        ProcessorTrouble::Unreadable(Unread::Damaged) => {
            texts.say(Message::ProcessorUnreadable { name, setup })
        }
        ProcessorTrouble::SoundOff => texts.say(Message::ProcessorSoundOff { setup }),
        ProcessorTrouble::SwitchedOff => texts.say(Message::ProcessorSwitchedOff { setup }),
        ProcessorTrouble::NotRunning => texts.say(Message::ProcessorNotRunning { name, setup }),
        ProcessorTrouble::WrongRate(rate) => {
            let rate = Amount::frequency(*rate as f32);
            texts.say(Message::ProcessorWrongRate { name, rate })
        }
        ProcessorTrouble::Faulted => texts.say(Message::ProcessorFaulted),
        ProcessorTrouble::AccessDenied => texts.say(Message::ProcessorAccessDenied),
        ProcessorTrouble::ExclusiveUse => texts.say(Message::ProcessorExclusiveUse { name }),
        ProcessorTrouble::MicrophoneGone => {
            let microphone = &processed(texts, microphone);
            texts.say(Message::ProcessorMicrophoneGone { microphone })
        }
        ProcessorTrouble::OtherUser => texts.say(Message::ProcessorOtherUser),
        ProcessorTrouble::OutOfReach(detail) => texts.say(Message::ProcessorOutOfReach { detail }),
        ProcessorTrouble::System(words) if words.is_empty() => {
            texts.say(Message::ProcessorUnknownProblem { setup })
        }
        ProcessorTrouble::System(detail) => texts.say(Message::ProcessorProblem { detail }),
    }
}

/// The same in a window that has a button for what helps, or shows that there is
/// none: it sends nobody to a terminal, which a user of the window need not know
/// how to use.
pub fn processor_here(
    texts: Texts,
    trouble: &ProcessorTrouble,
    microphone: Option<&InputDevice>,
) -> String {
    let (name, sheet) = (NAME, SHEET);
    texts.say(match trouble {
        ProcessorTrouble::Newer => Message::ProcessorNewerHere { name },
        ProcessorTrouble::Incomplete => Message::ProcessorIncompleteHere { name },
        ProcessorTrouble::HalfReplaced => Message::ProcessorHalfReplacedHere { name },
        ProcessorTrouble::Unreadable(Unread::Foreign) => {
            Message::ProcessorForeignHere { name, sheet }
        }
        ProcessorTrouble::Unreadable(Unread::Damaged) => Message::ProcessorUnreadableHere { sheet },
        ProcessorTrouble::SoundOff => Message::ProcessorSoundOffHere,
        ProcessorTrouble::SwitchedOff => Message::ProcessorSwitchedOffHere,
        ProcessorTrouble::Outdated => Message::ProcessorOutdatedHere { name },
        ProcessorTrouble::NotRunning => Message::ProcessorNotRunningHere { name },
        ProcessorTrouble::System(words) if words.is_empty() => Message::ProcessorUnknownProblemHere,
        other => return processor(texts, other, microphone),
    })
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
        Fault::TooLong(key) => texts.say(Message::TextTooLong { file: &file, key }),
        Fault::ControlCharacter(key) => texts.say(Message::ControlCharacter { file: &file, key }),
    }
}

/// Why the platform's part of the service did not work.
pub fn place(texts: Texts, fault: &HostFault) -> String {
    match fault {
        HostFault::Taken => texts.say(Message::ServiceAlreadyRuns),
        HostFault::NoPlace(NoPlace::Unsupported) => texts.say(Message::ServiceUnsupported),
        HostFault::NoPlace(NoPlace::NotSet(variable)) => {
            texts.say(Message::NoPlaceForService { variable })
        }
        HostFault::NoPlace(NoPlace::NotPrivate(directory)) => texts.say(Message::PlaceNotPrivate {
            directory: &directory.display().to_string(),
        }),
        HostFault::NoPlace(NoPlace::NameTaken(name)) => texts.say(Message::NameOfServiceTaken {
            name: &name.display().to_string(),
        }),
        // What the system refused that is about no file: its words are
        // all there is to say.
        HostFault::System { path, words } if path.as_os_str().is_empty() => words.clone(),
        HostFault::System { path, words } => texts.say(Message::FileProblem {
            file: &path.display().to_string(),
            detail: words,
        }),
    }
}

/// The claim to do the processing in this program, or why it must not.
pub fn claimed<T>(texts: Texts, claim: Result<T, HostFault>) -> Result<T, String> {
    claim.map_err(|fault| match fault {
        HostFault::Taken => texts.say(Message::AlreadyOpen { name: NAME }),
        other => place(texts, &other),
    })
}

/// Whether the service an outage is about is older than this program, so
/// that it can be ended and replaced by this program's own.
pub fn replaceable(outage: &Outage) -> bool {
    matches!(outage, Outage::OtherVersion { protocol, .. } if *protocol < PROTOCOL)
}

/// Why there is no line to the service.
pub fn outage(texts: Texts, outage: &Outage) -> String {
    match outage {
        Outage::Ended => texts.say(Message::ServiceEnded),
        Outage::Lost => texts.say(Message::ServiceLost),
        Outage::NotStarted(None) => texts.say(Message::ServiceNotStarted),
        Outage::NotStarted(Some(detail)) => texts.say(Message::ServiceNotStartedBecause { detail }),
        Outage::OtherVersion {
            program, process, ..
        } => {
            let (program, process) = (program.as_str(), *process);
            texts.say(if replaceable(outage) {
                Message::OlderService { program, process }
            } else {
                Message::NewerService { program, process }
            })
        }
        Outage::OtherConfiguration(file) => texts.say(Message::OtherConfiguration { file }),
        Outage::Dropped => texts.say(Message::ServiceDropped),
        Outage::Full => texts.say(Message::ServiceFull),
        Outage::Stranger => texts.say(Message::ServiceStranger),
        Outage::NoService => texts.say(Message::NoServiceRunning),
        Outage::Silent => texts.say(Message::ServiceSilent),
        Outage::NotEnded => texts.say(Message::ServiceNotEnded),
        Outage::Fault(fault) => place(texts, fault),
    }
}

/// One of everything that can be wrong with a microphone that is processed
/// in place, with the name of its picture for each. A new one does not build in
/// [`processor`] until it is listed there, and belongs here then.
#[cfg(test)]
pub fn processor_troubles() -> Vec<(&'static str, ProcessorTrouble)> {
    vec![
        ("trouble-outdated", ProcessorTrouble::Outdated),
        ("trouble-incomplete", ProcessorTrouble::Incomplete),
        ("trouble-half-replaced", ProcessorTrouble::HalfReplaced),
        ("trouble-newer", ProcessorTrouble::Newer),
        (
            "trouble-unreadable-in-use",
            ProcessorTrouble::Unreadable(Unread::InUse),
        ),
        (
            "trouble-unreadable-newer",
            ProcessorTrouble::Unreadable(Unread::Newer),
        ),
        (
            "trouble-foreign",
            ProcessorTrouble::Unreadable(Unread::Foreign),
        ),
        (
            "trouble-unreadable",
            ProcessorTrouble::Unreadable(Unread::Damaged),
        ),
        ("trouble-sound-off", ProcessorTrouble::SoundOff),
        ("trouble-switched-off", ProcessorTrouble::SwitchedOff),
        ("trouble-not-running", ProcessorTrouble::NotRunning),
        ("trouble-wrong-rate", ProcessorTrouble::WrongRate(384_000)),
        ("trouble-faulted", ProcessorTrouble::Faulted),
        ("trouble-access-denied", ProcessorTrouble::AccessDenied),
        ("trouble-exclusive-use", ProcessorTrouble::ExclusiveUse),
        ("trouble-microphone-gone", ProcessorTrouble::MicrophoneGone),
        ("trouble-other-user", ProcessorTrouble::OtherUser),
        (
            "trouble-out-of-reach",
            ProcessorTrouble::OutOfReach(
                "The process cannot access the file because it is being used by another process. \
                 (os error 32)"
                    .into(),
            ),
        ),
        (
            "trouble-system-problem",
            ProcessorTrouble::System("Element not found. (0x80070490)".into()),
        ),
        (
            "trouble-unknown-problem",
            ProcessorTrouble::System(String::new()),
        ),
    ]
}

/// What of a trouble is in the words of a system and not in ours: the
/// same in every language.
#[cfg(test)]
pub fn words_of_the_system(trouble: &Trouble) -> Option<&str> {
    match trouble {
        Trouble::Engine(AudioError::ThreadNotStarted(words) | AudioError::Backend(words))
        | Trouble::Processor(
            ProcessorTrouble::OutOfReach(words) | ProcessorTrouble::System(words),
        ) => Some(words.as_str()).filter(|words| !words.is_empty()),
        Trouble::Engine(_) | Trouble::Processor(_) => None,
    }
}

/// What of a configuration error is not in our words: the name of the
/// file, and what a system or a library said or the key it is about.
#[cfg(test)]
pub fn names_in(error: &ConfigError) -> [String; 2] {
    let (Fault::System(detail)
    | Fault::Toml(detail)
    | Fault::UnusableNumber(detail)
    | Fault::TooLong(detail)
    | Fault::ControlCharacter(detail)) = &error.fault;
    [error.path.display().to_string(), detail.clone()]
}

/// What of a reason for there being no line to the service is not in our
/// words: versions and numbers of processes, files, what a system said.
#[cfg(test)]
pub fn names_in_outage(outage: &Outage) -> Vec<String> {
    match outage {
        Outage::NotStarted(Some(words)) => vec![words.clone()],
        Outage::OtherVersion {
            program, process, ..
        } => vec![program.clone(), process.to_string()],
        Outage::OtherConfiguration(file) => vec![file.clone()],
        Outage::Fault(HostFault::NoPlace(NoPlace::NotSet(variable))) => {
            vec![(*variable).to_owned()]
        }
        Outage::Fault(HostFault::NoPlace(NoPlace::NotPrivate(directory))) => {
            vec![directory.display().to_string()]
        }
        Outage::Fault(HostFault::NoPlace(NoPlace::NameTaken(name))) => {
            vec![name.display().to_string()]
        }
        Outage::Fault(HostFault::System { path, words }) => {
            vec![path.display().to_string(), words.clone()]
        }
        Outage::Ended
        | Outage::Lost
        | Outage::NotStarted(None)
        | Outage::Dropped
        | Outage::Full
        | Outage::Stranger
        | Outage::NoService
        | Outage::Silent
        | Outage::NotEnded
        | Outage::Fault(HostFault::Taken | HostFault::NoPlace(NoPlace::Unsupported)) => Vec::new(),
    }
}

/// One of every reason for there being no line to the service. A new
/// reason does not build in [`names_in_outage`] until it is listed there,
/// and belongs here then.
#[cfg(test)]
pub fn outages() -> Vec<Outage> {
    use deinklang_service::proto::Lifetime;

    let version = |protocol| Outage::OtherVersion {
        protocol,
        program: "0.0.9".into(),
        process: 4711,
        lifetime: Lifetime::Stays,
        config_file: None,
    };
    let fault = Outage::Fault;
    vec![
        Outage::Ended,
        Outage::Lost,
        Outage::NotStarted(None),
        Outage::NotStarted(Some("No such file or directory".into())),
        version(PROTOCOL - 1),
        version(PROTOCOL + 1),
        Outage::OtherConfiguration("/elsewhere/config.toml".into()),
        Outage::Dropped,
        Outage::Full,
        Outage::Stranger,
        Outage::NoService,
        Outage::Silent,
        Outage::NotEnded,
        fault(HostFault::Taken),
        fault(HostFault::NoPlace(NoPlace::Unsupported)),
        fault(HostFault::NoPlace(NoPlace::NotSet("XDG_RUNTIME_DIR"))),
        fault(HostFault::NoPlace(NoPlace::NotPrivate(
            "/run/shared".into(),
        ))),
        fault(HostFault::NoPlace(NoPlace::NameTaken(
            r"\\.\pipe\deinklang-S-1-5-21-1".into(),
        ))),
        fault(HostFault::System {
            path: "/run/user/1000/deinklang/service.sock".into(),
            words: "Permission denied".into(),
        }),
        // What the system refused that is about no file: a thread.
        fault(HostFault::System {
            path: std::path::PathBuf::new(),
            words: "Resource temporarily unavailable".into(),
        }),
    ]
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use deinklang_text::{Language, proof};

    use super::*;
    use crate::{Complaint, Failure};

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
            Fault::System(_)
            | Fault::Toml(_)
            | Fault::UnusableNumber(_)
            | Fault::TooLong(_)
            | Fault::ControlCharacter(_) => (),
        };
        let faults = vec![
            Fault::System("permission denied".into()),
            Fault::Toml("invalid type".into()),
            Fault::UnusableNumber("macros.warmth".into()),
            Fault::TooLong("input".into()),
            Fault::ControlCharacter("input".into()),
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

    /// It finds what it presses and waits for by the words of the window,
    /// and runs nowhere but in a virtual machine.
    #[test]
    fn the_trial_in_the_virtual_machine_looks_for_words_the_window_has() {
        // What it does, and not what its comments say of it.
        let script = include_str!("../../../ci/vm/windows-trial.ps1");
        let code = script.lines().filter(|line| !line.trim().starts_with('#'));
        let script = code.collect::<Vec<_>>().join("\n");
        let texts = Texts::new(Language::En);
        // An element is found by the whole of its text, and the message box of
        // a second start is one.
        let taken = claimed::<()>(texts, Err(HostFault::Taken)).unwrap_err();
        let second = Complaint::new(texts, Failure::Failed(taken));
        let mut wanted = vec![second.shown(Some(Path::new("window.log")))];
        wanted.extend(
            [
                Message::Calibrate,
                Message::StartMeasuring,
                Message::SpeechTitle,
                Message::Apply,
                Message::HearOriginal,
                Message::OriginalOn,
                Message::SetUpStart,
                Message::Later,
                Message::Settings,
                Message::RemoveFromMicrophone,
                Message::Remove,
                Message::OverRemoved { name: NAME },
            ]
            // Windows PowerShell reads the script as if it were in the code page
            // of the machine, so that has to spell this one out.
            .map(|message| texts.say(message).replace('…', "$([char]0x2026)")),
        );
        for words in wanted {
            assert!(script.contains(&format!("\"{words}\"")), "{words}");
        }
        assert!(script.is_ascii());
        // A message box is found by its class, and closed: its button has no
        // way to be pressed. The main window that Windows names may be one
        // that nobody sees.
        assert!(script.contains("ClassName -eq \"#32770\""));
        assert!(!script.contains("Push-Button \"OK\""));
        assert!(!script.contains("MainWindow"));
    }

    #[test]
    fn a_program_that_is_started_twice_says_that_it_is_open_already() {
        for (language, words) in [
            (Language::En, "Deinklang is already open."),
            (Language::De, "Deinklang ist schon geöffnet."),
        ] {
            let texts = Texts::new(language);
            assert_eq!(claimed(texts, Ok("claim")), Ok("claim"));
            let taken = claimed::<()>(texts, Err(HostFault::Taken));
            assert_eq!(taken.unwrap_err(), words);
            // Anything else is no other program.
            let refused = HostFault::System {
                path: PathBuf::new(),
                words: "too many threads".into(),
            };
            let refused = claimed::<()>(texts, Err(refused));
            assert_eq!(refused.unwrap_err(), "too many threads");
        }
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
        assert_eq!(
            configuration(english, &errors[3]),
            "/somewhere/config.toml: input is too long"
        );
        assert_eq!(
            configuration(german, &errors[4]),
            "/somewhere/config.toml: input enthält ein Steuerzeichen"
        );

        let all = outages();
        let said = |texts| -> Vec<String> {
            let words = all.iter().map(|reason| outage(texts, reason));
            words.collect()
        };
        assert_eq!(
            said(english),
            [
                "the service was ended",
                "the service ended unexpectedly",
                "the service could not be started",
                "the service could not be started: No such file or directory",
                "a service of an older version is running (version 0.0.9, process 4711)",
                "a service of a newer version is running; `deinklang quit` ends it \
                 (version 0.0.9, process 4711)",
                "the service that is running keeps another configuration file; \
                 `deinklang quit` ends it (/elsewhere/config.toml)",
                "the service has closed the connection",
                "the service takes no more connections",
                "what listens in the place of the service is not yours",
                "no service is running",
                "the service does not answer",
                "the service did not end in time",
                "the service is already running",
                "the service is not supported on this platform yet",
                "XDG_RUNTIME_DIR is not set, so there is no place for the service",
                "/run/shared is not yours alone, so the service could not be kept to \
                 yourself there",
                "another program holds the name \\\\.\\pipe\\deinklang-S-1-5-21-1, which the \
                 service needs, so the service cannot start",
                "/run/user/1000/deinklang/service.sock: Permission denied",
                "Resource temporarily unavailable",
            ]
        );
        // What a terminal gets that says nothing about itself.
        assert!(said(english).iter().all(|words| words.is_ascii()));
        assert_eq!(
            said(german),
            [
                "der Dienst wurde beendet",
                "der Dienst hat sich unerwartet beendet",
                "der Dienst ließ sich nicht starten",
                "der Dienst ließ sich nicht starten: No such file or directory",
                "es läuft ein Dienst einer älteren Version (Version 0.0.9, Prozess 4711)",
                "es läuft ein Dienst einer neueren Version; `deinklang quit` beendet ihn \
                 (Version 0.0.9, Prozess 4711)",
                "der laufende Dienst nutzt eine andere Konfigurationsdatei; \
                 `deinklang quit` beendet ihn (/elsewhere/config.toml)",
                "der Dienst hat die Verbindung geschlossen",
                "der Dienst nimmt keine weitere Verbindung an",
                "an der Stelle des Dienstes lauscht etwas, das nicht dir gehört",
                "es läuft kein Dienst",
                "der Dienst antwortet nicht",
                "der Dienst hat sich nicht rechtzeitig beendet",
                "der Dienst läuft schon",
                "auf diesem System wird der Dienst noch nicht unterstützt",
                "XDG_RUNTIME_DIR ist nicht gesetzt, also gibt es keinen Ort für den Dienst",
                "/run/shared gehört nicht dir allein, also ließe sich der Dienst dort nicht \
                 vor anderen schützen",
                "ein anderes Programm hat den Namen \\\\.\\pipe\\deinklang-S-1-5-21-1 belegt, den \
                 der Dienst braucht, also kann der Dienst nicht starten",
                "/run/user/1000/deinklang/service.sock: Permission denied",
                "Resource temporarily unavailable",
            ]
        );
        // Only a service that is older is one to end and replace.
        let replaceable: Vec<bool> = all.iter().map(replaceable).collect();
        assert_eq!(replaceable.iter().filter(|&&is| is).count(), 1);
        assert!(replaceable[4]);
    }

    #[test]
    fn what_is_wrong_with_a_microphone_processed_in_place_is_said_in_whole_sentences() {
        let microphone = InputDevice {
            id: "{0.0.1}".into(),
            name: "Mikrofon (Scarlett 2i2 USB)".into(),
        };
        let said = |language, microphone| -> Vec<String> {
            let texts = Texts::new(language);
            let all = processor_troubles();
            all.iter()
                .map(|(_, trouble)| processor(texts, trouble, microphone))
                .collect()
        };
        assert_eq!(
            said(Language::En, Some(&microphone)),
            [
                "Another version of Deinklang is on this microphone, so some of what you set \
                 may not work. Run deinklang-apo-setup install to replace it",
                "Deinklang is only partly set up on this microphone, so others may hear you \
                 unprocessed. Run deinklang-apo-setup install: it finishes or undoes \
                 that",
                "Replacing Deinklang did not finish, so others may hear you unprocessed. The \
                 version before is kept: run deinklang-apo-setup install to finish",
                "A newer Deinklang is on this microphone, which your settings do not reach. Use that \
                 one, or run deinklang-apo-setup uninstall to remove it",
                "Another program keeps the record of this microphone's setup open. Close that program, \
                 or restart the computer",
                "A newer Deinklang has set up this microphone. Use that one to change or remove it",
                "The setup folder, or a file in it, is not from Deinklang's setup, so nothing in \
                 it is believed. Run deinklang-apo-setup uninstall: it says what is in the way",
                "Deinklang cannot read how this microphone was set up. Run \
                 deinklang-apo-setup uninstall: it takes everything back or says what is in \
                 the way",
                "Windows' sound is not running. Run deinklang-apo-setup start-audio, or restart the \
                 computer",
                "The audio enhancements of this microphone are off, so others hear you \
                 unprocessed. Switch them on in Windows' sound settings (in a list: the \
                 device's default effects). If they go off again, run \
                 deinklang-apo-setup install",
                "Windows does not run Deinklang on this microphone, so others hear you \
                 unprocessed. Run deinklang-apo-setup install: it tests and repairs that",
                "The microphone runs at 384\u{a0}kHz, which Deinklang cannot process; choose \
                 48\u{a0}kHz in Windows' sound settings",
                "The processing has failed for one of your programs; it sends your voice \
                 unprocessed until you restart it",
                "Windows does not let desktop apps use the microphone; you can allow it in \
                 Windows' privacy settings",
                "Another program uses the microphone exclusively, which bypasses Deinklang. \
                 Switch off exclusive mode in that program",
                "Not connected or switched off: Mikrofon (Scarlett 2i2 USB)",
                "Another user of this computer is active; their settings apply to the \
                 microphone",
                "Your settings do not reach the effect: The process cannot access the file \
                 because it is being used by another process. (os error 32)",
                "There is a problem with the microphone: Element not found. (0x80070490)",
                "There is a problem with the microphone. deinklang-apo-setup status may say \
                 more",
            ]
        );
        // One without a name is still the microphone, also if the system
        // gives an empty one.
        let blank = InputDevice {
            id: "{0.0.1}".into(),
            name: " ".into(),
        };
        let gone = ProcessorTrouble::MicrophoneGone;
        let nameless = |language| processor(Texts::new(language), &gone, None);
        assert_eq!(said(Language::En, Some(&blank)), said(Language::En, None));
        assert_eq!(
            nameless(Language::En),
            "Not connected or switched off: Microphone"
        );
        assert_eq!(
            nameless(Language::De),
            "Nicht angeschlossen oder ausgeschaltet: Mikrofon"
        );
        for language in Language::ALL {
            let texts = Texts::proof(language);
            for (_, trouble) in processor_troubles() {
                let words = processor(texts, &trouble, Some(&microphone));
                let theirs = words_of_the_system(&trouble.into()).map(str::to_owned);
                let mut names = vec![NAME.to_owned(), SETUP.to_owned(), microphone.name.clone()];
                names.extend(theirs);
                assert_eq!(proof::stray_besides(&words, &names), None, "{words}");
            }
        }
    }

    #[test]
    fn no_banner_of_a_window_with_a_setup_names_a_command() {
        let microphone = InputDevice {
            id: "{0.0.1}".into(),
            name: "Mikrofon (Scarlett 2i2 USB)".into(),
        };
        // The name alone is that of a file. With a word after it, it is a command.
        let command = format!("{SETUP} ");
        for language in Language::ALL {
            let texts = Texts::new(language);
            let here = |trouble: &ProcessorTrouble| {
                let sentence = processor_here(texts, trouble, Some(&microphone));
                assert!(!sentence.contains(&command), "{sentence}");
            };
            processor_troubles()
                .iter()
                .for_each(|(_, trouble)| here(trouble));
            // What the terminal is told does have them.
            let terminal = processor(texts, &ProcessorTrouble::NotRunning, None);
            assert!(terminal.contains(&command), "{terminal}");
        }
    }

    /// Whoever is sent there has nothing else: the window has no button that
    /// helps then.
    #[test]
    fn the_package_has_the_sheet_the_window_sends_people_to_and_it_says_what_helps() {
        let build = include_str!("../../../ci/build-windows.sh");
        assert!(build.contains("cat docs/windows-trial.md"));
        assert!(build.contains(&format!("> \"$out/{SHEET}\"")));
        let sheet = include_str!("../../../docs/windows-trial.md");
        let sheet = sheet.split_whitespace().collect::<Vec<_>>().join(" ");
        let texts = Texts::new(Language::En);
        for (why, helps) in [
            (
                Unread::Damaged,
                [
                    "The record of this microphone is damaged",
                    "move `backup.toml` and `backup.toml.old` out",
                    r".\deinklang-apo-setup uninstall",
                ],
            ),
            (
                Unread::Foreign,
                [
                    "is not from Deinklang's setup",
                    "Look at what is there",
                    "remove it",
                ],
            ),
        ] {
            let said = processor_here(texts, &ProcessorTrouble::Unreadable(why), None);
            assert!(said.contains(helps[0]) && said.contains(SHEET), "{said}");
            let at = sheet.find(helps[0]).expect(helps[0]);
            for helps in helps {
                assert!(sheet[at..].contains(helps), "{helps}");
            }
        }
    }

    #[test]
    fn the_setup_is_called_what_it_is_built_as() {
        let manifest = include_str!("../../deinklang-apo-setup/Cargo.toml");
        // By lines: a checkout on Windows ends them in its own way.
        let name = format!("name = \"{SETUP}\"");
        assert!(manifest.lines().any(|line| line == name));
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
                let trouble = Trouble::Engine(error.clone());
                // Only the program's name and what a system said are not
                // from the tables ...
                let system = words_of_the_system(&trouble).unwrap_or_default();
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
            for reason in outages() {
                let theirs = names_in_outage(&reason);
                let words = outage(texts, &reason);
                let stray = proof::stray_besides(&words, &theirs);
                assert_eq!(stray, None, "{reason:?}: {words}");
                // What is theirs is not taken for ours.
                let noticed = proof::stray(&words).is_some();
                assert_eq!(noticed, !theirs.is_empty(), "{reason:?}: {words}");
            }
        }
    }
}
