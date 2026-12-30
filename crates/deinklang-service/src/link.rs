//! The line between a window and the service.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use crate::audio::Audio;
use crate::client::Notify;
use crate::host;
use crate::hub::{ClientId, Hub};
use crate::proto::{AudioState, Event, Lifetime, Request, Role};

/// How long to wait where nothing is due at all: long enough to cost
/// nothing, and short enough for any clock to count with.
pub const NOTHING_DUE: Duration = Duration::from_secs(60 * 60);

pub trait Link {
    /// Hands a request to the service, and says whether it was handed
    /// on: while the line is not up, nothing is. What was handed on is
    /// on its way; a service that ends before it has read it never
    /// hears of it.
    fn send(&mut self, request: Request) -> bool;
    /// Tells the service what time it is: seconds on a steady clock. Call
    /// once per frame, and while no frame is drawn again after
    /// [`Self::due_in`].
    fn advance(&mut self, now: f64);
    /// How long the next call of [`Self::advance`] can wait, if nothing is
    /// sent meanwhile. A service with a clock of its own does not depend
    /// on it, and wakes the window when it has something to say.
    fn due_in(&self) -> Duration {
        NOTHING_DUE
    }
    /// What the service has reported, oldest first. Of a line that has
    /// come up, the first is always [`Event::Welcome`]; what the line
    /// before it had still reported comes before that.
    fn next_event(&mut self) -> Option<Event>;
    /// Whether the line whose welcome was handed out last came up by
    /// itself, at once, in place of one whose service had gone without a
    /// word: then the window may know what that service was told and
    /// had not written yet (see [`ServiceInfo::untouched`]). Not so for
    /// a line that has one service for as long as it is there.
    ///
    /// [`ServiceInfo::untouched`]: crate::proto::ServiceInfo::untouched
    fn follows_a_crash(&self) -> bool {
        false
    }
    /// The window is going away and will ask nothing more. What it has
    /// asked so far is handed over before this returns.
    fn close(&mut self);
    /// How the line to the service is doing.
    fn line(&self) -> Line;
    /// Try again after an outage.
    fn retry(&mut self);
}

/// How the line to the service is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Up,
    /// Looking for the service, or starting it.
    Connecting,
    Down(Outage),
}

/// Why there is no line to the service.
///
/// A reason, not a sentence: whoever shows it knows the language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outage {
    /// The service said that it ends: it was asked to.
    Ended,
    /// It went without a word, and so did the one started in its place.
    Lost,
    /// It could not be started; what the system said, if it said anything.
    NotStarted(Option<String>),
    /// What runs is another version of the program and speaks another
    /// protocol.
    OtherVersion {
        protocol: u32,
        program: String,
        process: u32,
        /// How long it goes on, and where it keeps its configuration if
        /// it says so, for starting its replacement the same way.
        lifetime: Lifetime,
        config_file: Option<String>,
    },
    /// The service keeps its configuration in this file, and not in the
    /// one that was asked for.
    OtherConfiguration(String),
    /// The service closed the line: it took something for a breach of
    /// the protocol, or said something that was one.
    Dropped,
    /// It has no room for another client.
    Full,
    /// What answers does not belong to this user.
    Stranger,
    /// Nothing is running, and nothing was to be started.
    NoService,
    /// The service is there and does not answer.
    Silent,
    /// It was asked to end and has not.
    NotEnded,
    /// The platform's part of the line failed.
    Fault(host::Fault),
}

struct Shared<A: Audio> {
    hub: Hub<A>,
    /// What is waiting for each client of this hub.
    waiting: BTreeMap<ClientId, VecDeque<Event>>,
}

impl<A: Audio> Shared<A> {
    /// Sorts what the hub reports by who it is for.
    fn sort(&mut self) {
        while let Some((client, event)) = self.hub.next_event() {
            self.waiting.entry(client).or_default().push_back(event);
        }
    }
}

/// The service's hub in the same process, run by the caller's own thread:
/// for a window where no service can run, and for looking at the window
/// without one.
pub struct Local<A: Audio> {
    shared: Rc<RefCell<Shared<A>>>,
    client: ClientId,
    /// Whether this is the client that tells the hub the time.
    drives: bool,
}

impl<A: Audio> Local<A> {
    /// The first window on `hub`, which runs it.
    pub fn new(mut hub: Hub<A>) -> Self {
        let client = hub.connect(Role::Window);
        let waiting = BTreeMap::new();
        Self {
            shared: Rc::new(RefCell::new(Shared { hub, waiting })),
            client,
            drives: true,
        }
    }

    /// How the audio side of the hub is doing.
    pub fn audio(&self) -> AudioState {
        self.shared.borrow().hub.audio()
    }

    /// Says whether an icon in the tray stands for the program
    /// ([`Hub::set_tray`]).
    pub fn set_tray(&self, there: bool) {
        self.shared.borrow_mut().hub.set_tray(there);
    }

    /// Has the audio side wake the window when sound begins
    /// ([`Audio::wake_with`]).
    pub fn wake_with(&self, wake: Notify) {
        self.shared.borrow_mut().hub.wake_with(wake);
    }

    /// Another window on the same hub. It leaves the time to the first.
    pub fn guest(&self) -> Self {
        let client = self.shared.borrow_mut().hub.connect(Role::Window);
        Self {
            shared: self.shared.clone(),
            client,
            drives: false,
        }
    }
}

impl<A: Audio> Link for Local<A> {
    fn send(&mut self, request: Request) -> bool {
        self.shared.borrow_mut().hub.handle(self.client, request);
        true
    }

    fn advance(&mut self, now: f64) {
        if self.drives {
            self.shared.borrow_mut().hub.tick(now);
        }
    }

    fn due_in(&self) -> Duration {
        let shared = self.shared.borrow();
        // What this window has asked for was answered on the spot, and
        // nobody else says that there is something to fetch.
        let waiting = shared.waiting.get(&self.client);
        if shared.hub.has_reports() || waiting.is_some_and(|events| !events.is_empty()) {
            return Duration::ZERO;
        }
        shared.hub.due_in()
    }

    fn next_event(&mut self) -> Option<Event> {
        let mut shared = self.shared.borrow_mut();
        shared.sort();
        shared.waiting.get_mut(&self.client)?.pop_front()
    }

    fn close(&mut self) {
        let mut shared = self.shared.borrow_mut();
        // First the last word of the audio side, which it tries again if it
        // does not get through, and which ends the original. Were the window
        // disconnected before, that would end the original by itself, with one
        // try, and process the voice for a moment that is to go out untouched.
        if self.drives {
            let why = shared.hub.leaving_with_the_window();
            shared.hub.close(why);
        }
        shared.hub.disconnect(self.client);
        shared.waiting.remove(&self.client);
    }

    fn line(&self) -> Line {
        Line::Up
    }

    fn retry(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attach::Reach;
    use crate::audio::{Leaving, Scripted};
    use crate::config::{Config, OnClose};
    use crate::core::Core;
    use crate::proto::Status;
    use crate::server::testing::{only, welcome_in};

    fn local() -> (Local<Scripted>, Scripted) {
        let audio = Scripted::new(AudioState::Running);
        let core = Core::new(audio.clone(), Config::default(), None);
        let hub = Hub::new(core, None, Lifetime::Stays);
        (Local::new(hub), audio)
    }

    fn events(link: &mut impl Link) -> Vec<Event> {
        std::iter::from_fn(|| link.next_event()).collect()
    }

    #[test]
    fn a_window_on_a_hub_of_its_own_is_welcomed_and_served() {
        let (mut link, audio) = local();
        assert_eq!(link.line(), Line::Up);
        assert_eq!(link.audio(), AudioState::Running);
        let welcome = welcome_in(only(&events(&mut link)));
        assert_eq!(welcome.service.windows, 1);
        assert_eq!(welcome.service.lifetime, Lifetime::Stays);

        assert!(link.send(Request::SetBypass(true)));
        // Its answer is there already, for whoever asks how long to wait.
        assert_eq!(link.due_in(), Duration::ZERO);
        assert!(audio.script().bypass);
        let status = Status {
            audio: AudioState::Running,
            bypass: true,
            rate: 48_000,
            processed: None,
            reach: Reach::Every,
            tray: false,
        };
        assert_eq!(events(&mut link), [Event::Status(status)]);

        // The time it is told is the hub's.
        audio.script().state = AudioState::Connecting;
        link.advance(1.0);
        assert_eq!(events(&mut link).len(), 1);
        // Nothing is due for a while, until somebody looks.
        assert_eq!(link.due_in(), Duration::from_secs(1));
        link.send(Request::Watch(true));
        assert!(link.due_in() < Duration::from_millis(100));
        // There is nothing to try again, and nothing it could follow.
        link.retry();
        assert_eq!(link.line(), Line::Up);
        assert!(!link.follows_a_crash());
    }

    #[test]
    fn closing_the_window_does_not_ask_for_the_original_microphone() {
        let (mut first, audio) = local();
        // One window of two going is no end of anything.
        first.guest().close();
        assert_eq!(audio.script().leavings, []);
        first.close();
        assert_eq!(audio.script().leavings, [Leaving::SessionEnds]);
    }

    #[test]
    fn closing_the_last_window_ends_the_original_whatever_closing_does() {
        for on_close in [OnClose::Background, OnClose::Quit] {
            let (mut first, audio) = local();
            first.send(Request::SetConfig(Box::new(Config {
                on_close,
                ..Config::default()
            })));
            first.send(Request::SetBypass(true));
            // Somebody still sees that it is on, and can switch it off.
            first.guest().close();
            assert!(audio.script().bypass, "{on_close:?}");
            first.close();
            assert!(!audio.script().bypass, "{on_close:?}");
            // The audio side was still to end it itself, with its last word.
            assert_eq!(audio.script().bypass_at_leaving, Some(true));
        }
    }

    #[test]
    fn closing_a_window_that_is_set_to_quit_asks_for_the_original_microphone() {
        let (mut link, audio) = local();
        // Set in the window's last moment.
        link.send(Request::SetConfig(Box::new(Config {
            on_close: OnClose::Quit,
            ..Config::default()
        })));
        link.close();
        assert_eq!(audio.script().leavings, [Leaving::Asked]);
    }

    #[test]
    fn a_second_window_on_the_same_hub_sees_and_changes_the_same_state() {
        let (mut first, audio) = local();
        let mut second = first.guest();
        events(&mut first);
        let welcome = welcome_in(only(&events(&mut second)));
        assert_eq!(welcome.service.windows, 2);

        let mut config = Config::default();
        config.macros.warmth = 0.4;
        second.send(Request::SetConfig(Box::new(config.clone())));
        assert_eq!(audio.script().settings, config.effective_settings());
        assert_eq!(
            events(&mut first),
            [Event::Config {
                config: Box::new(config),
                answered: 0
            }]
        );
        assert_eq!(events(&mut second), []);

        // The second leaves the time to the first ...
        audio.script().state = AudioState::Connecting;
        second.advance(1.0);
        assert_eq!(events(&mut second), []);
        first.advance(1.0);
        assert_eq!(events(&mut second).len(), 1);
        // ... and when it goes, the first is still served.
        second.close();
        first.send(Request::SetBypass(true));
        assert_eq!(events(&mut first).len(), 2);
        first.close();
    }
}
