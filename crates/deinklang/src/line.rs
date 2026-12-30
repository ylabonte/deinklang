//! The line of a window to what does the processing: the service of its
//! user, or, where there is no place for one, a service of the window's
//! own in the same process.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use deinklang_engine::Names;
use deinklang_engine::identity::ID;
use deinklang_service::audio::Audio;
use deinklang_service::client::{Notify, Order, Patience, Remote};
use deinklang_service::config::Config;
use deinklang_service::core::Core;
use deinklang_service::host::{Dialer, Fault, Launcher, NoPlace};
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

/// What starts the program that `program` names as a service for the
/// window that `start` describes, each time one is needed. It is asked
/// for the name each time, because the file can have been replaced
/// meanwhile.
///
/// If the user told the window which configuration file to use, the
/// service keeps that one, under the name the window knows it by.
/// Otherwise it keeps the one that is ordered each time, which is the
/// file of the service before it, or no file in particular: then the
/// service chooses. The file a window has read without being told to
/// is not passed on: the window takes the service as it finds it.
pub fn starting(
    program: fn() -> PathBuf,
    start: &Start,
) -> impl Fn(&Order) -> Command + Send + 'static {
    let told = start.told_file().map(Path::to_owned);
    move |order| {
        let ordered = order.config_file.as_deref().map(Path::new);
        let config = told.as_deref().or(ordered);
        service_command(&program(), order.lifetime, config)
    }
}

/// A line to a service of the window's own, on the audio side that
/// `audio` makes of the names other programs are to list it under.
pub fn local<A: Audio + 'static>(
    audio: impl FnOnce(Names) -> A,
    config: &Config,
    path: Option<PathBuf>,
    wanted: &[String],
) -> Local<A> {
    let names = names::in_the_language_of_the_system(wanted);
    let core = Core::new(audio(names), config.clone(), path);
    // Nothing ends it but the window going.
    let hub = Hub::new(core, None, Lifetime::Stays);
    Local::new(hub)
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

impl Start {
    /// The configuration file the user told the window to use, if any.
    /// Only that one binds the service: a file the window found by
    /// itself is where it looked first, and no more.
    pub fn told_file(&self) -> Option<&Path> {
        self.path.as_deref().filter(|_| self.told)
    }
}

/// What a window has that does the processing itself.
pub struct Alone<C> {
    /// Why there is no service to do it.
    pub why: Fault,
    /// What makes it the only one of its user that does.
    pub claim: C,
}

/// How a window gets its processing: by the service of this user where
/// `place` says how that is reached, or else alone. For that it needs what
/// `claim` gives, and if that is refused there must be no window: it would
/// write the settings of another.
pub fn arranged<D, C>(
    place: Result<D, Fault>,
    claim: impl FnOnce() -> Result<C, Fault>,
) -> Result<Result<D, Alone<C>>, Fault> {
    match place {
        Ok(dialer) => Ok(Ok(dialer)),
        Err(why) => claim().map(|claim| Err(Alone { why, claim })),
    }
}

/// The line of a window. `place` is how the service of this user is
/// reached, or what the window does the processing itself with, as it would
/// without a service. It says on `log` that it does, unless there is no
/// service on this system at all: then every window does.
/// `launcher` starts a service if none is running, and `wake` tells the
/// window that there is something new, or that sound has begun.
pub fn of_a_window<D: Dialer, C, A: Audio + 'static>(
    place: Result<D, Alone<C>>,
    launcher: Box<dyn Launcher>,
    audio: impl FnOnce(Names, C) -> A,
    start: Start,
    wake: Notify,
    log: &mut dyn Write,
) -> Box<dyn Link> {
    match place {
        Ok(dialer) => {
            let file = start.told_file();
            let file = file.map(|path| path.display().to_string());
            let window = hello(Role::Window);
            let patience = Patience::default();
            let launcher = Some(launcher);
            Box::new(Remote::new(dialer, launcher, window, file, patience, wake))
        }
        Err(Alone { why, claim }) => {
            let texts = start.texts;
            let audio = |names| audio(names, claim);
            let link = local(audio, &start.config, start.path, &start.wanted);
            link.wake_with(wake);
            // How every window works on a system is no news for a log that
            // is read when something is wrong.
            if why != Fault::NoPlace(NoPlace::Unsupported) {
                let reason = &explain::place(texts, &why);
                let problem = &texts.say(Message::WithoutService { reason });
                let complaint = texts.say(Message::Complaint {
                    program: ID,
                    problem,
                });
                // If nobody reads it there is nothing to do about that.
                let _ = writeln!(log, "{complaint}");
            }
            Box::new(link)
        }
    }
}

/// What makes the line of a window once the window is there and can say
/// how it is told that there is something new. The rest is as for
/// [`of_a_window`].
pub fn maker<D: Dialer, C: 'static, A: Audio + 'static>(
    place: Result<D, Alone<C>>,
    launcher: Box<dyn Launcher>,
    audio: impl FnOnce(Names, C) -> A + 'static,
    start: Start,
    mut log: impl Write + 'static,
) -> impl FnOnce(Notify) -> Box<dyn Link> + 'static {
    move |wake| of_a_window(place, launcher, audio, start, wake, &mut log)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::time::{Duration, Instant};

    use deinklang_service::audio::Scripted;
    use deinklang_service::client::nobody;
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

    /// A launcher that stands for a program that is not there.
    fn missing() -> Box<dyn Launcher> {
        Box::new(memory::launcher(|order| {
            // A window's own, on the file the window was told, if any.
            assert_eq!(order.lifetime, Lifetime::WithWindows);
            let told = Some("/somewhere/config.toml");
            assert!(order.config_file.is_none() || order.config_file.as_deref() == told);
            Err("no such program".into())
        }))
    }

    /// The line of a window whose audio side, should it need one of its
    /// own, is `audio`; and what was said while it was made.
    fn line_of(
        place: Result<Memory, Fault>,
        audio: &Scripted,
        start: Start,
    ) -> (Box<dyn Link>, String) {
        let audio = audio.clone();
        let mut said = Vec::new();
        let place = arranged(place, || Ok("claimed")).unwrap();
        let audio = |_, claim| {
            assert_eq!(claim, "claimed");
            audio
        };
        let link = of_a_window(place, missing(), audio, start, nobody(), &mut said);
        (link, String::from_utf8(said).unwrap())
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

        // What a window starts it with: the program as it is called at
        // that moment, and the file the window was told to use, whatever
        // file the service before it kept.
        let told = start(Language::En, true);
        assert_eq!(told.told_file(), Some(Path::new("/somewhere/config.toml")));
        let start_it = starting(|| "/bin/dk".into(), &told);
        let ordered = |lifetime, file: Option<&str>| Order {
            lifetime,
            config_file: file.map(str::to_owned),
        };
        for file in [None, Some("/their/podcast.toml")] {
            let command = start_it(&ordered(Lifetime::Stays, file));
            assert_eq!(command.get_program(), "/bin/dk");
            let arguments: Vec<_> = command.get_args().collect();
            assert_eq!(arguments, ["service", "--config", "/somewhere/config.toml"]);
        }
        // A window that was told none, and has read the usual file: the
        // file of the service before, and the service's own choice if
        // there was none. Not the file the window has read.
        let found = start(Language::En, false);
        assert_eq!(found.told_file(), None);
        let start_it = starting(|| "/bin/dk".into(), &found);
        let command = start_it(&ordered(Lifetime::Stays, Some("/their/podcast.toml")));
        let arguments: Vec<_> = command.get_args().collect();
        assert_eq!(arguments, ["service", "--config", "/their/podcast.toml"]);
        let command = start_it(&ordered(Lifetime::WithWindows, None));
        let arguments: Vec<_> = command.get_args().collect();
        assert_eq!(arguments, ["service", "--for-window"]);
        // Nor is there a file to tell where the window has none.
        let nowhere = Start {
            path: None,
            ..start(Language::En, true)
        };
        assert_eq!(nowhere.told_file(), None);
    }

    #[test]
    fn only_a_window_that_was_told_a_file_insists_on_a_service_that_keeps_it() {
        use crate::cli::testing::Serving;

        // A service that keeps another file than the window has read.
        let theirs = "/their/podcast.toml";
        let host = Memory::new();
        let texts = Texts::new(Language::En);
        let state = AudioState::Running;
        let _service =
            Serving::start_with(&host, texts, Lifetime::Stays, Some(theirs.into()), state);
        let settled = |link: &dyn Link| {
            let give_up = Instant::now() + Duration::from_secs(30);
            while link.line() == Line::Connecting {
                assert!(Instant::now() < give_up, "the line never made up its mind");
                std::thread::sleep(Duration::from_millis(2));
            }
            link.line()
        };
        let audio = Scripted::new(AudioState::Running);

        // Told nothing, the window takes the service as it finds it.
        let found = start(Language::En, false);
        let (link, said) = line_of(Ok(host.clone()), &audio, found);
        assert_eq!(settled(link.as_ref()), Line::Up);
        // Told a file, it says that this is not the service it wants.
        let told = start(Language::En, true);
        let (link, _) = line_of(Ok(host.clone()), &audio, told);
        let other = Outage::OtherConfiguration(theirs.into());
        assert_eq!(settled(link.as_ref()), Line::Down(other));
        // Either way it opened no microphone itself.
        assert!(audio.script().starts.is_empty() && said.is_empty());
    }

    #[test]
    fn without_a_place_for_a_service_the_window_does_the_processing_and_says_so() {
        for language in Language::ALL {
            let fault = Fault::NoPlace(NoPlace::NotSet("XDG_RUNTIME_DIR"));
            let audio = Scripted::new(AudioState::Running);
            let (mut link, said) = line_of(Err(fault), &audio, start(language, false));
            // The line is there at once, and the microphone open.
            assert_eq!(link.line(), Line::Up);
            assert!(matches!(link.next_event(), Some(Event::Welcome(_))));
            assert_eq!(audio.script().starts.len(), 1);
            assert_eq!(said.lines().count(), 1, "{said}");
            let stray = proof::stray_besides(&said, &[ID, "XDG_RUNTIME_DIR"]);
            assert_eq!(stray, None, "{said}");
        }
        let fault = Fault::NoPlace(NoPlace::NotSet("XDG_RUNTIME_DIR"));
        let start = Start {
            texts: Texts::new(Language::En),
            ..start(Language::En, false)
        };
        let audio = Scripted::new(AudioState::Running);
        let (_link, said) = line_of(Err(fault), &audio, start);
        assert_eq!(
            said,
            "deinklang: the window does the processing itself: XDG_RUNTIME_DIR is not set, \
             so there is no place for the service\n"
        );
    }

    #[test]
    fn where_there_is_no_service_at_all_a_window_that_does_without_is_no_news() {
        let fault = Fault::NoPlace(NoPlace::Unsupported);
        let audio = Scripted::new(AudioState::Running);
        let (link, said) = line_of(Err(fault), &audio, start(Language::En, false));
        assert_eq!((link.line(), said.as_str()), (Line::Up, ""));
        assert_eq!(audio.script().starts.len(), 1);
        // The audio side can wake the window, which has no other clock.
        assert!(audio.script().wake.is_some());
    }

    #[test]
    fn only_a_window_that_is_alone_needs_to_be_the_only_one() {
        let alone = || Fault::NoPlace(NoPlace::Unsupported);
        // The service has that claim: whoever asks for it is refused.
        let taken = || Err::<(), _>(Fault::Taken);
        let with_a_service = arranged(Ok::<_, Fault>("there"), taken);
        assert!(matches!(with_a_service, Ok(Ok("there"))));
        let first = arranged(Err::<(), _>(alone()), || Ok("claim"));
        assert!(matches!(first, Ok(Err(Alone { claim: "claim", why })) if why == alone()));
        let second = arranged(Err::<(), _>(alone()), taken);
        assert!(matches!(second, Err(Fault::Taken)));
    }

    #[test]
    fn with_a_place_for_a_service_the_window_looks_for_one_and_starts_it() {
        let audio = Scripted::new(AudioState::Running);
        let (link, said) = line_of(Ok(Memory::new()), &audio, start(Language::En, true));
        let give_up = Instant::now() + Duration::from_secs(30);
        while link.line() == Line::Connecting {
            assert!(Instant::now() < give_up, "the line never made up its mind");
            std::thread::sleep(Duration::from_millis(2));
        }
        let started = Outage::NotStarted(Some("no such program".into()));
        assert_eq!(link.line(), Line::Down(started));
        // The window opened no microphone itself, and had nothing to say.
        assert!(audio.script().starts.is_empty() && said.is_empty());

        // The same when the line is made later, once there is a window.
        let side = audio.clone();
        let start = start(Language::En, false);
        let make = maker(
            Ok::<_, Alone<()>>(Memory::new()),
            missing(),
            |_, ()| side,
            start,
            std::io::sink(),
        );
        let link = make(nobody());
        assert_ne!(link.line(), Line::Up);
        assert!(audio.script().starts.is_empty());
    }
}
