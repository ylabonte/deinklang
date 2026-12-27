//! The line of a window to what does the processing: the service of its
//! user, or, where there is no place for one, a service of the window's
//! own in the same process.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use deinklang_engine::Names;
use deinklang_engine::identity::ID;
use deinklang_service::audio::Audio;
use deinklang_service::client::{Notify, Patience, Remote};
use deinklang_service::config::Config;
use deinklang_service::core::Core;
use deinklang_service::host::{Dialer, Fault, Launcher};
use deinklang_service::hub::Hub;
use deinklang_service::link::{Link, Local};
use deinklang_service::proto::{Lifetime, Role};
use deinklang_service::wire::{Hello, PROGRAM, PROTOCOL};
use deinklang_text::{Message, Texts};

use crate::{explain, names};

/// What this program says hello with.
pub fn hello(role: Role) -> Hello {
    Hello {
        protocol: PROTOCOL,
        program: PROGRAM.into(),
        role,
    }
}

/// How `program` is started as a service that goes on for `lifetime` and
/// keeps its configuration in `config`, if the user named a file.
pub fn service_command(program: &Path, lifetime: Lifetime, config: Option<&Path>) -> Command {
    let mut command = Command::new(program);
    command.arg("service");
    if lifetime == Lifetime::WithWindows {
        command.arg("--for-window");
    }
    if let Some(config) = config {
        command.arg("--config").arg(config);
    }
    command
}

/// A line to a service of the window's own, on the audio side that
/// `audio` makes of the names other programs are to list it under.
pub fn local<A: Audio + 'static>(
    audio: impl FnOnce(Names) -> A,
    config: &Config,
    path: Option<PathBuf>,
    wanted: &[String],
) -> Box<dyn Link> {
    let names = names::in_the_language_of_the_system(wanted);
    let microphone = names.microphone.clone();
    let core = Core::new(audio(names), config.clone(), path);
    // Nothing ends it but the window going.
    let hub = Hub::new(core, microphone, None, Lifetime::Stays);
    Box::new(Local::new(hub))
}

/// What a window is started with, as far as its line is concerned.
pub struct Start {
    pub texts: Texts,
    pub config: Config,
    /// Where the configuration is kept, and whether the user said so:
    /// then a service that keeps another file is not the one to use.
    pub path: Option<PathBuf>,
    pub told: bool,
    /// The languages the system says its user wants.
    pub wanted: Vec<String>,
}

/// The line of a window. `place` is how the service of this user is
/// reached, or why it cannot be: then the window does the processing
/// itself, as it would without a service, and says so on `log`.
/// `launcher` starts a service if none is running, and `wake` tells the
/// window that there is something new.
pub fn of_a_window<D: Dialer, A: Audio + 'static>(
    place: Result<D, Fault>,
    launcher: Box<dyn Launcher>,
    audio: impl FnOnce(Names) -> A,
    start: Start,
    wake: Notify,
    log: &mut dyn Write,
) -> Box<dyn Link> {
    match place {
        Ok(dialer) => {
            let file = start.path.filter(|_| start.told);
            let file = file.map(|path| path.display().to_string());
            let window = hello(Role::Window);
            let patience = Patience::default();
            let launcher = Some(launcher);
            Box::new(Remote::new(dialer, launcher, window, file, patience, wake))
        }
        Err(fault) => {
            let texts = start.texts;
            let reason = &explain::place(texts, &fault);
            let problem = &texts.say(Message::WithoutService { reason });
            let complaint = texts.say(Message::Complaint {
                program: ID,
                problem,
            });
            // If nobody reads it there is nothing to do about that.
            let _ = writeln!(log, "{complaint}");
            local(audio, &start.config, start.path, &start.wanted)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::time::{Duration, Instant};

    use deinklang_service::audio::Scripted;
    use deinklang_service::client::nobody;
    use deinklang_service::host::NoPlace;
    use deinklang_service::host::memory::{self, Memory};
    use deinklang_service::link::{Line, Outage};
    use deinklang_service::proto::{AudioState, Event};
    use deinklang_text::{Language, proof};

    use super::*;

    fn start(language: Language, told: bool) -> Start {
        Start {
            texts: Texts::proof(language),
            config: Config::default(),
            path: Some("/somewhere/config.toml".into()),
            told,
            wanted: Vec::new(),
        }
    }

    #[test]
    fn a_service_is_started_the_way_it_is_to_go_on() {
        let arguments = |lifetime, config: Option<&str>| {
            let command = service_command(Path::new("/bin/dk"), lifetime, config.map(Path::new));
            assert_eq!(command.get_program(), "/bin/dk");
            let arguments: Vec<_> = command.get_args().map(OsStr::to_owned).collect();
            arguments.join(OsStr::new(" "))
        };
        assert_eq!(
            arguments(Lifetime::WithWindows, None),
            "service --for-window"
        );
        assert_eq!(arguments(Lifetime::Stays, None), "service");
        assert_eq!(
            arguments(Lifetime::WithWindows, Some("/my/config.toml")),
            "service --for-window --config /my/config.toml"
        );
    }

    #[test]
    fn without_a_place_for_a_service_the_window_does_the_processing_and_says_so() {
        for language in Language::ALL {
            let fault = Fault::NoPlace(NoPlace::NotSet("XDG_RUNTIME_DIR"));
            let audio = Scripted::new(AudioState::Running);
            let side = audio.clone();
            let never = memory::launcher(|_| Err("not needed".into()));
            let mut said = Vec::new();
            let mut link = of_a_window(
                Err::<Memory, _>(fault),
                Box::new(never),
                |_| side,
                start(language, false),
                nobody(),
                &mut said,
            );
            // The line is there at once, and the microphone open.
            assert_eq!(link.line(), Line::Up);
            assert!(matches!(link.next_event(), Some(Event::Welcome(_))));
            assert_eq!(audio.script().starts.len(), 1);
            let said = String::from_utf8(said).unwrap();
            assert_eq!(said.lines().count(), 1, "{said}");
            let stray = proof::stray_besides(&said, &[ID, "XDG_RUNTIME_DIR"]);
            assert_eq!(stray, None, "{said}");
        }
        let fault = Fault::NoPlace(NoPlace::Unsupported);
        let never = memory::launcher(|_| Err("not needed".into()));
        let mut said = Vec::new();
        let texts = Texts::new(Language::En);
        let start = Start {
            texts,
            ..start(Language::En, false)
        };
        let audio = |_| Scripted::new(AudioState::Running);
        let place = Err::<Memory, _>(fault);
        of_a_window(place, Box::new(never), audio, start, nobody(), &mut said);
        assert_eq!(
            String::from_utf8(said).unwrap(),
            "deinklang: the window does the processing itself: the service is not supported \
             on this platform yet\n"
        );
    }

    #[test]
    fn with_a_place_for_a_service_the_window_looks_for_one_and_starts_it() {
        let host = Memory::new();
        let refusing = memory::launcher(|lifetime| {
            assert_eq!(lifetime, Lifetime::WithWindows);
            Err("no such program".into())
        });
        let audio = Scripted::new(AudioState::Running);
        let side = audio.clone();
        let mut said = Vec::new();
        let link = of_a_window(
            Ok(host),
            Box::new(refusing),
            |_| side,
            start(Language::En, true),
            nobody(),
            &mut said,
        );
        let give_up = Instant::now() + Duration::from_secs(30);
        while link.line() == Line::Connecting {
            assert!(Instant::now() < give_up, "the line never made up its mind");
            std::thread::sleep(Duration::from_millis(2));
        }
        let started = Outage::NotStarted(Some("no such program".into()));
        assert_eq!(link.line(), Line::Down(started));
        // The window opened no microphone itself, and had nothing to say.
        assert!(audio.script().starts.is_empty() && said.is_empty());
    }
}
