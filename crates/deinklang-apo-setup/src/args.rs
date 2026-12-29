//! The command line.

use std::path::PathBuf;
use std::time::Instant;

use deinklang_windows::Mode;

use crate::endpoint::is_guid;
use crate::install::LIMIT;
use crate::plan::Slot;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    List,
    Status,
    Install {
        /// Which microphone, as the user put it; none for the one the
        /// effect is on already.
        endpoint: Option<String>,
        allow_unsigned: bool,
        /// None for the one it is in already.
        mode: Option<Mode>,
        slot: Option<Slot>,
        verify: bool,
        /// Install anew even if everything is in place.
        replace: bool,
        /// Also over a newer version.
        downgrade: bool,
        /// A library to install in place of the one the program carries.
        library: Option<PathBuf>,
    },
    Uninstall,
    /// Starts the audio services, for a machine that was left without them.
    StartAudio,
    SelfTest,
    Mode {
        mode: Mode,
        /// A Deinklang configuration file to take the chain's settings from.
        config: Option<PathBuf>,
    },
}

impl Command {
    /// Whether the command changes the machine and so needs administrator
    /// rights.
    pub fn needs_administrator(&self) -> bool {
        matches!(
            self,
            Self::Install { .. } | Self::Uninstall | Self::StartAudio
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub command: Command,
    /// The program started itself anew with administrator rights. Its
    /// window closes when it ends, so it waits for a key first.
    pub relaunched: bool,
    /// The window of Deinklang started the program, with administrator
    /// rights and out of sight ([`crate::helper`]).
    pub for_window: bool,
}

impl Invocation {
    /// When a setup that has `begun` is to try no further slot; never where
    /// the user sees what is going on.
    pub fn deadline(&self, begun: Instant) -> Option<Instant> {
        self.for_window.then(|| begun + LIMIT)
    }
}

/// The flag by which the program tells its elevated self apart.
pub const RELAUNCHED: &str = "--relaunched-as-administrator";

/// The flag by which the window has the program work for it.
pub const FOR_WINDOW: &str = "--for-window";

const LIBRARY: &str = "--library";

/// The arguments for the program's elevated self. That one starts in a
/// directory Windows chooses, so a file named from this one has to be
/// named in full.
pub fn for_elevated_self(arguments: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut passed: Vec<String> = Vec::new();
    for argument in arguments {
        let full = passed
            .last()
            .is_some_and(|before| before == LIBRARY)
            .then(|| std::path::absolute(&argument).ok())
            .flatten()
            .and_then(|path| path.to_str().map(str::to_owned));
        passed.push(full.unwrap_or(argument));
    }
    passed.push(RELAUNCHED.to_owned());
    passed
}

/// Joins arguments into the one string Windows passes to a program, so
/// that the program gets them back as they are. The rules are those by
/// which the C runtime takes the string apart (Learn, "Parsing C
/// command-line arguments"): quotes group, a quote inside is written `\"`,
/// and backslashes only count before a quote, where each is doubled.
pub fn command_line(arguments: &[String]) -> String {
    let mut line = String::new();
    for argument in arguments {
        if !line.is_empty() {
            line.push(' ');
        }
        let plain = !argument.is_empty() && !argument.contains([' ', '\t', '"']);
        if plain {
            line.push_str(argument);
            continue;
        }
        line.push('"');
        let mut backslashes = 0;
        for character in argument.chars() {
            match character {
                '\\' => backslashes += 1,
                '"' => {
                    // The ones just written, once more, and one for the
                    // quote.
                    line.extend(std::iter::repeat_n('\\', backslashes + 1));
                    backslashes = 0;
                }
                _ => backslashes = 0,
            }
            line.push(character);
        }
        // Before the closing quote they count as well.
        line.extend(std::iter::repeat_n('\\', backslashes));
        line.push('"');
    }
    line
}

fn mode(name: &str) -> Result<Mode, String> {
    Mode::from_name(name)
        .ok_or_else(|| format!("unknown mode \"{name}\": use probe, chain or bypass"))
}

/// Reads the arguments after the program's name.
pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Invocation, String> {
    let mut arguments: Vec<String> = arguments.into_iter().collect();
    let mut take = |flag: &str| {
        let before = arguments.len();
        arguments.retain(|argument| argument != flag);
        arguments.len() < before
    };
    let (relaunched, for_window) = (take(RELAUNCHED), take(FOR_WINDOW));
    let command = command(arguments)?;
    if for_window && relaunched {
        // It would wait for a key nobody can press.
        return Err(format!("{FOR_WINDOW} does not go with {RELAUNCHED}"));
    }
    if for_window {
        fit_for_window(&command)?;
    }
    Ok(Invocation {
        command,
        relaunched,
        for_window,
    })
}

/// Holds what the window asks for to what it is to ask for. Nobody sees what
/// such a setup says, so a microphone has to be named beyond doubt; and the
/// library is the one inside this program, not a file somebody names to a
/// program with administrator rights.
fn fit_for_window(command: &Command) -> Result<(), String> {
    let reason = match command {
        Command::Install {
            library: Some(_), ..
        } => "installs no other library",
        Command::Install {
            endpoint: Some(endpoint),
            ..
        } if !is_guid(endpoint) => "needs the GUID of the microphone",
        command if command.needs_administrator() => return Ok(()),
        _ => "is for commands that change the machine",
    };
    Err(format!("{FOR_WINDOW} {reason}"))
}

fn command(arguments: Vec<String>) -> Result<Command, String> {
    let mut rest = arguments.into_iter();
    let Some(name) = rest.next() else {
        return Ok(Command::Help);
    };

    // The value that has to follow an option.
    let value = |option: &str, rest: &mut std::vec::IntoIter<String>| {
        rest.next()
            .filter(|value| !value.starts_with("--"))
            .ok_or_else(|| format!("{option} needs a value"))
    };
    let nothing_more = |rest: &mut std::vec::IntoIter<String>| match rest.next() {
        Some(extra) => Err(format!("`{name}` takes no \"{extra}\"")),
        None => Ok(()),
    };

    Ok(match name.as_str() {
        "help" | "--help" | "-h" | "/?" => Command::Help,
        "list" => {
            nothing_more(&mut rest)?;
            Command::List
        }
        "status" => {
            nothing_more(&mut rest)?;
            Command::Status
        }
        "uninstall" => {
            nothing_more(&mut rest)?;
            Command::Uninstall
        }
        "start-audio" => {
            nothing_more(&mut rest)?;
            Command::StartAudio
        }
        "selftest" => {
            nothing_more(&mut rest)?;
            Command::SelfTest
        }
        "install" => {
            let mut endpoint = None;
            let mut allow_unsigned = false;
            let mut chosen_mode = None;
            let mut slot = None;
            let mut verify = true;
            let mut replace = false;
            let mut downgrade = false;
            let mut library = None;
            while let Some(option) = rest.next() {
                match option.as_str() {
                    "--endpoint" => endpoint = Some(value(&option, &mut rest)?),
                    "--allow-unsigned" => allow_unsigned = true,
                    "--mode" => chosen_mode = Some(mode(&value(&option, &mut rest)?)?),
                    "--slot" => {
                        let name = value(&option, &mut rest)?;
                        slot = Some(Slot::from_name(&name).ok_or_else(|| {
                            format!("unknown slot \"{name}\": use efx, lfx, sfx or mfx")
                        })?);
                    }
                    "--no-verify" => verify = false,
                    "--replace" => replace = true,
                    "--downgrade" => downgrade = true,
                    LIBRARY => library = Some(PathBuf::from(value(&option, &mut rest)?)),
                    other => return Err(format!("`install` takes no \"{other}\"")),
                }
            }
            if !verify && slot.is_none() {
                return Err(
                    "--no-verify needs --slot: without the test there is nothing to choose a \
                     slot by"
                        .to_owned(),
                );
            }
            Command::Install {
                endpoint,
                allow_unsigned,
                mode: chosen_mode,
                slot,
                verify,
                replace,
                downgrade,
                library,
            }
        }
        "mode" => {
            let chosen = mode(&rest.next().ok_or("`mode` needs probe, chain or bypass")?)?;
            let mut config = None;
            while let Some(option) = rest.next() {
                match option.as_str() {
                    "--config" => config = Some(PathBuf::from(value(&option, &mut rest)?)),
                    other => return Err(format!("`mode` takes no \"{other}\"")),
                }
            }
            Command::Mode {
                mode: chosen,
                config,
            }
        }
        other => return Err(format!("unknown command \"{other}\"")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn parsed(line: &str) -> Result<Invocation, String> {
        parse(line.split_whitespace().map(str::to_owned))
    }

    fn command(line: &str) -> Command {
        parsed(line).unwrap().command
    }

    #[test]
    fn arguments_are_joined_so_that_windows_takes_them_apart_the_same() {
        let line = |arguments: &[&str]| {
            command_line(&arguments.iter().map(|&a| a.to_owned()).collect::<Vec<_>>())
        };
        assert_eq!(line(&[]), "");
        assert_eq!(
            line(&["install", "--endpoint", "2", RELAUNCHED]),
            "install --endpoint 2 --relaunched-as-administrator"
        );
        // A name with a space, and one with nothing in it.
        assert_eq!(
            line(&["--endpoint", "USB Audio", ""]),
            r#"--endpoint "USB Audio" """#
        );
        // Backslashes are themselves, except before a quote.
        assert_eq!(line(&[r"C:\dir\file.toml"]), r"C:\dir\file.toml");
        assert_eq!(line(&[r"C:\my dir\"]), r#""C:\my dir\\""#);
        assert_eq!(line(&[r#"say "hi""#]), r#""say \"hi\"""#);
        assert_eq!(line(&[r#"a\"b"#]), r#""a\\\"b""#);
    }

    #[test]
    fn the_elevated_self_finds_the_same_library() {
        let line = "install --library built.dll --endpoint 1";
        let passed = for_elevated_self(line.split(' ').map(str::to_owned));
        let named = Path::new(&passed[2]);
        assert!(named.is_absolute(), "{passed:?}");
        assert!(named.ends_with("built.dll"));
        assert_eq!(passed[3..], ["--endpoint", "1", RELAUNCHED]);
        // Nothing to name is for the elevated self to complain about.
        let passed = for_elevated_self(["install", LIBRARY, ""].map(str::to_owned));
        assert_eq!(passed, ["install", LIBRARY, "", RELAUNCHED]);
    }

    #[test]
    fn the_plain_commands_are_read() {
        assert_eq!(command(""), Command::Help);
        for help in ["help", "--help", "-h", "/?"] {
            assert_eq!(command(help), Command::Help);
        }
        assert_eq!(command("list"), Command::List);
        assert_eq!(command("status"), Command::Status);
        assert_eq!(command("uninstall"), Command::Uninstall);
        assert_eq!(command("selftest"), Command::SelfTest);
        assert_eq!(command("start-audio"), Command::StartAudio);
    }

    #[test]
    fn install_has_careful_defaults() {
        assert_eq!(
            command("install --endpoint 2"),
            Command::Install {
                endpoint: Some("2".to_owned()),
                allow_unsigned: false,
                mode: None,
                slot: None,
                verify: true,
                replace: false,
                downgrade: false,
                library: None,
            }
        );
        // On the microphone the effect is on, if it is on one.
        assert!(matches!(
            command("install"),
            Command::Install { endpoint: None, .. }
        ));
    }

    #[test]
    fn install_takes_its_options_in_any_order() {
        assert_eq!(
            command(
                "install --no-verify --slot sfx --downgrade --mode chain --allow-unsigned \
                 --replace --endpoint {abc}"
            ),
            Command::Install {
                endpoint: Some("{abc}".to_owned()),
                allow_unsigned: true,
                mode: Some(Mode::Chain),
                slot: Some(Slot::Stream),
                verify: false,
                replace: true,
                downgrade: true,
                library: None,
            }
        );
        assert!(matches!(
            command("install --library built.dll --endpoint 1"),
            Command::Install { library: Some(library), .. }
                if library == Path::new("built.dll")
        ));
        // A name with a space arrives as one argument.
        let spaced = parse(["install", "--endpoint", "Scarlett 2i2"].map(str::to_owned));
        assert!(matches!(
            spaced.unwrap().command,
            Command::Install { endpoint: Some(endpoint), .. } if endpoint == "Scarlett 2i2"
        ));
    }

    #[test]
    fn mode_takes_a_mode_and_maybe_a_configuration() {
        assert_eq!(
            command("mode chain"),
            Command::Mode {
                mode: Mode::Chain,
                config: None,
            }
        );
        assert_eq!(
            command("mode bypass --config some/config.toml"),
            Command::Mode {
                mode: Mode::Bypass,
                config: Some(PathBuf::from("some/config.toml")),
            }
        );
    }

    #[test]
    fn what_makes_no_sense_is_refused_with_a_reason() {
        for (line, reason) in [
            ("frobnicate", "unknown command \"frobnicate\""),
            ("list --all", "`list` takes no \"--all\""),
            ("status now", "`status` takes no \"now\""),
            ("uninstall --force", "`uninstall` takes no"),
            ("selftest 1", "`selftest` takes no"),
            ("start-audio now", "`start-audio` takes no"),
            ("install --endpoint 1 --library", "--library needs a value"),
            ("install --endpoint", "--endpoint needs a value"),
            (
                "install --endpoint --allow-unsigned",
                "--endpoint needs a value",
            ),
            ("install --endpoint 1 --mode loud", "unknown mode \"loud\""),
            ("install --endpoint 1 --mode", "--mode needs a value"),
            ("install --endpoint 1 --slot gfx", "unknown slot \"gfx\""),
            (
                "install --endpoint 1 --no-verify",
                "--no-verify needs --slot",
            ),
            (
                "install --endpoint 1 --quickly",
                "`install` takes no \"--quickly\"",
            ),
            ("mode", "`mode` needs"),
            ("mode loud", "unknown mode"),
            ("mode chain --config", "--config needs a value"),
            ("mode chain extra", "`mode` takes no \"extra\""),
        ] {
            let refused = parsed(line).unwrap_err();
            assert!(refused.contains(reason), "{line}: {refused}");
        }
    }

    #[test]
    fn only_changes_to_the_machine_need_an_administrator() {
        assert!(command("install --endpoint 1").needs_administrator());
        assert!(command("uninstall").needs_administrator());
        assert!(command("start-audio").needs_administrator());
        for harmless in ["list", "status", "selftest", "mode probe", "help"] {
            assert!(!command(harmless).needs_administrator(), "{harmless}");
        }
    }

    #[test]
    fn the_elevated_self_is_told_apart_wherever_the_flag_stands() {
        for line in [
            "uninstall --relaunched-as-administrator",
            "--relaunched-as-administrator uninstall",
        ] {
            assert_eq!(
                parsed(line),
                Ok(Invocation {
                    command: Command::Uninstall,
                    relaunched: true,
                    for_window: false,
                })
            );
        }
        assert!(!parsed("uninstall").unwrap().relaunched);
        assert!(parsed(RELAUNCHED).unwrap().relaunched);
    }

    #[test]
    fn the_window_can_ask_for_changes_and_only_for_what_leaves_no_doubt() {
        let guid = "{6b4e9d1c-0001-4a5b-8c7d-112233445566}";
        for line in [
            "uninstall --for-window".to_owned(),
            "start-audio --for-window".to_owned(),
            "install --for-window".to_owned(),
            format!("--for-window install --endpoint {guid} --replace"),
        ] {
            let read = parsed(&line).unwrap();
            assert!(read.for_window && !read.relaunched, "{line}");
            let begun = Instant::now();
            assert_eq!(read.deadline(begun), Some(begun + LIMIT));
        }
        let in_a_terminal = parsed("uninstall").unwrap();
        assert!(!in_a_terminal.for_window);
        assert_eq!(in_a_terminal.deadline(Instant::now()), None);
        for (line, reason) in [
            ("--for-window", "commands that change"),
            ("status --for-window", "commands that change"),
            ("mode chain --for-window", "commands that change"),
            ("install --endpoint 1 --for-window", "needs the GUID"),
            ("install --endpoint Scarlett --for-window", "needs the GUID"),
            ("install --library x.dll --for-window", "no other library"),
            (
                "uninstall --for-window --relaunched-as-administrator",
                "does not go with",
            ),
        ] {
            let refused = parsed(line).unwrap_err();
            assert!(refused.contains(reason), "{line}: {refused}");
        }
    }
}
