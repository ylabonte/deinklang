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

/// `path` without the mark that Windows puts in front of a path it has
/// looked up (`\\?\C:\...`), which no user has ever typed. Where the path
/// is too long to go without, or no drive is named, the mark stays.
fn plain(path: PathBuf) -> PathBuf {
    const LONGEST: usize = 259;
    let unmarked = path
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':') && rest.len() <= LONGEST)
        .map(PathBuf::from);
    unmarked.unwrap_or(path)
}

/// The same file under one name, however it was named: the service says
/// which file it keeps, and a window that was told which one to use
/// compares.
fn settled(path: PathBuf) -> PathBuf {
    let full = std::path::absolute(&path).unwrap_or(path);
    let directory = full.parent().and_then(|parent| parent.canonicalize().ok());
    match (directory, full.file_name()) {
        (Some(directory), Some(name)) => plain(directory.join(name)),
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
    let launcher = NativeLauncher::new(line::starting(this_program, &start));
    let launcher = Box::new(launcher);
    // What the line has to say goes where complaints go.
    let line = line::maker(place, launcher, native::audio, start, logbook::pen());
    app::run(line, config, read, input, wanted)
        .map_err(|detail| texts.say(Message::NoWindow { detail: &detail }))
}

/// Does what the arguments ask for, and says what the program ends with.
/// A failure comes back as what to tell the user about it.
fn run(arguments: Arguments, wanted: Vec<String>) -> Result<ExitCode, Complaint> {
    let told = arguments.config.is_some();
    let path = arguments.config.or_else(Config::path);
    let mut config = match &path {
        Some(path) => Config::load(path).map_err(|error| {
            let texts = language_so_far(&wanted);
            Complaint::new(
                texts,
                Failure::Failed(explain::configuration(texts, &error)),
            )
        })?,
        None => Config::default(),
    };
    // What went wrong with the file was said under the name the user
    // gave it. From here on it goes by one name.
    let path = path.map(settled);
    let texts = Texts::new(config.language.resolve(&wanted));
    let failed = |problem: String| Complaint::new(texts, Failure::Failed(problem));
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
        return Err(Complaint::new(texts, Failure::Misused(mistake)));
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
            let log = &mut logbook::pen();
            native()
                .and_then(|host| cli::service(texts, &host, || native::audio(names), start, log))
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
            Failure::Misused(_) => format!("{complaint}\n\n{}", usage(self.texts)),
            Failure::Failed(_) => complaint,
        }
    }

    /// For a dialog, whose title says who is speaking: what is wrong, and
    /// where there is more to read about it, if there is.
    fn shown(&self, log: Option<&Path>) -> String {
        let problem = self.problem();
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
            run(arguments, wanted)
        }
        Ok(None) => {
            let help = usage(language_so_far(&wanted));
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
        complaint.tell(native::dialog(), &mut std::io::stderr());
        ExitCode::FAILURE
    })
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
        let there = plain(here.join("config.toml"));
        assert_eq!(settled("config.toml".into()), there);
        // Where there is nothing to look up, the name stays as it is.
        let nowhere = directory.join("missing").join("config.toml");
        assert_eq!(settled(nowhere.clone()), nowhere);
        let root = std::path::absolute("/").unwrap();
        assert_eq!(settled("/".into()), root);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_path_is_shown_the_way_users_write_it() {
        let shown = |path: &str| plain(path.into()).display().to_string();
        assert_eq!(shown(r"\\?\C:\Users\Anna\a.toml"), r"C:\Users\Anna\a.toml");
        let long = format!(r"\\?\C:\{}", "x".repeat(300));
        for path in [
            r"C:\a.toml",
            r"\\?\UNC\server\share\a.toml",
            r"\\server\share\a.toml",
            "/home/anna/a.toml",
            &long,
        ] {
            assert_eq!(shown(path), path);
        }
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
        assert_eq!(help, usage(german));
        assert!(help.starts_with("Aufruf: deinklang [BEFEHL]\n"), "{help}");
        let english = usage(Texts::new(Language::En));
        assert!(english.starts_with("Usage: deinklang [COMMAND]\n"));
        // What a terminal gets that says nothing about itself.
        assert!(english.is_ascii());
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

        thread_local!(static SHOWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
        fn show(text: &str) {
            assert!(text.starts_with("this will not do"), "{text}");
            SHOWN.set(SHOWN.get() + 1);
        }
        errors.clear();
        complaint.tell(Some(show), &mut errors);
        assert_eq!((SHOWN.get(), errors.len()), (1, 0));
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
            assert_eq!(proof::stray_besides(&usage(texts), &[ID]), None);
            for mistake in mistakes() {
                let typed = mistake.typed().to_owned();
                let complaint = Complaint::new(texts, Failure::Misused(mistake)).printed();
                let stray = proof::stray_besides(&complaint, &[ID, &typed]);
                assert_eq!(stray, None, "{complaint}");
                // What was typed is all that is excused.
                if !typed.is_empty() {
                    assert!(proof::stray_besides(&complaint, &[ID]).is_some());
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
