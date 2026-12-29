//! Deinklang: makes a microphone sound good in voice chats.

// A program for the desktop, for which Windows opens no console. What a
// command prints appears at the prompt all the same (`native::console`).
#![cfg_attr(not(test), windows_subsystem = "windows")]
// Whatever the program prints is said by the message tables and written
// to an output that is handed around. A `println!` would go past both.
#![deny(clippy::print_stdout, clippy::print_stderr)]

mod app;
mod cli;
mod explain;
mod icon;
mod line;
mod logbook;
mod menu;
mod names;
mod native;
mod panels;
#[cfg(test)]
mod preview;
mod spectrum;
mod theme;
mod widgets;
mod wizard;

use std::ffi::OsString;
use std::io::Write;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use deinklang_engine::identity::{ID, NAME};
use deinklang_service::config;
use deinklang_service::config::Config;
use deinklang_service::host::{Host, Native, NativeLauncher, this_program};
use deinklang_service::paths;
use deinklang_service::proto::Lifetime;
use deinklang_text::{Message, Preference, Texts, locale};

/// What `status` ends with when no service is running, for scripts that
/// ask. A failure ends with 1, like everywhere.
const NO_SERVICE: u8 = 3;

/// Which build this is, if it was built to be passed on: the commit it is
/// made from. The script that builds the package says so.
const BUILD: Option<&str> = option_env!("DEINKLANG_BUILD");

/// The help text, where the microphone is chosen with the setup
/// (`elsewhere`) or here.
fn usage(texts: Texts, elsewhere: bool) -> String {
    let setup = explain::SETUP;
    let (processing, input) = if elsewhere {
        (Message::UsageByEffect { setup }, String::new())
    } else {
        (Message::UsageByService, texts.say(Message::UsageInput))
    };
    texts.say(Message::Usage {
        program: ID,
        processing: &texts.say(processing),
        input: &input,
    })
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
    language_in(Config::path(), wanted)
}

/// The language set in the configuration `file` if that can be read, else
/// what the system says.
fn language_in(file: Option<PathBuf>, wanted: &[String]) -> Texts {
    let setting = file
        .and_then(|path| Config::load(&path).ok())
        .map_or(Preference::System, |config| config.language);
    Texts::new(setting.resolve(wanted))
}

/// The variable that takes the place of what the system says about the
/// languages its user wants: language tags, separated by commas. It is for
/// tests that run the program as it is, on a system that goes by no
/// variable; users have the setting in the window.
const SYSTEM_LANGUAGES: &str = "DEINKLANG_SYSTEM_LANGUAGES";

/// The languages the user wants, the most wanted first: the list that
/// takes the place of the system's answer, or that answer.
fn wanted_languages(in_place: Option<OsString>) -> Vec<String> {
    match in_place.as_ref().and_then(|list| list.to_str()) {
        Some(list) => list.split(',').map(str::to_owned).collect(),
        None => locale::system().languages(),
    }
}

/// The same file under one name, however it was named: the service says
/// which file it keeps, and a window that was told which one to use
/// compares.
fn settled(path: PathBuf) -> PathBuf {
    let full = std::path::absolute(&path).unwrap_or(path);
    let directory = full.parent().and_then(|parent| parent.canonicalize().ok());
    match (directory, full.file_name()) {
        (Some(directory), Some(name)) => native::plain(directory.join(name)),
        _ => full,
    }
}

/// The configuration in `file`, or the one there is without any.
fn configuration(file: Option<&Path>) -> Result<Config, config::Error> {
    file.map_or_else(|| Ok(Config::default()), Config::load)
}

/// What `claim` gives, and what is `read` once that is held. A claim is waited
/// for, and until then the settings are another program's, which saves them
/// when it ends: what was read before would take the place of those.
fn claimed_then_read<C, T>(
    claim: impl FnOnce() -> Result<C, String>,
    read: impl FnOnce() -> Result<T, String>,
) -> Result<(C, T), String> {
    let claim = claim()?;
    Ok((claim, read()?))
}

/// Opens the window, on a line to the service of this user. `start` reads what
/// it is started with, and `texts` are for what goes wrong before.
fn window(
    texts: Texts,
    start: impl FnOnce() -> Result<line::Start, String>,
    input: Option<String>,
) -> Result<(), String> {
    let place = Native::for_this_user().and_then(|host| host.dialer());
    // Before there is a window, so that a second one never shows.
    let claim = || explain::claimed(texts, line::arranged(place, native::claim));
    let (place, start) = claimed_then_read(claim, start)?;
    let texts = start.texts;
    let (config, wanted) = (start.config.clone(), start.wanted.clone());
    // The file the window has read, by the name a service would give it.
    let read = start.path.as_ref().map(|path| path.display().to_string());
    let launcher = NativeLauncher::new(line::starting(this_program, &start));
    let launcher = Box::new(launcher);
    // What the line has to say goes where complaints go.
    let line = line::maker(place, launcher, native::audio, start, logbook::pen());
    app::run(line, config, read, input, wanted)
        .map_err(|detail| texts.say(Message::NoWindow { detail: &detail }))
}

/// What is wrong with choosing a microphone here, where that is done with the
/// setup (`elsewhere`). It would be done without, and the user would talk
/// into the wrong one.
fn check_input(texts: Texts, input: Option<&str>, elsewhere: bool) -> Result<(), String> {
    let setup = explain::SETUP;
    if input.is_some() && elsewhere {
        return Err(texts.say(Message::InputBySetup { setup }));
    }
    Ok(())
}

/// Does what the arguments ask for, and says what the program ends with.
/// A failure comes back as what to tell the user about it.
fn run(arguments: Arguments, wanted: Vec<String>) -> Result<ExitCode, Complaint> {
    let told = arguments.config.is_some();
    let file = arguments.config.or_else(Config::path);
    let file = file.as_deref();
    // For the language, and for a command that needs no claim. Whoever does
    // reads the file again when nobody else can be about to write it.
    let config = configuration(file).map_err(|error| {
        let texts = language_so_far(&wanted);
        Complaint::new(
            texts,
            Failure::Failed(explain::configuration(texts, &error)),
        )
    })?;
    let texts = Texts::new(config.language.resolve(&wanted));
    let read = || configuration(file).map_err(|error| explain::configuration(texts, &error));
    // What is wrong with the file is said under the name the user gave it.
    // For everything else it goes by one name.
    let path = file.map(|file| settled(file.to_owned()));
    let failed = |problem: String| Complaint::new(texts, Failure::Failed(problem));
    let input = arguments.input.as_deref();
    check_input(texts, input, native::SET_UP_ELSEWHERE).map_err(failed)?;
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
    let claim = || explain::claimed(texts, native::claim());
    let command = arguments.command.as_deref();
    if arguments.for_window && command != Some("service") {
        let mistake = Mistake::UnexpectedArgument("--for-window".into());
        return Err(Complaint::new(texts, Failure::Misused(mistake)));
    }
    if command.is_none() {
        // Whatever comes first that is no option is the command, so
        // without a command there is nothing else either. The microphone
        // that was asked for is the service's to switch to.
        let start = || {
            read().map(|config| line::Start {
                texts: Texts::new(config.language.resolve(&wanted)),
                config,
                path,
                told,
                wanted,
            })
        };
        return window(texts, start, arguments.input)
            .map(|()| ExitCode::SUCCESS)
            .map_err(failed);
    }
    let read_with_input = || {
        read().map(|config| Config {
            input: arguments.input.or(config.input),
            ..config
        })
    };

    let outcome = match (command, arguments.positional.as_slice()) {
        (Some("service"), []) => {
            let names = names::in_the_language_of_the_system(&wanted);
            let lifetime = if arguments.for_window {
                Lifetime::WithWindows
            } else {
                Lifetime::Stays
            };
            // What a service has to say goes where its complaints go:
            // nothing reads what it prints.
            let log = &mut logbook::pen();
            native().and_then(|host| {
                let (claim, config) = claimed_then_read(claim, read_with_input)?;
                let start = cli::ServiceStart {
                    config,
                    path,
                    lifetime,
                };
                let audio = || native::audio(names, claim);
                cli::service(texts, &host, audio, start, log)
            })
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
            claimed_then_read(claim, read_with_input).and_then(|(claim, config)| {
                let audio = native::audio(names, claim);
                cli::headless(texts, audio, &config, arguments.seconds, out)
            })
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
            return Err(Complaint::new(texts, Failure::Misused(mistake)));
        }
    };
    outcome.map(|()| ExitCode::SUCCESS).map_err(failed)
}

/// What the program says when it fails.
struct Complaint {
    texts: Texts,
    failure: Failure,
}

impl Complaint {
    fn new(texts: Texts, failure: Failure) -> Self {
        Self { texts, failure }
    }

    /// What is wrong, in one sentence.
    fn problem(&self) -> String {
        match &self.failure {
            Failure::Misused(mistake) => mistake.words(self.texts),
            Failure::Failed(problem) => problem.clone(),
        }
    }

    /// For the error output: who is speaking and what is wrong, and for
    /// arguments that make no sense the help.
    fn printed(&self) -> String {
        let problem = &self.problem();
        let complaint = self.texts.say(Message::Complaint {
            program: ID,
            problem,
        });
        match self.failure {
            Failure::Misused(_) => {
                let help = usage(self.texts, native::SET_UP_ELSEWHERE);
                format!("{complaint}\n\n{help}")
            }
            Failure::Failed(_) => complaint,
        }
    }

    /// For a dialog, whose title says who is speaking: what is wrong, and
    /// where there is more to read about it, if there is. About a program that
    /// is open already the log knows no more.
    fn shown(&self, log: Option<&Path>) -> String {
        let problem = self.problem();
        let open = self.texts.say(Message::AlreadyOpen { name: NAME });
        let log = log.filter(|_| problem != open);
        match log.map(|log| log.display().to_string()) {
            Some(log) => {
                let details = self.texts.say(Message::Details { log: &log });
                format!("{problem}\n\n{details}")
            }
            None => problem,
        }
    }

    /// Tells the user, through `dialog` if nobody can read `errors`, and
    /// the logbook in any case.
    fn tell(&self, dialog: Option<native::Dialog>, errors: &mut dyn Write) {
        logbook::note(&self.printed());
        match dialog {
            Some(show) => show(&self.shown(logbook::file())),
            // If nobody reads it there is nothing to do about that.
            None => drop(writeln!(errors, "{}", self.printed())),
        }
    }
}

/// Runs the window. If that crashes, `tell` has the word, once: not where
/// the crash is, amid whatever broke, but when everything the window had
/// is let go of. Then the crash goes on, and ends the program the way it
/// would have. So does one in `tell`.
fn minding_crashes<T>(window: impl FnOnce() -> T, tell: impl FnOnce()) -> T {
    // Nothing that a crash can have left half done is looked at again.
    panic::catch_unwind(AssertUnwindSafe(window)).unwrap_or_else(|crash| {
        tell();
        panic::resume_unwind(crash)
    })
}

/// Tells the user that the window has crashed, through `dialog` if nobody
/// can read the error output. There, or in the logbook, it says already
/// what happened and where.
fn tell_of_a_crash(texts: Texts, dialog: Option<native::Dialog>) {
    if let Some(show) = dialog {
        let crash = Failure::Failed(texts.say(Message::Crashed));
        show(&Complaint::new(texts, crash).shown(logbook::file()));
    }
}

/// The name of the logbook a run with these arguments keeps where the
/// error output of such a program is not read. A command has a prompt.
fn logbook_of(arguments: &Arguments) -> Option<&'static str> {
    match arguments.command.as_deref() {
        None => Some("window"),
        Some("service") => Some("service"),
        Some(_) => None,
    }
}

/// What a report about a problem has to say about the program.
fn facts() -> String {
    format!(
        "{NAME} {}, build {}, process {}, on {}",
        env!("CARGO_PKG_VERSION"),
        BUILD.unwrap_or("unknown"),
        std::process::id(),
        native::version()
    )
}

fn main() -> ExitCode {
    let wanted = wanted_languages(std::env::var_os(SYSTEM_LANGUAGES));
    let parsed = parse(std::env::args_os());
    // A window has nothing to print. Left at the prompt it was started at,
    // it would end with it.
    let opens_a_window = matches!(&parsed, Ok(Some(arguments)) if arguments.command.is_none());
    if !opens_a_window {
        native::console();
    }
    let outcome = match parsed {
        Ok(Some(arguments)) => {
            if let Some(name) = logbook_of(&arguments) {
                logbook::keep(paths::state_dir(), name, &facts());
            }
            if opens_a_window {
                // The language is looked up again: it may have been set in
                // the window.
                let file = arguments.config.clone().or_else(Config::path);
                let system = wanted.clone();
                minding_crashes(
                    || run(arguments, wanted),
                    || tell_of_a_crash(language_in(file, &system), native::dialog()),
                )
            } else {
                run(arguments, wanted)
            }
        }
        Ok(None) => {
            let help = usage(language_so_far(&wanted), native::SET_UP_ELSEWHERE);
            // If nobody reads the help there is nothing to do about it.
            let _ = std::io::stdout().write_all(help.as_bytes());
            Ok(ExitCode::SUCCESS)
        }
        Err(mistake) => {
            let texts = language_so_far(&wanted);
            Err(Complaint::new(texts, Failure::Misused(mistake)))
        }
    };
    outcome.unwrap_or_else(|complaint| {
        // Whoever tried to open a window at a prompt is looking at it.
        native::console();
        complaint.tell(native::dialog(), &mut std::io::stderr());
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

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
    fn a_microphone_is_not_chosen_in_vain_where_the_setup_does_that() {
        for language in Language::ALL {
            let texts = Texts::new(language);
            assert_eq!(check_input(texts, Some("usb"), false), Ok(()));
            assert_eq!(check_input(texts, None, true), Ok(()));
            let refused = check_input(texts, Some("usb"), true).unwrap_err();
            assert!(refused.contains("--input") && refused.contains(explain::SETUP));
            // So the help does not offer it there, nor speak of a service.
            for elsewhere in [false, true] {
                let help = usage(texts, elsewhere);
                assert_eq!(help.contains("--input"), !elsewhere, "{help}");
                assert_eq!(help.contains(explain::SETUP), elsewhere, "{help}");
            }
        }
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
        let there = native::plain(here.join("config.toml"));
        assert_eq!(settled("config.toml".into()), there);
        // Where there is nothing to look up, the name stays as it is.
        let nowhere = directory.join("missing").join("config.toml");
        assert_eq!(settled(nowhere.clone()), nowhere);
        let root = std::path::absolute("/").unwrap();
        assert_eq!(settled("/".into()), root);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn whoever_waited_for_the_claim_works_with_the_settings_of_the_one_before() {
        let directory = std::env::temp_dir().join(format!("{ID}-claim-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join("config.toml");
        let read = || configuration(Some(&file)).map_err(|error| error.path.display().to_string());
        // The one before saves as it ends, and only then is the claim free.
        let ends = || {
            std::fs::write(&file, "input = \"theirs\"").unwrap();
            Ok("claim")
        };
        let (claim, config) = claimed_then_read(ends, read).unwrap();
        assert_eq!((claim, config.input.as_deref()), ("claim", Some("theirs")));
        // Without the claim nothing is read, and a broken file ends it there.
        let refused = claimed_then_read(
            || Err::<(), _>("taken".to_owned()),
            || -> Result<(), _> { panic!("the file is another's") },
        );
        assert_eq!(refused, Err("taken".to_owned()));
        std::fs::write(&file, "input = 3").unwrap();
        let broken = claimed_then_read(|| Ok(()), read).unwrap_err();
        assert_eq!(broken, file.display().to_string());
        // Without a file there are the defaults.
        assert_eq!(configuration(None).unwrap().input, None);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn what_stands_in_place_of_the_system_is_asked_instead_of_it() {
        assert_eq!(wanted_languages(Some("fr,de-AT".into())), ["fr", "de-AT"]);
        assert_eq!(wanted_languages(Some("".into())), [""]);
        assert_eq!(wanted_languages(None), locale::system().languages());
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
        let printed = |failure| Complaint::new(german, failure).printed();
        assert_eq!(printed(failed), "deinklang: in.wav: zu kurz");
        let misused = Failure::Misused(Mistake::UnknownCommand("tanzen".into()));
        let complaint = printed(misused);
        let (first, help) = complaint.split_once("\n\n").unwrap();
        assert_eq!(first, "deinklang: unbekannter Befehl tanzen");
        assert_eq!(help, usage(german, native::SET_UP_ELSEWHERE));
        assert!(help.starts_with("Aufruf: deinklang [BEFEHL]\n"), "{help}");
        let english = usage(Texts::new(Language::En), false);
        assert!(english.starts_with("Usage: deinklang [COMMAND]\n"));
        // What a terminal gets that says nothing about itself.
        assert!(english.is_ascii());
        // A service can end without being told to, if that is set.
        for help in [help, &english] {
            assert!(help.contains("on_close = \"quit\""), "{help}");
        }
    }

    #[test]
    fn a_dialog_says_what_is_wrong_and_where_there_is_more_to_read() {
        let german = Texts::new(Language::De);
        let failed = Complaint::new(german, Failure::Failed("so nicht".into()));
        assert_eq!(failed.shown(None), "so nicht");
        assert_eq!(
            failed.shown(Some(Path::new("/logs/window.log"))),
            "so nicht\n\nEinzelheiten: /logs/window.log"
        );
        // The help is made for a terminal, and would be a wall of text.
        let misused = Failure::Misused(Mistake::UnknownCommand("tanzen".into()));
        let misused = Complaint::new(german, misused);
        assert_eq!(misused.shown(None), "unbekannter Befehl tanzen");
    }

    #[test]
    fn a_failure_is_shown_where_the_user_can_see_it() {
        let complaint = Complaint::new(
            Texts::new(Language::En),
            Failure::Failed("this will not do".into()),
        );
        let mut errors = Vec::new();
        complaint.tell(None, &mut errors);
        assert_eq!(errors, b"deinklang: this will not do\n");

        thread_local!(static SHOWN: Cell<usize> = const { Cell::new(0) });
        fn show(text: &str) {
            assert_eq!(text, "this will not do");
            SHOWN.set(SHOWN.get() + 1);
        }
        errors.clear();
        complaint.tell(Some(show), &mut errors);
        assert_eq!((SHOWN.get(), errors.len()), (1, 0));
    }

    #[test]
    fn a_crash_of_the_window_is_told_once_and_ends_the_program_all_the_same() {
        let told = Cell::new(0);
        let count = || told.set(told.get() + 1);
        assert_eq!(minding_crashes(|| "closed", count), "closed");
        assert_eq!(told.get(), 0);

        // On the way to the word about it everything of the window has gone.
        struct Held<'a>(&'a Cell<bool>);
        impl Drop for Held<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let gone = Cell::new(false);
        let held = Held(&gone);
        let window = || {
            let _held = held;
            panic!("this crash is part of a test");
        };
        let tell = || {
            assert!(gone.get());
            count();
        };
        let ending = panic::catch_unwind(AssertUnwindSafe(|| minding_crashes(window, tell)));
        let crash = ending.unwrap_err();
        assert_eq!(
            crash.downcast_ref(),
            Some(&"this crash is part of a test"),
            "it goes on as it was"
        );
        assert_eq!(told.get(), 1);

        // A crash in the telling is the end too, and is not told in turn.
        let window = || panic!("this crash is part of a test");
        let tell = || {
            count();
            panic!("and so is this one");
        };
        let ending = panic::catch_unwind(AssertUnwindSafe(|| minding_crashes(window, tell)));
        let crash = ending.unwrap_err();
        assert_eq!(crash.downcast_ref(), Some(&"and so is this one"));
        assert_eq!(told.get(), 2);
    }

    #[test]
    fn a_crash_is_shown_in_a_dialog_only_where_nobody_reads_the_error_output() {
        thread_local!(static SHOWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });
        fn show(text: &str) {
            SHOWN.with_borrow_mut(|shown| shown.push(text.to_owned()));
        }
        for language in Language::ALL {
            let texts = Texts::proof(language);
            tell_of_a_crash(texts, None);
            assert_eq!(SHOWN.take(), <[String; 0]>::default());
            tell_of_a_crash(texts, Some(show));
            let crashed = texts.say(Message::Crashed);
            assert_eq!(proof::stray(&crashed), None, "{crashed}");
            assert_eq!(SHOWN.take(), [crashed]);
        }
        // With a logbook it names that, like every other failure.
        let crash = Failure::Failed(Texts::new(Language::En).say(Message::Crashed));
        let crash = Complaint::new(Texts::new(Language::En), crash);
        let shown = crash.shown(Some(Path::new("window.log")));
        assert!(shown.ends_with("\n\nDetails: window.log"), "{shown}");
    }

    #[test]
    fn a_crash_is_told_in_the_language_that_was_set_in_the_window() {
        let directory = std::env::temp_dir().join(format!("{ID}-crash-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join("config.toml");
        let english = ["en-GB".to_owned()];
        let in_file = || language_in(Some(file.clone()), &english).language();
        // Without a file, or with one that is broken, the system decides.
        assert_eq!(in_file(), Language::En);
        std::fs::write(&file, "language = \"de\"").unwrap();
        assert_eq!(in_file(), Language::De);
        std::fs::write(&file, "language = 3").unwrap();
        assert_eq!(in_file(), Language::En);
        assert_eq!(language_in(None, &english).language(), Language::En);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_window_and_the_service_keep_a_logbook_and_the_commands_do_not() {
        let of = |line| logbook_of(&parse(arguments(line)).ok().flatten().unwrap());
        assert_eq!(of("--config here.toml"), Some("window"));
        assert_eq!(of("service --for-window"), Some("service"));
        for command in ["status", "quit", "devices", "headless", "process a b"] {
            assert_eq!(of(command), None, "{command}");
        }
        let facts = facts();
        assert!(facts.starts_with(concat!("Deinklang ", env!("CARGO_PKG_VERSION"), ", build ")));
        assert!(facts.ends_with(&native::version()), "{facts}");
    }

    #[test]
    fn everything_said_about_the_arguments_comes_from_the_message_tables() {
        for language in Language::ALL {
            let texts = Texts::proof(language);
            // The name of the program is what is typed to start it.
            for elsewhere in [false, true] {
                let help = usage(texts, elsewhere);
                assert_eq!(proof::stray_besides(&help, &[ID, explain::SETUP]), None);
            }
            for mistake in mistakes() {
                let typed = mistake.typed().to_owned();
                let complaint = Complaint::new(texts, Failure::Misused(mistake)).printed();
                // On Windows the help that follows names the setup as well.
                let names = [ID, explain::SETUP];
                let stray = proof::stray_besides(&complaint, &[ID, explain::SETUP, &typed]);
                assert_eq!(stray, None, "{complaint}");
                // What was typed is all that is excused.
                if !typed.is_empty() {
                    assert!(proof::stray_besides(&complaint, &names).is_some());
                }
            }
            let failed = Complaint::new(texts, Failure::Failed(String::new()));
            let shown = failed.shown(Some(Path::new("window.log")));
            assert_eq!(proof::stray_besides(&shown, &["window.log"]), None);
            // A problem that was put into words anywhere else stands out.
            let elsewhere = Failure::Failed("in.wav is too short".into());
            let complaint = Complaint::new(texts, elsewhere).printed();
            let stray = proof::stray_besides(&complaint, &[ID]);
            assert_eq!(stray.as_deref(), Some("in"), "{complaint}");
        }
    }
}
