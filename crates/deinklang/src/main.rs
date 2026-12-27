//! Deinklang: makes a microphone sound good in voice chats.

// Whatever the program prints is said by the message tables and written
// to an output that is handed around. A `println!` would go past both.
#![deny(clippy::print_stdout, clippy::print_stderr)]

mod app;
mod cli;
mod explain;
mod line;
mod names;
mod panels;
#[cfg(test)]
mod preview;
mod spectrum;
mod theme;
mod widgets;
mod wizard;

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use deinklang_engine::identity::ID;
use deinklang_service::audio::System;
use deinklang_service::config;
use deinklang_service::config::Config;
use deinklang_service::host::{Host, Native, NativeLauncher, this_program};
use deinklang_service::proto::Lifetime;
use deinklang_text::{Message, Preference, Texts, locale};

/// What `status` ends with when no service is running, for scripts that
/// ask. A failure ends with 1, like everywhere.
const NO_SERVICE: u8 = 3;

/// The help text.
fn usage(texts: Texts) -> String {
    texts.say(Message::Usage { program: ID })
}

struct Arguments {
    command: Option<String>,
    /// File names, which need not be valid Unicode.
    positional: Vec<OsString>,
    input: Option<String>,
    config: Option<PathBuf>,
    seconds: Option<u64>,
    /// The service is a window's own and ends with its last window.
    for_window: bool,
}

/// What is wrong with the arguments.
#[derive(Debug, PartialEq, Eq)]
enum Mistake {
    /// The option has to be followed by a value.
    NeedsValue(&'static str),
    /// The value of the option has to be a whole number.
    NeedsWholeNumber(&'static str),
    UnknownOption(String),
    UnknownCommand(String),
    /// `process` was not given exactly its two files.
    ProcessNeedsTwoFiles,
    /// A command that takes nothing more was given this.
    UnexpectedArgument(String),
}

impl Mistake {
    fn words(&self, texts: Texts) -> String {
        texts.say(match self {
            Self::NeedsValue(option) => Message::NeedsValue { option },
            Self::NeedsWholeNumber(option) => Message::NeedsWholeNumber { option },
            Self::UnknownOption(option) => Message::UnknownOption { option },
            Self::UnknownCommand(command) => Message::UnknownCommand { command },
            Self::ProcessNeedsTwoFiles => Message::ProcessNeedsTwoFiles,
            Self::UnexpectedArgument(argument) => Message::UnexpectedArgument { argument },
        })
    }

    /// What of the mistake the user typed, or would have had to type:
    /// the same in every language.
    #[cfg(test)]
    fn typed(&self) -> &str {
        match self {
            Self::NeedsValue(option) | Self::NeedsWholeNumber(option) => option,
            Self::UnknownOption(typed)
            | Self::UnknownCommand(typed)
            | Self::UnexpectedArgument(typed) => typed,
            Self::ProcessNeedsTwoFiles => "",
        }
    }
}

/// Why the program did not do what it was asked to.
enum Failure {
    /// The arguments make no sense: the help follows.
    Misused(Mistake),
    /// In the user's words already.
    Failed(String),
}

fn parse(args: impl Iterator<Item = OsString>) -> Result<Option<Arguments>, Mistake> {
    let mut parsed = Arguments {
        command: None,
        positional: Vec::new(),
        input: None,
        config: None,
        seconds: None,
        for_window: false,
    };
    let mut args = args.skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name| args.next().ok_or(Mistake::NeedsValue(name));
        let text = arg.to_string_lossy().into_owned();
        match text.as_str() {
            "-h" | "--help" => return Ok(None),
            "--input" => {
                parsed.input = Some(value("--input")?.to_string_lossy().into_owned());
            }
            "--config" => parsed.config = Some(value("--config")?.into()),
            "--for-window" => parsed.for_window = true,
            "--seconds" => {
                parsed.seconds = Some(
                    value("--seconds")?
                        .to_str()
                        .and_then(|seconds| seconds.parse().ok())
                        .ok_or(Mistake::NeedsWholeNumber("--seconds"))?,
                );
            }
            option if option.starts_with('-') => return Err(Mistake::UnknownOption(text)),
            _ if parsed.command.is_none() => parsed.command = Some(text),
            _ => parsed.positional.push(arg),
        }
    }
    Ok(Some(parsed))
}

/// The language to speak before a configuration has been read, or when
/// there is none to read: the one set in the configuration at its usual
/// place if that can be read, else what the system says.
fn language_so_far(wanted: &[String]) -> Texts {
    let setting = Config::path()
        .and_then(|path| Config::load(&path).ok())
        .map_or(Preference::System, |config| config.language);
    Texts::new(setting.resolve(wanted))
}

/// The same file under one name, however it was named: the service says
/// which file it keeps, and a window that was told which one to use
/// compares.
fn settled(path: PathBuf) -> PathBuf {
    let full = std::path::absolute(&path).unwrap_or(path);
    let directory = full.parent().and_then(|parent| parent.canonicalize().ok());
    match (directory, full.file_name()) {
        (Some(directory), Some(name)) => directory.join(name),
        _ => full,
    }
}

/// Opens the window, on a line to the service of this user.
fn window(start: line::Start, input: Option<String>) -> Result<(), String> {
    let texts = start.texts;
    let (config, wanted) = (start.config.clone(), start.wanted.clone());
    let place = Native::for_this_user().and_then(|host| host.dialer());
    // The file the window has read, by the name a service would give it.
    let read = start.path.as_ref().map(|path| path.display().to_string());
    let told = start.path.clone().filter(|_| start.told);
    let launcher = NativeLauncher::new(line::starting(this_program, told));
    let launcher = Box::new(launcher);
    // What the line has to say goes where complaints go.
    let line = line::maker(place, launcher, System::new, start, std::io::stderr());
    app::run(line, config, read, input, wanted)
        .map_err(|detail| texts.say(Message::NoWindow { detail: &detail }))
}

/// Does what the arguments ask for, and says what the program ends with.
/// A failure comes back as what to tell the user about it.
fn run(arguments: Arguments, wanted: Vec<String>) -> Result<ExitCode, String> {
    let told = arguments.config.is_some();
    let path = arguments.config.or_else(Config::path);
    let mut config = match &path {
        Some(path) => Config::load(path).map_err(|error| {
            let texts = language_so_far(&wanted);
            complaint(
                texts,
                &Failure::Failed(explain::configuration(texts, &error)),
            )
        })?,
        None => Config::default(),
    };
    // What went wrong with the file was said under the name the user
    // gave it. From here on it goes by one name.
    let path = path.map(settled);
    let texts = Texts::new(config.language.resolve(&wanted));
    let failed = |problem: String| complaint(texts, &Failure::Failed(problem));
    if let Some(input) = &arguments.input {
        // Nothing that could not name a microphone gets as far as the
        // audio system.
        config::usable_input(input).map_err(|fault| {
            let path = PathBuf::from("--input");
            failed(explain::configuration(
                texts,
                &config::Error { path, fault },
            ))
        })?;
    }
    let out = &mut std::io::stdout();
    let native = || Native::for_this_user().map_err(|fault| explain::place(texts, &fault));
    let command = arguments.command.as_deref();
    if arguments.for_window && command != Some("service") {
        let mistake = Mistake::UnexpectedArgument("--for-window".into());
        return Err(complaint(texts, &Failure::Misused(mistake)));
    }
    if command.is_none() {
        // Whatever comes first that is no option is the command, so
        // without a command there is nothing else either. The microphone
        // that was asked for is the service's to switch to.
        let start = line::Start {
            texts,
            config,
            path,
            told,
            wanted,
        };
        return window(start, arguments.input)
            .map(|()| ExitCode::SUCCESS)
            .map_err(failed);
    }
    if arguments.input.is_some() {
        config.input = arguments.input;
    }

    let outcome = match (command, arguments.positional.as_slice()) {
        (Some("service"), []) => {
            let names = names::in_the_language_of_the_system(&wanted);
            let start = cli::ServiceStart {
                microphone: names.microphone.clone(),
                config,
                path,
                lifetime: if arguments.for_window {
                    Lifetime::WithWindows
                } else {
                    Lifetime::Stays
                },
            };
            // What a service has to say goes where its complaints go:
            // nothing reads what it prints.
            let log = &mut std::io::stderr();
            native().and_then(|host| cli::service(texts, &host, || System::new(names), start, log))
        }
        (Some("status"), []) => {
            let running = native().and_then(|host| cli::status(texts, &host, out));
            return match running {
                Ok(true) => Ok(ExitCode::SUCCESS),
                Ok(false) => Ok(ExitCode::from(NO_SERVICE)),
                Err(problem) => Err(failed(problem)),
            };
        }
        (Some("quit"), []) => native().and_then(|host| cli::quit(texts, &host, out)),
        (Some("devices"), []) => cli::devices(texts, out),
        (Some("headless"), []) => {
            let names = names::in_the_language_of_the_system(&wanted);
            cli::headless(texts, names, &config, arguments.seconds, out)
        }
        (Some("process"), [input, output]) => {
            cli::process(texts, &config, input.as_ref(), output.as_ref())
        }
        (command, others) => {
            let command = command.unwrap_or_default();
            let mistake = match (command, others) {
                ("process", _) => Mistake::ProcessNeedsTwoFiles,
                ("devices" | "headless" | "service" | "status" | "quit", [argument, ..]) => {
                    Mistake::UnexpectedArgument(argument.to_string_lossy().into_owned())
                }
                _ => Mistake::UnknownCommand(command.to_owned()),
            };
            return Err(complaint(texts, &Failure::Misused(mistake)));
        }
    };
    outcome.map(|()| ExitCode::SUCCESS).map_err(failed)
}

/// What the program says when it fails: who is speaking and what is
/// wrong, and for arguments that make no sense the help.
fn complaint(texts: Texts, failure: &Failure) -> String {
    let complaint = |problem: &str| {
        texts.say(Message::Complaint {
            program: ID,
            problem,
        })
    };
    match failure {
        Failure::Misused(mistake) => {
            format!("{}\n\n{}", complaint(&mistake.words(texts)), usage(texts))
        }
        Failure::Failed(problem) => complaint(problem),
    }
}

fn main() -> ExitCode {
    let wanted = locale::system().languages();
    let outcome = match parse(std::env::args_os()) {
        Ok(Some(arguments)) => run(arguments, wanted.clone()),
        Ok(None) => {
            let help = usage(language_so_far(&wanted));
            // If nobody reads the help there is nothing to do about it.
            let _ = std::io::stdout().write_all(help.as_bytes());
            Ok(ExitCode::SUCCESS)
        }
        Err(mistake) => Err(complaint(
            language_so_far(&wanted),
            &Failure::Misused(mistake),
        )),
    };
    match outcome {
        Ok(code) => code,
        Err(complaint) => {
            // Nor about a complaint that nobody reads.
            let _ = writeln!(std::io::stderr(), "{complaint}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use deinklang_text::{Language, proof};

    use super::*;

    fn arguments(line: &str) -> impl Iterator<Item = OsString> {
        std::iter::once("deinklang")
            .chain(line.split_whitespace())
            .map(OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// One of every mistake there is.
    fn mistakes() -> Vec<Mistake> {
        // Without an arm for it a new mistake does not build here: it has
        // to be added to the list below.
        let listed = |mistake: &Mistake| match mistake {
            Mistake::NeedsValue(_)
            | Mistake::NeedsWholeNumber(_)
            | Mistake::UnknownOption(_)
            | Mistake::UnknownCommand(_)
            | Mistake::ProcessNeedsTwoFiles
            | Mistake::UnexpectedArgument(_) => (),
        };
        let mistakes = vec![
            Mistake::NeedsValue("--input"),
            Mistake::NeedsWholeNumber("--seconds"),
            Mistake::UnknownOption("--loud".into()),
            Mistake::UnknownCommand("dance".into()),
            Mistake::ProcessNeedsTwoFiles,
            Mistake::UnexpectedArgument("all".into()),
        ];
        mistakes.iter().for_each(listed);
        mistakes
    }

    #[test]
    fn arguments_are_told_apart_without_a_word_being_said() {
        let mistake = |line: &str| parse(arguments(line)).err();
        assert_eq!(
            mistake("--loud"),
            Some(Mistake::UnknownOption("--loud".into()))
        );
        assert_eq!(
            mistake("devices --config"),
            Some(Mistake::NeedsValue("--config"))
        );
        assert_eq!(mistake("--input"), Some(Mistake::NeedsValue("--input")));
        assert_eq!(
            mistake("headless --seconds soon"),
            Some(Mistake::NeedsWholeNumber("--seconds"))
        );
        assert_eq!(mistake("headless --seconds 3"), None);
        assert!(parse(arguments("process a.wav --help")).is_ok_and(|parsed| parsed.is_none()));

        let parsed = parse(arguments("--input usb process a.wav b.wav --seconds 3"));
        let parsed = parsed.ok().flatten().unwrap();
        assert_eq!(parsed.command.as_deref(), Some("process"));
        assert_eq!(parsed.positional, ["a.wav", "b.wav"]);
        assert_eq!(parsed.input.as_deref(), Some("usb"));
        assert_eq!(parsed.seconds, Some(3));
        assert_eq!(parsed.config, None);
        assert!(!parsed.for_window);
        let parsed = parse(arguments("service --for-window")).ok().flatten();
        assert!(parsed.is_some_and(|parsed| parsed.for_window));
    }

    #[test]
    fn a_configuration_file_goes_by_one_name_however_it_is_named() {
        let directory = std::env::temp_dir().join(format!("{ID}-main-{}", std::process::id()));
        std::fs::create_dir_all(directory.join("inner")).unwrap();
        let direct = settled(directory.join("config.toml"));
        // The file need not be there, and the way to it may wander.
        let wandering = directory.join("inner").join("..").join("config.toml");
        assert_eq!(settled(wandering), direct);
        assert!(direct.is_absolute() && direct.ends_with("config.toml"));
        // A name without a directory is one in the directory at hand.
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(settled("config.toml".into()), here.join("config.toml"));
        // Where there is nothing to look up, the name stays as it is.
        let nowhere = directory.join("missing").join("config.toml");
        assert_eq!(settled(nowhere.clone()), nowhere);
        assert_eq!(settled("/".into()), PathBuf::from("/"));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_mistake_is_explained_in_the_language_asked_for() {
        let english = Texts::new(Language::En);
        let german = Texts::new(Language::De);
        let words = |texts| {
            mistakes()
                .iter()
                .map(|m| m.words(texts))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words(english),
            [
                "--input needs a value",
                "--seconds needs a whole number",
                "unknown option --loud",
                "unknown command dance",
                "process needs two files: IN.wav and OUT.wav",
                "unexpected argument all",
            ]
        );
        assert_eq!(
            words(german),
            [
                "--input braucht einen Wert",
                "--seconds braucht eine ganze Zahl",
                "unbekannte Option --loud",
                "unbekannter Befehl dance",
                "process braucht zwei Dateien: EIN.wav und AUS.wav",
                "unerwartetes Argument all",
            ]
        );
    }

    #[test]
    fn a_complaint_says_who_is_speaking_and_explains_what_makes_no_sense() {
        let german = Texts::new(Language::De);
        let failed = Failure::Failed("in.wav: zu kurz".into());
        assert_eq!(complaint(german, &failed), "deinklang: in.wav: zu kurz");
        let misused = Failure::Misused(Mistake::UnknownCommand("tanzen".into()));
        let complaint = complaint(german, &misused);
        let (first, help) = complaint.split_once("\n\n").unwrap();
        assert_eq!(first, "deinklang: unbekannter Befehl tanzen");
        assert_eq!(help, usage(german));
        assert!(help.starts_with("Aufruf: deinklang [BEFEHL]\n"), "{help}");
        let english = usage(Texts::new(Language::En));
        assert!(english.starts_with("Usage: deinklang [COMMAND]\n"));
        // What a terminal gets that says nothing about itself.
        assert!(english.is_ascii());
    }

    #[test]
    fn everything_said_about_the_arguments_comes_from_the_message_tables() {
        for language in Language::ALL {
            let texts = Texts::proof(language);
            // The name of the program is what is typed to start it.
            assert_eq!(proof::stray_besides(&usage(texts), &[ID]), None);
            for mistake in mistakes() {
                let typed = mistake.typed().to_owned();
                let complaint = complaint(texts, &Failure::Misused(mistake));
                let stray = proof::stray_besides(&complaint, &[ID, &typed]);
                assert_eq!(stray, None, "{complaint}");
                // What was typed is all that is excused.
                if !typed.is_empty() {
                    assert!(proof::stray_besides(&complaint, &[ID]).is_some());
                }
            }
            // A problem that was put into words anywhere else stands out.
            let elsewhere = Failure::Failed("in.wav is too short".into());
            let complaint = complaint(texts, &elsewhere);
            let stray = proof::stray_besides(&complaint, &[ID]);
            assert_eq!(stray.as_deref(), Some("in"), "{complaint}");
        }
    }
}
