//! The client's side of the line to the service: finding a service or
//! starting one, saying hello, and from then on requests one way and
//! reports the other.
//!
//! [`Remote`] is that line as a window uses it ([`Link`]). It looks after
//! itself on a thread of its own, so that neither connecting nor a service
//! that goes away depends on the window being drawn: a window that is
//! minimised during a call gets its microphone back all the same. The
//! commands use [`establish`] and [`quit`] directly.
//!
//! Like the service's loop, nothing here knows what a connection is made
//! of ([`crate::host`]).

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use crate::host::Order;
use crate::host::{Dial, Dialer, Fault, Halves, Launched, Launcher, Stream};
use crate::link::{Line, Link, Outage};
use crate::mailbox::Latest;
use crate::proto::{Event, Lifetime, Request, Welcome, told_apart};
use crate::wire::{
    self, Closing, FromClient, FromService, Hello, Lines, Next, PROTOCOL, Refusal, Refused,
};

/// How long a client waits for what.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    /// For a service that was started to listen. Also for one that is
    /// just ending to be gone.
    pub appear: Duration,
    /// For the answer to a hello. Opening the microphone comes before it
    /// and can take a while.
    pub welcome: Duration,
    /// Between two tries to connect.
    pub again: Duration,
    /// How many times a service is started before that is given up.
    pub launches: u32,
    /// For what was asked last to be handed over when the line is closed.
    pub farewell: Duration,
    /// For a service that was asked to end to be gone; and for a line
    /// to get through to one that turns away whoever asks it to end.
    pub quit: Duration,
    /// How long a service that is watched may say nothing before it is
    /// taken for stuck. The displays are reported thirty times a second,
    /// and once a second while a failed microphone leaves them nothing to
    /// show.
    pub silence: Duration,
    /// How long a service that was started in place of one that went
    /// without a word has to last, for the next one to be started
    /// without asking.
    pub steady: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            appear: Duration::from_secs(10),
            welcome: Duration::from_secs(10),
            again: Duration::from_millis(50),
            launches: 3,
            farewell: Duration::from_secs(1),
            quit: Duration::from_secs(5),
            silence: Duration::from_secs(10),
            steady: Duration::from_secs(30),
        }
    }
}

/// Called whenever something has arrived or changed, from whichever
/// thread noticed.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// A [`Notify`] for whoever needs none.
pub fn nobody() -> Notify {
    Arc::new(|| {})
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the service has said that is not a report.
struct Said {
    refused: Option<Refused>,
    closing: Option<Closing>,
    /// Nothing more will come.
    ended: bool,
    /// When it was last heard from.
    heard: Instant,
}

/// What the two threads of a connection share with its owner.
struct Heard {
    events: Latest<Event>,
    said: Mutex<Said>,
    news: Condvar,
}

/// The first thing the service says.
enum First {
    Welcome(Box<Welcome>),
    Refused(Refused),
    Closing(Closing),
    /// It hung up without a word.
    Ended,
    /// A report before the welcome, which is no line of the protocol.
    Other,
    /// Nothing in time.
    Nothing,
}

/// One connection to the service. Dropping it hangs up.
pub struct Connection {
    heard: Arc<Heard>,
    /// What is to be written; `None` says that this was all.
    requests: SyncSender<Option<FromClient>>,
    /// Closed by the thread that writes when it is done.
    written: Receiver<()>,
    hang_up: Arc<dyn Fn() + Send + Sync>,
}

impl Connection {
    /// Takes a stream into service. `notify` is called after everything
    /// that arrives, and at the end.
    fn open(halves: std::io::Result<Halves>, notify: &Notify) -> Result<Self, Outage> {
        let Halves {
            reader,
            mut writer,
            hang_up,
        } = halves.map_err(system_fault)?;
        let hang_up: Arc<dyn Fn() + Send + Sync> = Arc::from(hang_up);
        let heard = Arc::new(Heard {
            events: Latest::new(),
            said: Mutex::new(Said {
                refused: None,
                closing: None,
                ended: false,
                heard: Instant::now(),
            }),
            news: Condvar::new(),
        });

        let reading = {
            let (heard, hang_up, notify) = (heard.clone(), hang_up.clone(), notify.clone());
            move || {
                let mut lines = Lines::new(reader);
                let breach = loop {
                    let line = match lines.read() {
                        Next::Line(line) => line,
                        Next::TooLong => break true,
                        Next::End => break false,
                    };
                    match wire::decode_service(&line) {
                        Ok(FromService::Event(event)) => heard.events.put(event),
                        Ok(FromService::Refused(refused)) => {
                            locked(&heard.said).refused = Some(refused);
                        }
                        Ok(FromService::Closing(closing)) => {
                            locked(&heard.said).closing = Some(closing);
                        }
                        Ok(FromService::Unknown) => {}
                        Err(_) => break true,
                    }
                    locked(&heard.said).heard = Instant::now();
                    heard.news.notify_all();
                    notify();
                };
                hang_up();
                heard.events.close();
                let mut said = locked(&heard.said);
                said.ended = true;
                if breach {
                    // What it said was not the protocol: the line is
                    // closed for a reason that is nobody's wish.
                    said.closing = Some(Closing::Unknown);
                }
                drop(said);
                heard.news.notify_all();
                notify();
            }
        };
        // If the service does not read, this fills up, and the service is
        // taken for gone: requests are not thinned out, because the count
        // of changes relies on every one of them arriving.
        let (requests, to_write) = sync_channel::<Option<FromClient>>(256);
        let (done, written) = channel::<()>();
        let writing = {
            let hang_up = hang_up.clone();
            move || {
                while let Ok(Some(said)) = to_write.recv() {
                    if writer.write_all(&wire::encode_client(&said)).is_err() {
                        hang_up();
                        break;
                    }
                }
                drop(done);
            }
        };
        // Made first: if a thread cannot be had, letting go of it hangs
        // up, which ends the thread that is there.
        let connection = Self {
            heard,
            requests,
            written,
            hang_up,
        };
        let builder = |part: &str| std::thread::Builder::new().name(format!("deinklang-{part}"));
        let started = builder("hear").spawn(reading);
        let started = started.and_then(|_| builder("say").spawn(writing));
        started.map_err(system_fault)?;
        Ok(connection)
    }

    /// Queues a line. `false` if the queue is full or the line is closed:
    /// the service does not read.
    fn say(&self, said: FromClient) -> bool {
        self.requests.try_send(Some(said)).is_ok()
    }

    /// The next report, if one is waiting.
    fn next_event(&self) -> Option<Event> {
        self.heard.events.try_take()
    }

    /// Waits for the first thing the service says, until `deadline`.
    fn first(&self, deadline: Instant) -> First {
        let mut said = locked(&self.heard.said);
        loop {
            match self.heard.events.try_take() {
                Some(Event::Welcome(welcome)) => return First::Welcome(welcome),
                Some(_) => return First::Other,
                None => {}
            }
            if let Some(refused) = said.refused.take() {
                return First::Refused(refused);
            }
            if let Some(closing) = said.closing {
                return First::Closing(closing);
            }
            if said.ended {
                return First::Ended;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return First::Nothing;
            };
            let waited = self.heard.news.wait_timeout(said, left);
            said = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Waits for the service to hang up, until `deadline`. Whether it did.
    fn wait_for_the_end(&self, deadline: Instant) -> bool {
        let mut said = locked(&self.heard.said);
        while !said.ended {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let waited = self.heard.news.wait_timeout(said, left);
            said = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }

    fn ended(&self) -> bool {
        locked(&self.heard.said).ended
    }

    /// Why the service hung up, if it said so.
    fn closing(&self) -> Option<Closing> {
        locked(&self.heard.said).closing
    }

    /// How long nothing has been heard.
    fn silent_for(&self) -> Duration {
        locked(&self.heard.said).heard.elapsed()
    }

    /// Hangs up once everything that was said is handed over, or after
    /// `patience` if that takes longer.
    fn finish(self, patience: Duration) {
        let _ = self.requests.try_send(None);
        // An answer, or its end, is all this can hear: the thread is done.
        let _ = self.written.recv_timeout(patience);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        (self.hang_up)();
    }
}

/// What a connection that is not welcome amounts to.
enum Greeting {
    Welcome(Connection, Box<Welcome>),
    /// The service was on its way out. The next one may be different.
    Again,
    Failed(Outage),
}

/// What the system refused that is about no file: a thread, or the other
/// half of a stream.
fn system_fault(error: std::io::Error) -> Outage {
    Outage::Fault(Fault::System {
        path: PathBuf::new(),
        words: error.to_string(),
    })
}

/// A try to reach the service, as the two halves of a stream: what comes
/// after it is the same for every kind of stream, and is written and
/// compiled once.
type Dialled = Result<std::io::Result<Halves>, Dial>;

/// Says hello on a stream and waits for the answer.
fn greet(
    halves: std::io::Result<Halves>,
    hello: &Hello,
    patience: &Patience,
    notify: &Notify,
) -> Greeting {
    let connection = match Connection::open(halves, notify) {
        Ok(connection) => connection,
        Err(outage) => return Greeting::Failed(outage),
    };
    connection.say(FromClient::Hello(hello.clone()));
    Greeting::Failed(match connection.first(Instant::now() + patience.welcome) {
        First::Welcome(welcome) => return Greeting::Welcome(connection, welcome),
        // It is ending, of its own accord or not: what matters is what
        // is there afterwards.
        First::Ended | First::Closing(Closing::Unused) => return Greeting::Again,
        First::Refused(refused) => match refused.reason {
            Refusal::Protocol => Outage::OtherVersion {
                protocol: refused.protocol,
                program: refused.program,
                process: refused.process,
                lifetime: refused.lifetime,
                config_file: refused.config_file,
            },
            Refusal::Full => Outage::Full,
            Refusal::HelloFirst | Refusal::Late | Refusal::Unknown => Outage::Dropped,
        },
        First::Closing(Closing::Asked | Closing::Signal) => Outage::Ended,
        First::Closing(Closing::Violation(_) | Closing::Unknown) | First::Other => Outage::Dropped,
        First::Nothing => Outage::Silent,
    })
}

/// Connects to the service of this user and says hello. If none is
/// running and there is a `launcher`, one is started as `order` says,
/// and waited for.
pub fn establish<D: Dialer>(
    dialer: &D,
    launcher: Option<&dyn Launcher>,
    hello: &Hello,
    order: &Order,
    patience: &Patience,
    notify: &Notify,
) -> Result<(Connection, Welcome), Outage> {
    let dial = || dialer.dial().map(Stream::split);
    establish_on(&dial, launcher, hello, order, patience, notify)
}

fn establish_on(
    dial: &dyn Fn() -> Dialled,
    launcher: Option<&dyn Launcher>,
    hello: &Hello,
    order: &Order,
    patience: &Patience,
    notify: &Notify,
) -> Result<(Connection, Welcome), Outage> {
    let give_up = Instant::now() + patience.appear;
    let mut launched: Option<Box<dyn Launched>> = None;
    let mut launches = 0;
    let mut met = false;
    loop {
        match dial() {
            Ok(halves) => match greet(halves, hello, patience, notify) {
                Greeting::Welcome(connection, welcome) => return Ok((connection, *welcome)),
                Greeting::Failed(outage) => return Err(outage),
                Greeting::Again => met = true,
            },
            Err(Dial::Stranger) => return Err(Outage::Stranger),
            Err(Dial::Fault(fault)) => return Err(Outage::Fault(fault)),
            Err(Dial::Nobody) => {
                let Some(launcher) = launcher else {
                    return Err(Outage::NoService);
                };
                // One at a time: a service that is on its way is waited
                // for, and one that ended without ever listening is
                // followed by the next.
                if launched.as_mut().is_none_or(|launched| launched.ended()) {
                    if launches == patience.launches {
                        return Err(Outage::NotStarted(None));
                    }
                    launches += 1;
                    let started = launcher.launch(order);
                    launched = Some(started.map_err(|words| Outage::NotStarted(Some(words)))?);
                }
            }
        }
        if Instant::now() >= give_up {
            // What was there has gone and nothing came after it, or what
            // was started never got as far as listening.
            let never_started = Outage::NotStarted(None);
            return Err(if met { Outage::Lost } else { never_started });
        }
        std::thread::sleep(patience.again);
    }
}

/// How asking the service to end went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quit {
    /// It has ended.
    Ended,
    /// There was none.
    Nobody,
}

/// Asks the service to end, whatever version it is, and waits until it
/// has.
///
/// That it has ended is said for two reasons and no other: it said that
/// it ends and then hung up, or nobody answers any more where it
/// listened. A line that ends without such a word proves nothing. A
/// service that has no room left turns a connection away like that, and
/// goes on. So it is asked again, for as long as a service is given to
/// end ([`Patience::quit`]); if no line got through to it by then, it
/// takes no more connections ([`Outage::Full`]), and is still there.
pub fn quit<D: Dialer>(dialer: &D, hello: &Hello, patience: &Patience) -> Result<Quit, Outage> {
    let dial = || dialer.dial().map(Stream::split);
    quit_on(&dial, hello, patience)
}

fn quit_on(dial: &dyn Fn() -> Dialled, hello: &Hello, patience: &Patience) -> Result<Quit, Outage> {
    let give_up = Instant::now() + patience.quit;
    let mut met = false;
    loop {
        let halves = match dial() {
            Ok(halves) => halves,
            // There was none, or the one there was is gone.
            Err(Dial::Nobody) if met => return Ok(Quit::Ended),
            Err(Dial::Nobody) => return Ok(Quit::Nobody),
            Err(Dial::Stranger) => return Err(Outage::Stranger),
            Err(Dial::Fault(fault)) => return Err(Outage::Fault(fault)),
        };
        met = true;
        let connection = Connection::open(halves, &nobody())?;
        connection.say(FromClient::Hello(hello.clone()));
        let to_be_asked = match connection.first(Instant::now() + patience.welcome) {
            // Whether it takes this client or not: it takes this request.
            First::Welcome(_) => true,
            First::Refused(refused) => match refused.reason {
                Refusal::Protocol | Refusal::Full => true,
                Refusal::HelloFirst | Refusal::Late | Refusal::Unknown => {
                    return Err(Outage::Dropped);
                }
            },
            // It is ending already, or has hung up without a word.
            First::Closing(Closing::Asked | Closing::Signal | Closing::Unused) | First::Ended => {
                false
            }
            First::Closing(Closing::Violation(_) | Closing::Unknown) | First::Other => {
                return Err(Outage::Dropped);
            }
            First::Nothing => return Err(Outage::Silent),
        };
        if to_be_asked {
            connection.say(FromClient::Request(Request::Quit));
        }
        if !connection.wait_for_the_end(Instant::now() + patience.quit) {
            return Err(Outage::NotEnded);
        }
        match connection.closing() {
            // A service hangs up on its clients when everything else is
            // done: the end of a line on which it said that it ends is
            // the end of the service.
            Some(Closing::Asked | Closing::Signal | Closing::Unused) => return Ok(Quit::Ended),
            Some(Closing::Violation(_) | Closing::Unknown) => return Err(Outage::Dropped),
            // Turned away for want of room, with or without being told
            // so; or it went without a word. What is there now?
            None => {}
        }
        if Instant::now() >= give_up {
            return Err(Outage::Full);
        }
        std::thread::sleep(patience.again);
    }
}

/// What the owner of a [`Remote`] wants of the thread that looks after
/// it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Retry,
    Close,
}

struct State {
    line: Line,
    connection: Option<Connection>,
    /// The welcome of a connection that has just come up, until it is
    /// handed out as its first report; and whether that connection took
    /// the place, unasked, of one whose service went without a word.
    welcome: Option<(Box<Welcome>, bool)>,
    /// What a connection that has ended had still reported, for a window
    /// that has taken its welcome: handed out before anything of the
    /// next. Whether the service could write the settings at its end is
    /// among it.
    last_words: VecDeque<Event>,
    command: Option<Command>,
    /// Whether the displays are being reported, which makes silence mean
    /// something.
    watching: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Tells the window that there is something to look at.
    wake: Notify,
}

impl Shared {
    fn set_line(&self, line: Line) {
        locked(&self.state).line = line;
        (self.wake)();
    }

    fn closed(&self) -> bool {
        locked(&self.state).command == Some(Command::Close)
    }
}

/// How a connection that was up came to its end.
enum Up {
    /// The window has gone.
    Closed,
    /// The service hung up, with these last words if it had any.
    Ended(Option<Closing>),
    /// The service is there and says nothing.
    Silent,
}

/// What it takes to look after a line.
struct Supervisor<D: Dialer> {
    shared: Arc<Shared>,
    dialer: D,
    launcher: Option<Box<dyn Launcher>>,
    hello: Hello,
    /// The configuration file the service has to be using, if the window
    /// was told one.
    config_file: Option<String>,
    patience: Patience,
}

impl<D: Dialer> Supervisor<D> {
    /// Keeps the line up for as long as the window is there.
    fn run(self) {
        let shared = &self.shared;
        let notify: Notify = {
            let shared = shared.clone();
            Arc::new(move || {
                // With the state in hand, so that whoever is about to
                // wait for a change does not miss this one.
                drop(locked(&shared.state));
                shared.changed.notify_all();
                (shared.wake)();
            })
        };
        // What the next service is started as, and whether one of an
        // older version has to be ended before. A window's own to begin
        // with, on the file the window was told to use, if it was told.
        let mut order = Order {
            lifetime: Lifetime::WithWindows,
            config_file: self.config_file.clone(),
        };
        let mut replace = false;
        // When a service was last started in place of one that had gone
        // without a word, and whether the try that comes next is such a
        // one: made unasked, and at once.
        let mut restarted: Option<Instant> = None;
        let mut after_a_crash = false;
        while !shared.closed() {
            let follows_a_crash = std::mem::take(&mut after_a_crash);
            let outage = match self.connect(&order, replace, follows_a_crash, &notify) {
                Err(outage) => outage,
                Ok(theirs) => {
                    // The next one goes on the way this one does, and
                    // on the same file: what the window shows from here
                    // on is what is in that one, and a service started
                    // in this one's place on another file would be asked
                    // to take it for its own.
                    order = theirs;
                    match self.while_up() {
                        Up::Closed => return,
                        Up::Silent => Outage::Silent,
                        Up::Ended(Some(Closing::Asked | Closing::Signal)) => Outage::Ended,
                        Up::Ended(Some(Closing::Violation(_) | Closing::Unknown)) => {
                            Outage::Dropped
                        }
                        // It gave up while this window was arriving.
                        Up::Ended(Some(Closing::Unused)) => {
                            shared.set_line(Line::Connecting);
                            continue;
                        }
                        // A crash. The next one is started without
                        // asking, unless it is the second in a row.
                        Up::Ended(None) => {
                            let again =
                                restarted.is_some_and(|at| at.elapsed() < self.patience.steady);
                            if !again {
                                restarted = Some(Instant::now());
                                after_a_crash = true;
                                shared.set_line(Line::Connecting);
                                continue;
                            }
                            Outage::Lost
                        }
                    }
                }
            };
            replace = false;
            if let Outage::OtherVersion {
                protocol,
                lifetime: theirs,
                config_file,
                ..
            } = &outage
            {
                // Only an older one is ended for this window. A newer one
                // is what the user has installed.
                replace = *protocol < PROTOCOL;
                order.lifetime = *theirs;
                // On the file of that one, unless the window was told
                // another, or cannot be sure which file is meant.
                let named = config_file.clone().filter(|file| told_apart(file));
                if self.config_file.is_none() && named.is_some() {
                    order.config_file = named;
                }
            }
            shared.set_line(Line::Down(outage));
            let mut state = locked(&shared.state);
            while state.command.is_none() {
                let waited = shared.changed.wait(state);
                state = waited.unwrap_or_else(PoisonError::into_inner);
            }
            if state.command == Some(Command::Retry) {
                state.command = None;
            }
        }
    }

    /// Brings the line up, starting a service as `order` says if there is
    /// none, and says what one in the place of the service it found would
    /// have to be started as. `follows_a_crash` is passed on with the
    /// welcome ([`Link::follows_a_crash`]).
    fn connect(
        &self,
        order: &Order,
        replace: bool,
        follows_a_crash: bool,
        notify: &Notify,
    ) -> Result<Order, Outage> {
        if replace {
            quit(&self.dialer, &self.hello, &self.patience)?;
        }
        let launcher = self.launcher.as_deref();
        let (hello, patience) = (&self.hello, &self.patience);
        let (connection, welcome) =
            establish(&self.dialer, launcher, hello, order, patience, notify)?;
        if let Some(wanted) = &self.config_file
            && welcome.service.config_file.as_ref() != Some(wanted)
        {
            let theirs = welcome.service.config_file.unwrap_or_default();
            return Err(Outage::OtherConfiguration(theirs));
        }
        // A name that is no text cannot be passed on as one. Then the
        // file is the one the window was told, if it was told one, and
        // otherwise the next service's own choice: the window takes
        // what that one has, and hands it nothing ([`ServiceInfo::keeps`]).
        let named = welcome.service.config_file.clone();
        let theirs = Order {
            lifetime: welcome.service.lifetime,
            config_file: named
                .filter(|file| told_apart(file))
                .or_else(|| self.config_file.clone()),
        };
        let mut state = locked(&self.shared.state);
        // A window that went meanwhile gets no line.
        if state.command != Some(Command::Close) {
            state.connection = Some(connection);
            state.welcome = Some((Box::new(welcome), follows_a_crash));
            state.watching = false;
            state.line = Line::Up;
        }
        drop(state);
        (self.shared.wake)();
        Ok(theirs)
    }

    /// Waits for the end of the connection that is up.
    fn while_up(&self) -> Up {
        let shared = &self.shared;
        let mut state = locked(&shared.state);
        loop {
            let State {
                connection,
                welcome,
                last_words,
                watching,
                ..
            } = &mut *state;
            let Some(connection) = connection else {
                return Up::Closed;
            };
            if connection.ended() {
                let closing = connection.closing();
                // With the connection goes a welcome that nobody has
                // taken yet, and what came after it: it is of a line
                // that is no more. What a line said last whose welcome
                // was taken is the window's to hear.
                if welcome.is_none() {
                    last_words.extend(std::iter::from_fn(|| connection.next_event()));
                }
                state.connection = None;
                state.welcome = None;
                return Up::Ended(closing);
            }
            if *watching && connection.silent_for() >= self.patience.silence {
                state.connection = None;
                state.welcome = None;
                return Up::Silent;
            }
            let look_again = self.patience.silence / 4;
            let waited = shared.changed.wait_timeout(state, look_again);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// The line from a window to the service of its user.
pub struct Remote {
    shared: Arc<Shared>,
    patience: Patience,
    /// What came with the welcome that was handed out last.
    follows_a_crash: bool,
}

impl Remote {
    /// A line that starts connecting at once, on a thread of its own.
    /// `launcher` starts a service if none is running. `config_file` is
    /// the file the service has to keep its configuration in, if that
    /// matters to the window. `wake` is called whenever there is
    /// something new for the window.
    pub fn new<D: Dialer>(
        dialer: D,
        launcher: Option<Box<dyn Launcher>>,
        hello: Hello,
        config_file: Option<String>,
        patience: Patience,
        wake: Notify,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                line: Line::Connecting,
                connection: None,
                welcome: None,
                last_words: VecDeque::new(),
                command: None,
                watching: false,
            }),
            changed: Condvar::new(),
            wake,
        });
        let supervisor = Supervisor {
            shared: shared.clone(),
            dialer,
            launcher,
            hello,
            config_file,
            patience,
        };
        let builder = std::thread::Builder::new().name("deinklang-line".into());
        if let Err(error) = builder.spawn(move || supervisor.run()) {
            shared.set_line(Line::Down(system_fault(error)));
        }
        Self {
            shared,
            patience,
            follows_a_crash: false,
        }
    }
}

impl Link for Remote {
    fn send(&mut self, request: Request) -> bool {
        let mut state = locked(&self.shared.state);
        // What is asked before the welcome of this connection was taken
        // was meant for the one before: the window does not know yet that
        // it talks to another service, which counts its changes anew.
        if state.welcome.is_some() {
            return false;
        }
        let Some(connection) = &state.connection else {
            return false;
        };
        // A service that has said that it ends reads nothing more, also
        // while its line is still there. What it is not told is still to
        // be told to the next one.
        if connection.closing().is_some() || connection.ended() {
            return false;
        }
        let watching = match request {
            Request::Watch(watching) => watching,
            _ => state.watching,
        };
        let said = connection.say(FromClient::Request(request));
        if said {
            if watching && !state.watching {
                // Nobody has listened for anything until now: how long
                // it has said nothing counts from here.
                locked(&connection.heard.said).heard = Instant::now();
            }
            state.watching = watching;
        } else {
            // The service does not read. Hanging up is what makes the
            // thread that looks after the line notice.
            (connection.hang_up)();
        }
        said
    }

    fn advance(&mut self, _now: f64) {}

    fn next_event(&mut self) -> Option<Event> {
        let mut state = locked(&self.shared.state);
        if let Some(last) = state.last_words.pop_front() {
            return Some(last);
        }
        match state.welcome.take() {
            Some((welcome, follows_a_crash)) => {
                self.follows_a_crash = follows_a_crash;
                Some(Event::Welcome(welcome))
            }
            None => state.connection.as_ref()?.next_event(),
        }
    }

    fn follows_a_crash(&self) -> bool {
        self.follows_a_crash
    }

    fn close(&mut self) {
        let mut state = locked(&self.shared.state);
        state.command = Some(Command::Close);
        let connection = state.connection.take();
        drop(state);
        self.shared.changed.notify_all();
        if let Some(connection) = connection {
            connection.finish(self.patience.farewell);
        }
    }

    fn line(&self) -> Line {
        locked(&self.shared.state).line.clone()
    }

    fn retry(&mut self) {
        let mut state = locked(&self.shared.state);
        if matches!(state.line, Line::Down(_)) && state.command.is_none() {
            state.command = Some(Command::Retry);
            state.line = Line::Connecting;
        }
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::attach::Reach;
    use crate::config::Config;
    use crate::host::memory::{self, Memory};
    use crate::host::{Host, Listener};
    use crate::proto::{AudioState, Delivery, Role, Status};
    use crate::server::testing::{PATIENCE, Raw, Service, Setup, eventually, impostor, welcome_in};
    use crate::server::{Ended, Limits};
    use crate::wire::{PROGRAM, Violation};

    fn hello(role: Role) -> Hello {
        Hello {
            protocol: PROTOCOL,
            program: PROGRAM.into(),
            role,
        }
    }

    /// Patience for what a test expects to happen: it comes within
    /// moments, and if the machine is busy, it is waited for. Only what
    /// is looked for again is looked for more often than a program would.
    fn patient() -> Patience {
        Patience {
            appear: PATIENCE,
            welcome: PATIENCE,
            again: Duration::from_millis(5),
            farewell: PATIENCE,
            quit: PATIENCE,
            silence: PATIENCE,
            ..Patience::default()
        }
    }

    /// Patience for what a test expects not to happen: it is given up
    /// soon. Only for a client whose every step runs into that end, or
    /// one whose service has nothing to do but answer: on a busy machine
    /// anything else can take longer than this.
    fn brief() -> Patience {
        Patience {
            appear: Duration::from_millis(400),
            welcome: Duration::from_millis(400),
            again: Duration::from_millis(5),
            quit: Duration::from_millis(400),
            silence: Duration::from_millis(200),
            ..Patience::default()
        }
    }

    /// What a window orders that knows of no service before.
    fn its_own() -> Order {
        Order::lasting(Lifetime::WithWindows)
    }

    fn connect(host: &Memory, role: Role) -> Result<(Connection, Welcome), Outage> {
        connect_with(host, role, &patient())
    }

    fn connect_with(
        host: &Memory,
        role: Role,
        patience: &Patience,
    ) -> Result<(Connection, Welcome), Outage> {
        establish(host, None, &hello(role), &its_own(), patience, &nobody())
    }

    fn warmer(warmth: f32) -> Config {
        let mut config = Config::default();
        config.macros.warmth = warmth;
        config
    }

    /// The services a launcher has started, and what each was ordered
    /// as.
    #[derive(Clone, Default)]
    struct Started {
        services: Arc<Mutex<Vec<Service>>>,
        asked: Arc<Mutex<Vec<Order>>>,
    }

    impl Started {
        fn count(&self) -> usize {
            locked(&self.asked).len()
        }

        /// Ends the services and waits until they have: only then is all
        /// written. To drop this does not do it, because the launcher of
        /// a window has it as well, on the thread that looks after the
        /// window's line, and that thread goes in its own time.
        fn end(self) {
            let services = std::mem::take(&mut *locked(&self.services));
            drop(services);
        }
    }

    /// A launcher that starts real services on `host`, the way the
    /// program does: one that finds the claim taken ends at once.
    fn launching(host: &Memory, started: &Started) -> Box<dyn Launcher> {
        let (host, started) = (host.clone(), started.clone());
        Box::new(memory::launcher(move |order| {
            locked(&started.asked).push(order.clone());
            let setup = Setup {
                lifetime: order.lifetime,
                path: order.config_file.as_ref().map(PathBuf::from),
                ..Setup::default()
            };
            locked(&started.services).extend(Service::start_with(&host, setup));
            Ok(memory::on_thread(|| {}))
        }))
    }

    fn remote(host: &Memory, launcher: Option<Box<dyn Launcher>>) -> Remote {
        remote_with(host, launcher, patient())
    }

    fn remote_with(
        host: &Memory,
        launcher: Option<Box<dyn Launcher>>,
        patience: Patience,
    ) -> Remote {
        Remote::new(
            host.clone(),
            launcher,
            hello(Role::Window),
            None,
            patience,
            nobody(),
        )
    }

    /// Waits for the line to be up and takes the welcome off it.
    #[track_caller]
    fn welcomed(link: &mut Remote) -> Welcome {
        welcome_in(eventually("a welcome", || link.next_event()))
    }

    #[track_caller]
    fn down(link: &Remote) -> Outage {
        eventually("the line to be down", || match link.line() {
            Line::Down(outage) => Some(outage),
            _ => None,
        })
    }

    #[track_caller]
    fn heard(link: &mut Remote, wanted: &Event) {
        eventually("a report", || {
            link.next_event().filter(|event| event == wanted)
        });
    }

    fn status(bypass: bool) -> Event {
        Event::Status(Status {
            audio: AudioState::Running,
            bypass,
            rate: 48_000,
            processed: None,
            reach: Reach::Every,
            tray: false,
        })
    }

    #[test]
    fn a_client_finds_the_service_that_runs() {
        let host = Memory::new();
        let _service = Service::start(&host);
        let (connection, welcome) = connect(&host, Role::Tool).unwrap();
        assert_eq!(welcome.service.windows, 0);
        assert_eq!(welcome.service.lifetime, Lifetime::Stays);
        assert_eq!(connection.closing(), None);
        assert!(!connection.ended());
        let (_window, welcome) = connect(&host, Role::Window).unwrap();
        assert_eq!(welcome.service.windows, 1);
    }

    #[test]
    fn without_a_service_and_without_a_way_to_start_one_there_is_none() {
        let host = Memory::new();
        assert_eq!(connect(&host, Role::Tool).err(), Some(Outage::NoService));
        host.listen_as_a_stranger();
        let _service = Service::start(&host);
        assert_eq!(connect(&host, Role::Tool).err(), Some(Outage::Stranger));
        assert_eq!(
            quit(&host, &hello(Role::Tool), &brief()),
            Err(Outage::Stranger)
        );
    }

    #[test]
    fn a_service_is_started_if_none_runs_and_waited_for() {
        let host = Memory::new();
        let started = Started::default();
        let launcher = launching(&host, &started);
        for lifetime in [Lifetime::WithWindows, Lifetime::Stays] {
            let outcome = establish(
                &host,
                Some(launcher.as_ref()),
                &hello(Role::Window),
                &Order::lasting(lifetime),
                &patient(),
                &nobody(),
            );
            let (_connection, welcome) = outcome.unwrap();
            // The one that runs is the one there is: it is not replaced
            // by one that goes on for longer.
            assert_eq!(welcome.service.lifetime, Lifetime::WithWindows);
        }
        assert_eq!(started.count(), 1);
    }

    #[test]
    fn a_service_that_cannot_be_started_is_said_to_be() {
        let host = Memory::new();
        // The system refuses.
        let refusing = memory::launcher(|_| Err("no such file".into()));
        let order = its_own();
        let window = hello(Role::Window);
        let outcome = establish(&host, Some(&refusing), &window, &order, &brief(), &nobody());
        assert_eq!(
            outcome.err(),
            Some(Outage::NotStarted(Some("no such file".into())))
        );

        // It starts and ends without ever listening, every time. What
        // ends the waiting is that it was tried often enough: each try
        // is waited for, however long the machine takes over it.
        let tries = Arc::new(AtomicUsize::new(0));
        let counted = tries.clone();
        let failing = memory::launcher(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(memory::on_thread(|| {}))
        });
        let patient = patient();
        let outcome = establish(&host, Some(&failing), &window, &order, &patient, &nobody());
        assert_eq!(outcome.err(), Some(Outage::NotStarted(None)));
        assert_eq!(tries.load(Ordering::SeqCst), 3);

        // It starts and never gets as far as listening: it is not
        // started a second time next to itself.
        let tries = Arc::new(AtomicUsize::new(0));
        let counted = tries.clone();
        let (release, held) = channel::<()>();
        let held = Mutex::new(Some(held));
        let hanging = memory::launcher(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            let held = locked(&held).take();
            Ok(memory::on_thread(move || {
                let _ = held.map(|held| held.recv());
            }))
        });
        let outcome = establish(&host, Some(&hanging), &window, &order, &brief(), &nobody());
        assert_eq!(outcome.err(), Some(Outage::NotStarted(None)));
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        drop(release);
    }

    #[test]
    fn two_windows_that_start_at_once_end_up_on_one_service() {
        let host = Memory::new();
        let started = Started::default();
        let windows: Vec<_> = (0..2)
            .map(|_| {
                let (host, started) = (host.clone(), started.clone());
                std::thread::spawn(move || {
                    let launcher = launching(&host, &started);
                    let window = hello(Role::Window);
                    establish(
                        &host,
                        Some(launcher.as_ref()),
                        &window,
                        &its_own(),
                        &patient(),
                        &nobody(),
                    )
                })
            })
            .collect();
        let welcomes: Vec<_> = windows
            .into_iter()
            .map(|window| window.join().unwrap().unwrap())
            .collect();
        // However many were started, one holds the claim, and both
        // windows are its clients.
        assert_eq!(locked(&started.services).len(), 1);
        let (_tool, welcome) = connect(&host, Role::Tool).unwrap();
        assert_eq!(welcome.service.windows, 2);
        drop(welcomes);
    }

    #[test]
    fn the_answer_to_a_hello_decides_what_becomes_of_the_line() {
        let refused = |reason, protocol| {
            FromService::Refused(Refused {
                reason,
                protocol,
                program: "0.0.9".into(),
                process: 77,
                lifetime: Lifetime::Stays,
                config_file: None,
            })
        };
        let answers = [
            (
                refused(Refusal::Protocol, 0),
                Outage::OtherVersion {
                    protocol: 0,
                    program: "0.0.9".into(),
                    process: 77,
                    lifetime: Lifetime::Stays,
                    config_file: None,
                },
            ),
            (refused(Refusal::Full, PROTOCOL), Outage::Full),
            (refused(Refusal::HelloFirst, PROTOCOL), Outage::Dropped),
            (refused(Refusal::Late, PROTOCOL), Outage::Dropped),
            (refused(Refusal::Unknown, PROTOCOL), Outage::Dropped),
            (FromService::Closing(Closing::Asked), Outage::Ended),
            (FromService::Closing(Closing::Signal), Outage::Ended),
            (
                FromService::Closing(Closing::Violation(Violation::Malformed)),
                Outage::Dropped,
            ),
            (FromService::Closing(Closing::Unknown), Outage::Dropped),
            // A report before the welcome.
            (FromService::Event(status(false)), Outage::Dropped),
        ];
        for (answer, outage) in answers {
            let host = Memory::new();
            let said = answer.clone();
            let service = impostor(&host, move |client| {
                assert_eq!(client.heard(), FromClient::Hello(hello(Role::Window)));
                client.answer(&said);
                // Until the client has made up its mind.
                let _ = client.line();
            });
            assert_eq!(
                connect(&host, Role::Window).err(),
                Some(outage),
                "{answer:?}"
            );
            service.join().unwrap();
        }

        // What is no line of the protocol, or too long to be one.
        for garbage in ["welcome!".to_owned(), "x".repeat(wire::MAX_LINE)] {
            let host = Memory::new();
            let service = impostor(&host, move |client| {
                client.say(&garbage);
                let _ = client.line();
            });
            assert_eq!(connect(&host, Role::Tool).err(), Some(Outage::Dropped));
            service.join().unwrap();
        }
        // Nothing at all, for longer than a welcome may take.
        let host = Memory::new();
        let service = impostor(&host, |client| {
            let _ = client.heard();
            let _ = client.line();
        });
        let waited = connect_with(&host, Role::Tool, &brief());
        assert_eq!(waited.err(), Some(Outage::Silent));
        service.join().unwrap();
        // Lines of a type that is not known are skipped on the way.
        let host = Memory::new();
        let service = impostor(&host, |client| {
            client.say("{\"type\":\"motd\",\"text\":\"hi\"}");
            client.answer(&FromService::Closing(Closing::Asked));
            let _ = client.line();
        });
        assert_eq!(connect(&host, Role::Tool).err(), Some(Outage::Ended));
        service.join().unwrap();
    }

    /// A line whose streams cannot be taken apart.
    struct Whole;

    impl Stream for Whole {
        fn split(self) -> std::io::Result<Halves> {
            Err(std::io::Error::other("no second handle"))
        }
    }

    /// A way to the service that leads to the given end.
    struct Leading(fn() -> Result<Whole, Dial>);

    impl Dialer for Leading {
        type Stream = Whole;

        fn dial(&self) -> Result<Whole, Dial> {
            (self.0)()
        }
    }

    #[test]
    fn what_the_system_refuses_is_passed_on_as_it_said_it() {
        let refused = |words: &str| {
            Outage::Fault(Fault::System {
                path: PathBuf::new(),
                words: words.into(),
            })
        };
        // A connection that is made and cannot be used.
        let unusable = Leading(|| Ok(Whole));
        let window = hello(Role::Window);
        let order = its_own();
        let outcome = establish(&unusable, None, &window, &order, &brief(), &nobody());
        assert_eq!(outcome.err(), Some(refused("no second handle")));
        // Nor can it be told anything without waiting: a stream that
        // does not say how goes without a word.
        Whole.turn_away(b"no room\n");
        assert_eq!(
            quit(&unusable, &window, &brief()),
            Err(refused("no second handle"))
        );

        // A place that cannot be got at.
        let closed = Leading(|| {
            Err(Dial::Fault(Fault::System {
                path: "/run/user/1/deinklang/service.sock".into(),
                words: "Permission denied".into(),
            }))
        });
        let fault = Outage::Fault(Fault::System {
            path: "/run/user/1/deinklang/service.sock".into(),
            words: "Permission denied".into(),
        });
        let outcome = establish(&closed, None, &window, &order, &brief(), &nobody());
        assert_eq!(outcome.err(), Some(fault.clone()));
        assert_eq!(quit(&closed, &window, &brief()), Err(fault.clone()));
        // A window says so and leaves it at that.
        let link = Remote::new(closed, None, window, None, brief(), nobody());
        assert_eq!(down(&link), fault);
    }

    #[test]
    fn a_service_that_gives_up_as_a_window_arrives_is_followed_by_the_next() {
        let host = Memory::new();
        // It welcomes the window, and has decided to end a moment before.
        let leaving = impostor(&host, |client| {
            let _ = client.heard();
            let mut welcome = Service::welcome_of_a_test();
            welcome.delivery = Delivery::Virtual {
                name: "Microphone of a service that leaves".into(),
            };
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            client.answer(&FromService::Closing(Closing::Unused));
        });
        let started = Started::default();
        let mut link = remote(&host, Some(launching(&host, &started)));
        eventually("the next service", || (started.count() == 1).then_some(()));
        leaving.join().unwrap();
        // Whichever welcome the window sees first, the last is of the
        // service that goes on, and nothing was said of a problem.
        eventually("the welcome of the next service", || {
            let next = Service::welcome_of_a_test().delivery;
            let of_the_next =
                |event: &Event| matches!(event, Event::Welcome(it) if it.delivery == next);
            link.next_event().filter(of_the_next)
        });
        assert_eq!(link.line(), Line::Up);
        // The one before ended in order: it has written what it knew.
        assert!(!link.follows_a_crash());
    }

    #[test]
    fn a_service_that_is_on_its_way_out_is_followed_by_the_next() {
        // It gives up for want of windows just as one arrives, or goes
        // without a word: what counts is what is there afterwards.
        for last_words in [Some(Closing::Unused), None] {
            let host = Memory::new();
            let leaving = impostor(&host, move |client| {
                let _ = client.heard();
                if let Some(closing) = last_words {
                    client.answer(&FromService::Closing(closing));
                }
            });
            let started = Started::default();
            let launcher = launching(&host, &started);
            let window = hello(Role::Window);
            let outcome = establish(
                &host,
                Some(launcher.as_ref()),
                &window,
                &its_own(),
                &patient(),
                &nobody(),
            );
            let (_connection, welcome) = outcome.unwrap();
            assert_eq!(welcome.service.windows, 1);
            leaving.join().unwrap();
            assert!(started.count() >= 1);
        }

        // Without anything that could follow, the line is lost.
        let host = Memory::new();
        let leaving = impostor(&host, |client| {
            let _ = client.heard();
        });
        let outcome = connect(&host, Role::Tool);
        leaving.join().unwrap();
        assert!(
            matches!(outcome, Err(Outage::Lost | Outage::NoService)),
            "{:?}",
            outcome.err()
        );
    }

    #[test]
    fn the_line_of_a_window_is_welcomed_first_and_carries_requests_and_reports() {
        let host = Memory::new();
        let service = Service::start(&host);
        let woken = Arc::new(AtomicUsize::new(0));
        let wake = {
            let woken = woken.clone();
            Arc::new(move || {
                woken.fetch_add(1, Ordering::SeqCst);
            })
        };
        let window = hello(Role::Window);
        let mut link = Remote::new(host.clone(), None, window, None, patient(), wake);
        let welcome = welcomed(&mut link);
        assert_eq!(link.line(), Line::Up);
        assert_eq!(welcome.service.windows, 1);
        // The window was told that there is something to look at.
        assert!(woken.load(Ordering::SeqCst) > 0);

        link.send(Request::SetBypass(true));
        heard(&mut link, &status(true));
        assert!(service.audio.script().bypass);
        // What somebody else does arrives as well.
        let (mut other, _) = Raw::welcomed(&host, Role::Window);
        other.ask(Request::SetConfig(Box::new(warmer(0.3))));
        let config = Event::Config {
            config: Box::new(warmer(0.3)),
            answered: 0,
        };
        heard(&mut link, &config);

        // The time is the service's own, and there is nothing to retry.
        link.advance(1.0);
        link.retry();
        assert_eq!(link.line(), Line::Up);
        link.close();
        eventually("the service to notice", || {
            let (_tool, welcome) = connect(&host, Role::Tool).ok()?;
            (welcome.service.windows == 1).then_some(())
        });
    }

    #[test]
    fn nothing_is_asked_of_a_service_whose_welcome_was_not_taken_yet() {
        let host = Memory::new();
        let service = Service::start(&host);
        let mut link = remote(&host, None);
        eventually("the line to be up", || {
            (link.line() == Line::Up).then_some(())
        });
        // The window has not looked yet, and asks as if nothing had
        // happened to its line. It is told that this went nowhere.
        assert!(!link.send(Request::SetBypass(true)));
        assert!(!link.send(Request::SetConfig(Box::new(warmer(0.9)))));
        welcomed(&mut link);
        // From here on it is heard, and its changes count from none.
        assert!(link.send(Request::SetConfig(Box::new(warmer(0.3)))));
        // Two lines are not in step with each other: the other window
        // speaks when the service has what this one said.
        eventually("the change to arrive", || {
            (service.audio.script().settings_changes == 1).then_some(())
        });
        let (mut other, _) = Raw::welcomed(&host, Role::Window);
        other.ask(Request::SetConfig(Box::new(warmer(0.5))));
        let config = Event::Config {
            config: Box::new(warmer(0.5)),
            answered: 1,
        };
        heard(&mut link, &config);
        assert!(!service.audio.script().bypass);
        assert_eq!(service.audio.script().settings_changes, 2);
    }

    #[test]
    fn what_was_asked_last_is_handed_over_before_the_line_is_closed() {
        // A line that takes little at a time.
        let host = Memory::with_pipes(64, Duration::from_secs(10));
        let service = Service::start(&host);
        let mut link = remote(&host, None);
        welcomed(&mut link);
        // The last frame of a window: a change, and the end.
        for warmth in [0.1, 0.2, 0.3] {
            link.send(Request::SetConfig(Box::new(warmer(warmth))));
        }
        link.close();
        // Everything was written when `close` came back. The service has
        // it as soon as it has read it.
        eventually("the last change to arrive", || {
            let settings = service.audio.script().settings;
            (settings == warmer(0.3).effective_settings()).then_some(())
        });
        // Nothing is said on a line that is closed.
        assert!(!link.send(Request::SetBypass(true)));
        assert_eq!(link.next_event(), None);
    }

    #[test]
    fn a_service_that_went_without_a_word_is_started_again_once() {
        let host = Memory::new();
        let started = Started::default();
        // The first is one that was started to stay.
        let first = Service::start(&host);
        let mut link = remote(&host, Some(launching(&host, &started)));
        assert!(!link.follows_a_crash());
        assert_eq!(welcomed(&mut link).service.lifetime, Lifetime::Stays);
        // The first line of a window follows nothing.
        assert!(!link.follows_a_crash());
        link.send(Request::SetBypass(true));
        heard(&mut link, &status(true));

        // It crashes. Nobody draws the window, and nobody has to: the
        // next one is there when somebody looks.
        host.kill();
        eventually("another service", || (started.count() == 1).then_some(()));
        let welcome = welcomed(&mut link);
        // Started the way the one before was: it stays.
        assert_eq!(*locked(&started.asked), [Order::lasting(Lifetime::Stays)]);
        assert_eq!(welcome.service.lifetime, Lifetime::Stays);
        // It knows nothing of what the first one was told, and the line
        // says how it came to be: the window may know more than it.
        assert!(welcome.service.untouched && !welcome.status.bypass);
        assert!(link.follows_a_crash());
        assert_eq!(link.line(), Line::Up);
        drop(first);

        // A second crash right after is not answered the same way: what
        // is wrong would be wrong again.
        host.kill();
        assert_eq!(down(&link), Outage::Lost);
        assert_eq!(started.count(), 1);
        assert_eq!(link.next_event(), None);

        // Asked to, the line tries again. What comes of that is a line
        // the user asked for, whenever that was: not one that took the
        // place of another by itself.
        assert!(link.follows_a_crash());
        link.retry();
        welcomed(&mut link);
        assert!(!link.follows_a_crash());
        assert_eq!(started.count(), 2);
    }

    #[test]
    fn the_next_service_is_started_on_the_file_of_the_one_before() {
        let directory = std::env::temp_dir();
        let name = |name: &str| {
            let name = format!("deinklang-client-test-{}-{name}", std::process::id());
            directory.join(name).display().to_string()
        };
        // A file with a name of its own, and one whose name is no text
        // and cannot be passed on as text: there the next service keeps
        // the file of its own choosing, and says so.
        let unreadable = name("\u{fffd}.toml");
        for (file, passed_on) in [(name("podcast.toml"), true), (unreadable, false)] {
            let host = Memory::new();
            let setup = Setup {
                path: Some(PathBuf::from(&file)),
                ..Setup::default()
            };
            let first = Service::start_with(&host, setup).unwrap();
            let started = Started::default();
            // A window that was not told which file to use.
            let mut link = remote(&host, Some(launching(&host, &started)));
            let welcome = welcomed(&mut link);
            assert_eq!(welcome.service.config_file.as_deref(), Some(&*file));

            host.kill();
            let welcome = welcomed(&mut link);
            let order = Order {
                lifetime: Lifetime::Stays,
                config_file: passed_on.then(|| file.clone()),
            };
            assert_eq!(*locked(&started.asked), std::slice::from_ref(&order));
            assert_eq!(welcome.service.config_file, order.config_file);
            // Nothing was changed, so nothing was written.
            drop((first, link));
            started.end();
            assert!(!std::path::Path::new(&file).exists());
        }
    }

    #[test]
    fn a_service_that_was_asked_to_end_is_not_started_again_unasked() {
        let host = Memory::new();
        let started = Started::default();
        let mut link = remote(&host, Some(launching(&host, &started)));
        welcomed(&mut link);
        assert_eq!(started.count(), 1);

        assert_eq!(quit(&host, &hello(Role::Tool), &patient()), Ok(Quit::Ended));
        assert_eq!(down(&link), Outage::Ended);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(started.count(), 1);
        assert_eq!(link.line(), Line::Down(Outage::Ended));

        link.retry();
        assert_ne!(link.line(), Line::Down(Outage::Ended));
        welcomed(&mut link);
        assert_eq!(started.count(), 2);
        // It ended in order, and the next one was asked for.
        assert!(!link.follows_a_crash());
    }

    #[test]
    fn what_a_service_said_last_is_heard_after_its_line_has_ended() {
        let saving_failed = || {
            let error = crate::config::Error {
                path: "/somewhere/config.toml".into(),
                fault: crate::config::Fault::System("No space left on device".into()),
            };
            Event::Notice(Some(crate::proto::Notice::NotSaved(error)))
        };
        let host = Memory::new();
        let (taken, welcome_taken) = channel::<()>();
        let last_words = saving_failed();
        let leaving = impostor(&host, move |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            let _ = welcome_taken.recv();
            // At its end it could not write what it had been told.
            client.answer(&FromService::Event(last_words));
            client.answer(&FromService::Closing(Closing::Asked));
        });
        let mut link = remote(&host, None);
        welcomed(&mut link);
        drop(taken);
        leaving.join().unwrap();
        // Nobody looked while the line went down. What it said last is
        // there all the same, once, when somebody does.
        assert_eq!(down(&link), Outage::Ended);
        assert_eq!(link.next_event(), Some(saving_failed()));
        assert_eq!(link.next_event(), None);

        // It comes before the welcome of the line that is next.
        let last_words = saving_failed();
        let (taken, welcome_taken) = channel::<()>();
        let leaving = impostor(&host, move |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            let _ = welcome_taken.recv();
            client.answer(&FromService::Event(last_words));
            client.answer(&FromService::Closing(Closing::Signal));
        });
        link.retry();
        welcomed(&mut link);
        drop(taken);
        leaving.join().unwrap();
        assert_eq!(down(&link), Outage::Ended);
        let _next = Service::start(&host);
        link.retry();
        eventually("the next line", || (link.line() == Line::Up).then_some(()));
        assert_eq!(link.next_event(), Some(saving_failed()));
        assert!(matches!(link.next_event(), Some(Event::Welcome(_))));
    }

    #[test]
    fn a_service_that_closes_the_line_for_a_breach_is_not_started_again() {
        let host = Memory::new();
        let service = impostor(&host, |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            client.answer(&FromService::Event(status(true)));
            client.answer(&FromService::Closing(Closing::Violation(
                Violation::Unusable,
            )));
        });
        let started = Started::default();
        let mut link = remote(&host, Some(launching(&host, &started)));
        assert_eq!(down(&link), Outage::Dropped);
        service.join().unwrap();
        assert_eq!(started.count(), 0);
        // The welcome of a line that is gone is not handed out, and
        // neither is what came after it: nobody knows what it is about.
        assert_eq!(link.next_event(), None);
    }

    #[test]
    fn an_older_service_is_ended_and_replaced_when_asked_and_a_newer_one_is_left_alone() {
        let other_version = |protocol: u32, to_be_asked: bool| {
            move |client: &mut Raw| {
                let _ = client.heard();
                client.answer(&FromService::Refused(Refused {
                    reason: Refusal::Protocol,
                    protocol,
                    program: "0.0.9".into(),
                    process: 77,
                    lifetime: Lifetime::Stays,
                    config_file: None,
                }));
                // Whether it is asked to end, before the client goes.
                let asked = client.line().is_some_and(|line| {
                    wire::decode_client(&line) == Ok(FromClient::Request(Request::Quit))
                });
                assert_eq!(asked, to_be_asked);
            }
        };
        let outage = |protocol| Outage::OtherVersion {
            protocol,
            program: "0.0.9".into(),
            process: 77,
            lifetime: Lifetime::Stays,
            config_file: None,
        };

        // An older one: the window says so. Asked to, it ends that one
        // and starts its own, which goes on the way the old one did.
        let host = Memory::new();
        let old = impostor(&host, other_version(0, false));
        let started = Started::default();
        let mut link = remote(&host, Some(launching(&host, &started)));
        assert_eq!(down(&link), outage(0));
        old.join().unwrap();
        let old = impostor(&host, other_version(0, true));
        link.retry();
        let welcome = welcomed(&mut link);
        old.join().unwrap();
        assert_eq!(welcome.service.lifetime, Lifetime::Stays);
        assert_eq!(*locked(&started.asked), [Order::lasting(Lifetime::Stays)]);

        // A newer one is what the user has installed since. Trying again
        // is asking again, and nothing else.
        let host = Memory::new();
        let newer = impostor(&host, other_version(PROTOCOL + 1, false));
        let started = Started::default();
        let mut link = remote(&host, Some(launching(&host, &started)));
        assert_eq!(down(&link), outage(PROTOCOL + 1));
        newer.join().unwrap();
        let newer = impostor(&host, other_version(PROTOCOL + 1, false));
        link.retry();
        eventually("the second try", || newer.is_finished().then_some(()));
        newer.join().unwrap();
        assert_eq!(down(&link), outage(PROTOCOL + 1));
        assert_eq!(started.count(), 0);
    }

    #[test]
    fn an_older_service_is_replaced_by_one_on_the_same_file_if_it_says_which() {
        let podcast = std::env::temp_dir().join("deinklang-client-test-older.toml");
        let podcast = podcast.display().to_string();
        let unreadable = "/home/anna/\u{fffd}.toml".to_owned();
        let own = std::env::temp_dir().join("deinklang-client-test-own.toml");
        let own = own.display().to_string();
        for (theirs, told, ordered) in [
            (Some(&podcast), None, Some(&podcast)),
            // One that does not say, or whose file has a name that is no
            // text: then the next one chooses.
            (None, None, None),
            (Some(&unreadable), None, None),
            // What the window was told counts for more.
            (Some(&podcast), Some(&own), Some(&own)),
        ] {
            let host = Memory::new();
            let refused = Refused {
                reason: Refusal::Protocol,
                protocol: PROTOCOL - 1,
                program: "0.0.9".into(),
                process: 77,
                lifetime: Lifetime::Stays,
                config_file: theirs.cloned(),
            };
            let answer = FromService::Refused(refused);
            let older = move |client: &mut Raw| {
                let _ = client.heard();
                client.answer(&answer);
                let _ = client.line();
            };
            let old = impostor(&host, older.clone());
            let started = Started::default();
            let mut link = Remote::new(
                host.clone(),
                Some(launching(&host, &started)),
                hello(Role::Window),
                told.cloned(),
                patient(),
                nobody(),
            );
            down(&link);
            old.join().unwrap();
            let old = impostor(&host, older);
            link.retry();
            let welcome = welcomed(&mut link);
            old.join().unwrap();
            assert_eq!(welcome.service.config_file.as_ref(), ordered);
            let order = Order {
                lifetime: Lifetime::Stays,
                config_file: ordered.cloned(),
            };
            assert_eq!(*locked(&started.asked), [order]);
        }
    }

    #[test]
    fn a_window_and_a_service_of_the_first_protocol_are_told_apart_by_their_numbers() {
        // What a service of protocol 1 says to a window of this one, as
        // it said it.
        let host = Memory::new();
        let old = impostor(&host, |client| {
            let _ = client.heard();
            client.say(
                "{\"type\":\"refused\",\"reason\":\"protocol\",\"protocol\":1,\
                 \"program\":\"0.1.0\",\"process\":77,\"lifetime\":\"stays\"}",
            );
            let _ = client.line();
        });
        let first = Outage::OtherVersion {
            protocol: 1,
            program: "0.1.0".into(),
            process: 77,
            lifetime: Lifetime::Stays,
            config_file: None,
        };
        assert_eq!(connect(&host, Role::Window).err(), Some(first));
        old.join().unwrap();

        // And what a service of this one says to a window of protocol 1.
        let host = Memory::new();
        let _service = Service::start(&host);
        let mut window = Raw::dial(&host);
        window.say("{\"type\":\"hello\",\"protocol\":1,\"program\":\"0.1.0\",\"role\":\"window\"}");
        let refused = FromService::Refused(Refused {
            reason: Refusal::Protocol,
            protocol: PROTOCOL,
            program: PROGRAM.into(),
            process: std::process::id(),
            lifetime: Lifetime::Stays,
            config_file: None,
        });
        assert_eq!(window.hear(), refused);
    }

    #[test]
    fn an_older_service_that_does_not_end_when_asked_is_not_replaced() {
        let host = Memory::new();
        let (release, held) = channel::<()>();
        let stubborn = impostor(&host, move |client| {
            let _ = client.heard();
            client.answer(&FromService::Refused(Refused {
                reason: Refusal::Protocol,
                protocol: 0,
                program: "0.0.9".into(),
                process: 77,
                lifetime: Lifetime::WithWindows,
                config_file: None,
            }));
            let _ = held.recv();
        });
        assert_eq!(
            quit(&host, &hello(Role::Tool), &brief()),
            Err(Outage::NotEnded)
        );
        drop(release);
        stubborn.join().unwrap();
    }

    #[test]
    fn a_service_that_keeps_another_configuration_file_is_not_the_one_asked_for() {
        let host = Memory::new();
        let path = std::env::temp_dir().join("deinklang-client-test-unwritten.toml");
        let file = path.display().to_string();
        let setup = Setup {
            path: Some(path),
            ..Setup::default()
        };
        let _service = Service::start_with(&host, setup).unwrap();
        let line = |wanted: Option<&str>| {
            let wanted = wanted.map(str::to_owned);
            Remote::new(
                host.clone(),
                None,
                hello(Role::Window),
                wanted,
                patient(),
                nobody(),
            )
        };
        // The one it has, or none in particular.
        welcomed(&mut line(Some(&file)));
        welcomed(&mut line(None));
        let other = line(Some("/elsewhere/config.toml"));
        assert_eq!(down(&other), Outage::OtherConfiguration(file));
        assert!(!other.shared.closed());
    }

    #[test]
    fn a_window_that_does_not_look_piles_nothing_up() {
        let host = Memory::new();
        let service = Service::start(&host);
        let mut link = remote(&host, None);
        welcomed(&mut link);
        link.send(Request::Watch(true));
        // The displays are reported thirty times a second. Nobody takes
        // them for a while, and other things happen too.
        let meters_before = service.audio.script().meter_readings;
        let (mut other, _) = Raw::welcomed(&host, Role::Window);
        for round in 0..20 {
            other.ask(Request::SetBypass(round % 2 == 0));
            other.ask(Request::SetConfig(Box::new(warmer(0.01 * round as f32))));
        }
        eventually("many moments of the displays", || {
            (service.audio.script().meter_readings > meters_before + 10).then_some(())
        });
        heard(&mut link, &status(false));
        let waiting: Vec<Event> = std::iter::from_fn(|| link.next_event()).collect();
        assert!(waiting.len() <= 4, "{}", waiting.len());
    }

    #[test]
    fn a_service_that_is_watched_and_says_nothing_is_taken_for_stuck() {
        let host = Memory::new();
        let (release, held) = channel::<()>();
        let stuck = impostor(&host, move |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            let _ = held.recv();
        });
        // A line that does not wait long for one that is watched.
        let silence = Duration::from_millis(200);
        let patience = Patience {
            silence,
            ..patient()
        };
        let mut link = remote_with(&host, None, patience);
        welcomed(&mut link);
        // While nobody watches, silence means nothing.
        std::thread::sleep(silence * 2);
        assert_eq!(link.line(), Line::Up);
        link.send(Request::Watch(true));
        assert_eq!(down(&link), Outage::Silent);
        drop(release);
        stuck.join().unwrap();
    }

    #[test]
    fn a_service_that_is_watched_again_is_not_blamed_for_its_silence_before() {
        let host = Memory::new();
        let (release, held) = channel::<()>();
        let quiet = impostor(&host, move |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            let _ = held.recv();
        });
        let mut link = remote(&host, None);
        welcomed(&mut link);
        let counts_from = |link: &Remote| {
            let state = locked(&link.shared.state);
            let connection = state.connection.as_ref().expect("a line that is up");
            locked(&connection.heard.said).heard
        };
        // A window that was not seen for a while had no reports to
        // expect. The time it waits for one starts when it asks.
        let heard = counts_from(&link);
        assert!(link.send(Request::Watch(true)));
        let asked = counts_from(&link);
        assert!(asked > heard);
        // Asking again does not excuse the service any longer.
        assert!(link.send(Request::Watch(true)));
        assert_eq!(counts_from(&link), asked);
        assert!(link.send(Request::Watch(false)));
        assert!(link.send(Request::Watch(true)));
        assert!(counts_from(&link) > asked);
        drop(release);
        quiet.join().unwrap();
    }

    #[test]
    fn a_service_that_has_said_that_it_ends_is_told_nothing_more() {
        let host = Memory::new();
        let (release, held) = channel::<()>();
        let leaving = impostor(&host, move |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            client.answer(&FromService::Closing(Closing::Asked));
            let _ = held.recv();
        });
        let mut link = remote(&host, None);
        welcomed(&mut link);
        // Whoever has something to tell keeps it for the next one, also
        // while the line is still there.
        eventually("the service's word to arrive", || {
            (!link.send(Request::SetBypass(true))).then_some(())
        });
        assert_eq!(link.line(), Line::Up);
        drop(release);
        assert_eq!(down(&link), Outage::Ended);
        leaving.join().unwrap();
    }

    #[test]
    fn nothing_is_told_to_a_line_that_has_ended_and_was_not_cleared_away_yet() {
        let host = Memory::new();
        let _service = Service::start(&host);
        let (connection, _) = connect(&host, Role::Window).unwrap();
        // The service goes without a word. The thread that looks after a
        // line takes a moment to notice: here there is none, so that this
        // moment lasts.
        host.kill();
        assert!(connection.wait_for_the_end(Instant::now() + PATIENCE));
        assert_eq!(connection.closing(), None);
        let state = State {
            line: Line::Up,
            connection: Some(connection),
            welcome: None,
            last_words: VecDeque::new(),
            command: None,
            watching: false,
        };
        let mut link = Remote {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                changed: Condvar::new(),
                wake: nobody(),
            }),
            patience: patient(),
            follows_a_crash: false,
        };
        // What is set in that moment is not taken for told.
        assert!(!link.send(Request::SetBypass(true)));
        assert_eq!(link.line(), Line::Up);
    }

    #[test]
    fn a_service_that_does_not_read_is_taken_for_gone() {
        // A line that holds next to nothing, to a service that reads
        // nothing after the hello. A write waits as long as it takes:
        // the welcome is read however busy the machine, and what tells
        // the client that nobody reads is that it cannot say any more.
        let host = Memory::with_pipes(256, PATIENCE);
        let (release, held) = channel::<()>();
        let deaf = impostor(&host, move |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            let _ = held.recv();
        });
        let mut link = remote(&host, None);
        welcomed(&mut link);
        for _ in 0..600 {
            link.send(Request::RestartAudio);
        }
        // The line is given up, and looked for anew.
        eventually("the line to be given up", || {
            (link.line() != Line::Up).then_some(())
        });
        // By then nobody is there who would answer, and there is nothing
        // to start somebody with.
        drop(release);
        deaf.join().unwrap();
        let outage = down(&link);
        assert!(
            matches!(outage, Outage::NoService | Outage::Lost),
            "{outage:?}"
        );
    }

    #[test]
    fn the_service_can_be_asked_to_end_and_is_waited_for() {
        let host = Memory::new();
        let tool = hello(Role::Tool);
        assert_eq!(quit(&host, &tool, &patient()), Ok(Quit::Nobody));
        let service = Service::start(&host);
        assert_eq!(quit(&host, &tool, &patient()), Ok(Quit::Ended));
        assert!(!host.claimed());
        assert_eq!(service.ended().0, Ended::Asked);

        // One that has no room for another client takes this all the
        // same, as long as it has room to listen; and so does one of
        // another version.
        let limits = Limits {
            clients: 0,
            ..Limits::default()
        };
        let setup = Setup {
            limits,
            ..Setup::default()
        };
        let full = Service::start_with(&host, setup).unwrap();
        assert_eq!(connect(&host, Role::Tool).err(), Some(Outage::Full));
        assert_eq!(quit(&host, &tool, &patient()), Ok(Quit::Ended));
        assert_eq!(full.ended().0, Ended::Asked);
        let service = Service::start(&host);
        let newer = Hello {
            protocol: PROTOCOL + 7,
            ..tool.clone()
        };
        assert_eq!(quit(&host, &newer, &patient()), Ok(Quit::Ended));
        assert_eq!(service.ended().0, Ended::Asked);

        // One that is just ending anyway has ended when this returns:
        // it says so and hangs up, or it leaves without a word and
        // nobody answers in its place any more.
        for last_words in [Some(Closing::Signal), None] {
            let leaving = impostor(&host, move |client| {
                let _ = client.heard();
                if let Some(closing) = last_words {
                    client.answer(&FromService::Closing(closing));
                }
            });
            assert_eq!(quit(&host, &tool, &patient()), Ok(Quit::Ended));
            leaving.join().unwrap();
        }
        // One that answers the request with something that is no line
        // of the protocol has not said that it ends.
        let odd = impostor(&host, |client| {
            let _ = client.heard();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            assert_eq!(client.heard(), FromClient::Request(Request::Quit));
            client.say("what?");
        });
        assert_eq!(quit(&host, &tool, &patient()), Err(Outage::Dropped));
        odd.join().unwrap();
        // What cannot be talked to cannot be asked: one that says
        // nothing, and one that says something no service says to a
        // hello, or not for any reason that leaves it open to a request.
        let too_late = FromService::Refused(Refused {
            reason: Refusal::Late,
            protocol: PROTOCOL,
            program: PROGRAM.into(),
            process: 4711,
            lifetime: Lifetime::Stays,
            config_file: None,
        });
        let answers: [(Option<FromService>, Outage); 4] = [
            (None, Outage::Silent),
            (Some(too_late), Outage::Dropped),
            (
                Some(FromService::Closing(Closing::Unknown)),
                Outage::Dropped,
            ),
            (Some(FromService::Event(status(false))), Outage::Dropped),
        ];
        for (answer, outage) in answers {
            let odd = impostor(&host, move |client| {
                let _ = client.heard();
                if let Some(answer) = &answer {
                    client.answer(answer);
                }
                let _ = client.line();
            });
            // Only the one that says nothing is given up on soon.
            let patience = if outage == Outage::Silent {
                brief()
            } else {
                patient()
            };
            assert_eq!(quit(&host, &tool, &patience), Err(outage));
            odd.join().unwrap();
        }
    }

    #[test]
    fn a_service_whose_places_are_all_taken_is_said_to_be_full_and_not_to_have_ended() {
        let host = Memory::new();
        let tool = hello(Role::Tool);
        // Room for one client and for one more that has not said hello
        // yet, neither of whom is given up on while this test runs.
        let limits = Limits {
            clients: 1,
            waiting: 1,
            hello: PATIENCE * 100,
            refused: PATIENCE * 100,
            ..Limits::default()
        };
        let setup = Setup {
            limits,
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let (mut client, _) = Raw::welcomed(&host, Role::Window);
        let idle = Raw::dial(&host);

        // Whoever comes now is turned away, and told why: a command
        // that looks in, a window, and one that wants it to end. Every
        // try of that one ends the same way, however long the answer
        // takes, so it is not given long to go on trying.
        let impatient = Patience {
            quit: Duration::from_millis(400),
            ..patient()
        };
        assert_eq!(connect(&host, Role::Tool).err(), Some(Outage::Full));
        let window = remote(&host, None);
        assert_eq!(down(&window), Outage::Full);
        assert_eq!(quit(&host, &tool, &impatient), Err(Outage::Full));
        // It has not ended, and goes on for the client it has.
        assert!(!service.has_ended() && host.claimed());
        client.ask(Request::SetBypass(true));
        assert_eq!(client.hear(), FromService::Event(status(true)));

        // Once there is room to listen to it, asking again gets through:
        // as soon as the service has noticed, which is waited for.
        drop(idle);
        assert_eq!(quit(&host, &tool, &patient()), Ok(Quit::Ended));
        assert_eq!(client.rest(), [FromService::Closing(Closing::Asked)]);
        assert_eq!(service.ended().0, Ended::Asked);

        // Something that hangs up on everybody without a word, and
        // stays: whatever is wrong with it, it has not ended.
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let close = listener.closer();
        let rude = std::thread::spawn(move || {
            while let Ok(stream) = listener.accept() {
                drop(stream);
            }
            drop(claim);
        });
        assert_eq!(quit(&host, &tool, &impatient), Err(Outage::Full));
        assert!(host.claimed());
        close();
        rude.join().unwrap();
    }

    #[test]
    fn a_window_that_goes_while_its_line_is_coming_up_gets_none() {
        let host = Memory::new();
        let (release, held) = channel::<()>();
        let (greeted, hello_heard) = channel::<()>();
        // A service that takes its time with the welcome.
        let slow = impostor(&host, move |client| {
            let _ = client.heard();
            let _ = greeted.send(());
            let _ = held.recv();
            let welcome = Service::welcome_of_a_test();
            client.answer(&FromService::Event(Event::Welcome(Box::new(welcome))));
            let _ = client.line();
        });
        let mut link = remote(&host, None);
        assert_eq!(link.line(), Line::Connecting);
        // Nothing is handed on while the line is not up.
        assert!(!link.send(Request::SetBypass(true)));
        assert_eq!(link.next_event(), None);
        hello_heard.recv().unwrap();
        link.close();
        release.send(()).unwrap();
        slow.join().unwrap();
        assert_eq!(link.next_event(), None);
        assert_eq!(link.line(), Line::Connecting);

        // One that goes before its line has even looked for a service
        // leaves nothing behind that would.
        let host = Memory::new();
        let mut link = remote(&host, None);
        link.close();
        assert_eq!(link.next_event(), None);
    }
}
