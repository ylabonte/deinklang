//! The service's loop: a [`Hub`] behind a [`Listener`].
//!
//! One thread, the caller's, owns the hub and does everything that changes
//! it. Around it, a thread accepts connections, and each connection has a
//! thread that reads lines and one that writes them. The readers decode,
//! so the loop only moves typed values; the writers empty a mailbox that
//! keeps the newest of each kind of report ([`crate::mailbox`]), so the
//! loop never waits for a client. Nothing here knows what a connection is
//! made of: that is the platform's part ([`crate::host`]).
//!
//! What a client can do to the service is bounded by construction: a line
//! has a largest length, the connections have a largest number (those
//! that have not said hello yet included), what waits for a client is one
//! report of each kind, and what clients say waits in a queue of fixed
//! length that makes those wait who say too much. A connection beyond
//! that number is told that there is no room and closed, by the loop
//! itself and without waiting: so whoever asks can tell a service that
//! is full from one that has gone.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::audio::{Audio, Leaving};
use crate::host::{Halves, Listener, Stream};
use crate::hub::{ClientId, Ending, Hub};
use crate::mailbox::Latest;
use crate::proto::{Event, Notice, Request};
use crate::wire::{
    self, Closing, FromClient, FromService, Lines, Next, PROGRAM, PROTOCOL, Refusal, Refused,
    Violation,
};

/// How much the service takes on.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How many clients are served at a time.
    pub clients: usize,
    /// How many connections more may be saying hello, or goodbye.
    pub waiting: usize,
    /// How long a connection has to say hello.
    pub hello: Duration,
    /// How long one that was refused, because it speaks another protocol
    /// or there is no room for another client, has to say `quit`.
    pub refused: Duration,
    /// How long the last lines to the clients may take when the service
    /// ends.
    pub farewell: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            clients: 16,
            waiting: 8,
            hello: Duration::from_secs(5),
            refused: Duration::from_secs(5),
            farewell: Duration::from_millis(500),
        }
    }
}

/// Why the service ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// A client asked it to.
    Asked,
    /// The system or the user told the process to.
    Signal,
    /// Its last window has gone.
    Unused,
    /// Its last window has gone, and the user has set that this ends the
    /// program.
    Closed,
}

impl From<Ended> for Leaving {
    fn from(ended: Ended) -> Self {
        match ended {
            Ended::Asked | Ended::Closed => Self::Asked,
            Ended::Signal | Ended::Unused => Self::SessionEnds,
        }
    }
}

/// What the service has to say for itself while it runs, for whoever
/// keeps its log.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// It listens.
    Started,
    /// A problem with saving came up, or is gone. Nobody may be connected
    /// who would show it.
    Notice(Option<Notice>),
    Ending(Ended),
}

/// The request to end, which reaches the loop past everything that waits
/// in front of it.
#[derive(Clone, Default)]
pub struct Stop(Arc<StopState>);

#[derive(Default)]
struct StopState {
    asked: AtomicBool,
    /// Wakes the loop, while there is one.
    wake: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl Stop {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the service to end. It does, after what it is doing right
    /// now.
    pub fn ask(&self) {
        self.0.asked.store(true, Ordering::SeqCst);
        let wake = self.0.wake.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(wake) = wake.as_ref() {
            wake();
        }
    }

    pub fn asked(&self) -> bool {
        self.0.asked.load(Ordering::SeqCst)
    }

    fn wake_with(&self, wake: Option<Box<dyn Fn() + Send>>) {
        *self.0.wake.lock().unwrap_or_else(PoisonError::into_inner) = wake;
    }

    /// Whether there is a loop that asking would wake.
    #[cfg(test)]
    fn wakes_a_loop(&self) -> bool {
        let wake = self.0.wake.lock().unwrap_or_else(PoisonError::into_inner);
        wake.is_some()
    }
}

/// How many inputs wait for the loop at the most. Whoever has another
/// waits with it: a client that says too much, and the thread that
/// accepts when more arrive than are taken in.
const QUEUE: usize = 64;

/// What reaches the loop.
enum Input<S> {
    Arrived(S),
    Said(u64, FromClient),
    Violated(u64, Violation),
    Gone(u64),
    /// Nothing, but a reason to look up.
    Wake,
}

/// How far a connection has come.
enum Phase {
    /// It has not said hello yet.
    Awaiting,
    /// It is no client: it speaks another protocol, or there is no room
    /// for another client. It may still say `quit`.
    Refused,
    Greeted(ClientId),
}

struct Connection {
    phase: Phase,
    mailbox: Arc<Latest<FromService>>,
    hang_up: Arc<dyn Fn() + Send + Sync>,
    /// When it is given up on, while it is not a client.
    deadline: Option<Instant>,
}

/// Counts the threads that write, so that the end can wait for them.
#[derive(Default)]
struct Writers {
    at_work: Mutex<usize>,
    changed: Condvar,
}

impl Writers {
    /// Waits until none is at work, at the longest for `patience`.
    fn wait(&self, patience: Duration) {
        let at_work = self.at_work.lock().unwrap_or_else(PoisonError::into_inner);
        let done = self
            .changed
            .wait_timeout_while(at_work, patience, |at_work| *at_work > 0);
        drop(done);
    }
}

/// A thread that writes, for as long as this exists.
struct AtWork(Arc<Writers>);

impl AtWork {
    fn new(writers: &Arc<Writers>) -> Self {
        let mut at_work = writers
            .at_work
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *at_work += 1;
        Self(writers.clone())
    }
}

impl Drop for AtWork {
    fn drop(&mut self) {
        let mut at_work = self
            .0
            .at_work
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *at_work -= 1;
        self.0.changed.notify_all();
    }
}

/// The threads of one connection. Nothing if the system has no thread
/// left for it: then it is hung up on.
fn attend<S: Stream>(
    id: u64,
    stream: S,
    inbox: &SyncSender<Input<S>>,
    writers: &Arc<Writers>,
) -> Option<Connection> {
    let Halves {
        reader,
        mut writer,
        hang_up,
    } = stream.split().ok()?;
    let hang_up: Arc<dyn Fn() + Send + Sync> = Arc::from(hang_up);
    let mailbox = Arc::new(Latest::new());

    let reading = {
        let inbox = inbox.clone();
        move || {
            let mut lines = Lines::new(reader);
            let last = loop {
                match lines.read() {
                    Next::Line(line) => match wire::decode_client(&line) {
                        Ok(FromClient::Unknown) => {}
                        // Waits while the loop is behind, which slows
                        // down whoever says so much and nobody else.
                        Ok(said) => {
                            if inbox.send(Input::Said(id, said)).is_err() {
                                return;
                            }
                        }
                        Err(violation) => break Input::Violated(id, violation),
                    },
                    Next::TooLong => break Input::Violated(id, Violation::TooLong),
                    Next::End => break Input::Gone(id),
                }
            };
            let _ = inbox.send(last);
        }
    };
    let writing = {
        let (mailbox, hang_up) = (mailbox.clone(), hang_up.clone());
        let at_work = AtWork::new(writers);
        move || {
            // Until the mailbox is closed and empty, or the client does
            // not take what it is sent.
            while let Some(said) = mailbox.take(None) {
                if writer.write_all(&wire::encode_service(&said)).is_err() {
                    break;
                }
            }
            hang_up();
            drop(at_work);
        }
    };
    let builder = |part: &str| std::thread::Builder::new().name(format!("deinklang-{part}-{id}"));
    let started = builder("read").spawn(reading);
    let started = started.and_then(|_| builder("write").spawn(writing));
    if started.is_err() {
        // No thread to be had. One that reads, if that one is there,
        // ends with the line.
        hang_up();
    }
    started.ok().map(|_| Connection {
        phase: Phase::Awaiting,
        mailbox,
        hang_up,
        deadline: None,
    })
}

/// What wakes the loop for a request to end, so that it ends at once and
/// not with its next tick, which can be a second away.
fn waking<S: Send + 'static>(inbox: &SyncSender<Input<S>>) -> Box<dyn Fn() + Send> {
    let inbox = inbox.clone();
    Box::new(move || {
        // If the queue is full, the loop is at work and looks at the
        // request before it takes the next input.
        let _ = inbox.try_send(Input::Wake);
    })
}

/// The answer to a hello that is not welcome.
fn refused<A: Audio>(hub: &Hub<A>, reason: Refusal) -> FromService {
    FromService::Refused(Refused {
        reason,
        protocol: PROTOCOL,
        program: PROGRAM.to_owned(),
        process: std::process::id(),
        lifetime: hub.lifetime(),
        config_file: hub.config_file().map(str::to_owned),
    })
}

/// Runs the service until it is to end, and says why it did.
///
/// `claim` is what makes this the one service of its user; it is given
/// back after the listener is closed, the configuration saved and the
/// microphone let go of, and before the clients are hung up on. So for a
/// client the end of its line means that the next service can start.
pub fn serve<A: Audio, L: Listener, C>(
    mut hub: Hub<A>,
    listener: L,
    claim: C,
    stop: &Stop,
    limits: Limits,
    note: &mut dyn FnMut(Note),
) -> std::io::Result<Ended> {
    let (inbox, inputs) = sync_channel::<Input<L::Stream>>(QUEUE);
    let close = listener.closer();
    let accepting = {
        let inbox = inbox.clone();
        let accept = move || {
            // Until nobody listens, or nobody is there to hand them to.
            while let Ok(stream) = listener.accept()
                && inbox.send(Input::Arrived(stream)).is_ok()
            {}
            // The listener goes here, and with it what it put in place.
        };
        let builder = std::thread::Builder::new().name("deinklang-accept".into());
        builder.spawn(accept)?
    };
    stop.wake_with(Some(waking(&inbox)));

    let writers = Arc::new(Writers::default());
    let mut connections: BTreeMap<u64, Connection> = BTreeMap::new();
    let mut next_connection = 0_u64;
    let started = Instant::now();
    let mut next_tick = started;
    let mut noticed: Option<Notice> = None;
    note(Note::Started);

    let ended = loop {
        // Looked at before every input, so that it is not held up by
        // whatever waits in the queue.
        if stop.asked() {
            break Ended::Signal;
        }
        match hub.ending() {
            Some(Ending::Asked) => break Ended::Asked,
            Some(Ending::Unused) => break Ended::Unused,
            Some(Ending::Closed) => break Ended::Closed,
            None => {}
        }

        let deadlines = connections.values().filter_map(|c| c.deadline);
        let wake_at = deadlines.fold(next_tick, Instant::min);
        let patience = wake_at.saturating_duration_since(Instant::now());
        match inputs.recv_timeout(patience).ok() {
            Some(Input::Arrived(stream)) => {
                let id = next_connection;
                next_connection += 1;
                if connections.len() >= limits.clients + limits.waiting {
                    // More than this many at a time are not attended to,
                    // not even for a `quit`. It is told so, because the
                    // end of a line without a word is what a service
                    // leaves that has gone, and this one has not.
                    let full = wire::encode_service(&refused(&hub, Refusal::Full));
                    stream.turn_away(&full);
                } else {
                    // None if the system has no thread left for it.
                    let attended = attend(id, stream, &inbox, &writers);
                    connections.extend(attended.map(|mut connection| {
                        connection.deadline = Some(Instant::now() + limits.hello);
                        (id, connection)
                    }));
                }
            }
            Some(Input::Said(id, said)) => {
                let is_client = |c: &Connection| matches!(c.phase, Phase::Greeted(_));
                let clients = connections.values().filter(|c| is_client(c)).count();
                // How it is let go of, if it is.
                let mut goodbye = None;
                if let Some(connection) = connections.get_mut(&id) {
                    match (&connection.phase, said) {
                        (Phase::Awaiting, FromClient::Hello(hello)) => {
                            if hello.protocol != PROTOCOL {
                                connection.mailbox.put(refused(&hub, Refusal::Protocol));
                                connection.phase = Phase::Refused;
                                connection.deadline = Some(Instant::now() + limits.refused);
                            } else if clients >= limits.clients {
                                connection.mailbox.put(refused(&hub, Refusal::Full));
                                connection.phase = Phase::Refused;
                                connection.deadline = Some(Instant::now() + limits.refused);
                            } else {
                                connection.phase = Phase::Greeted(hub.connect(hello.role));
                                connection.deadline = None;
                            }
                        }
                        (Phase::Awaiting, _) => {
                            goodbye = Some(Parting::Told(refused(&hub, Refusal::HelloFirst)));
                        }
                        // Whatever version it is: it can end the service.
                        (Phase::Refused, FromClient::Request(Request::Quit)) => hub.quit(),
                        // Anything else ends the conversation. Its refusal
                        // may still be on its way: a client need not wait
                        // for the answer to its hello before it goes on,
                        // and is told what it is talking to all the same.
                        (Phase::Refused, _) => goodbye = Some(Parting::Heard),
                        (Phase::Greeted(client), FromClient::Request(request)) => {
                            hub.handle(*client, request);
                        }
                        // A second hello is no line of the protocol.
                        (Phase::Greeted(_), _) => {
                            let breach = Closing::Violation(Violation::Malformed);
                            goodbye = Some(Parting::Told(FromService::Closing(breach)));
                        }
                    }
                }
                if let Some(parting) = goodbye {
                    finish(&mut connections, &mut hub, id, parting);
                }
            }
            Some(Input::Violated(id, violation)) => {
                let closing = FromService::Closing(Closing::Violation(violation));
                finish(&mut connections, &mut hub, id, Parting::Told(closing));
            }
            Some(Input::Gone(id)) => finish(&mut connections, &mut hub, id, Parting::Gone),
            Some(Input::Wake) | None => {}
        }

        // Who has not said hello in time is not waited for any longer,
        // and neither is one that was refused and has not said `quit`.
        let now = Instant::now();
        let late = |c: &Connection| c.deadline.is_some_and(|deadline| deadline <= now);
        let overdue = connections.iter().filter(|(_, c)| late(c));
        let overdue: Vec<u64> = overdue.map(|(&id, _)| id).collect();
        for id in overdue {
            let parting = match connections[&id].phase {
                Phase::Awaiting => Parting::Told(refused(&hub, Refusal::Late)),
                Phase::Refused | Phase::Greeted(_) => Parting::Heard,
            };
            finish(&mut connections, &mut hub, id, parting);
        }

        if now >= next_tick {
            hub.tick(started.elapsed().as_secs_f64());
            next_tick = Instant::now() + hub.due_in();
        }
        // What was asked for may want its next tick sooner.
        next_tick = next_tick.min(Instant::now() + hub.due_in());
        deliver(&mut hub, &connections);
        if hub.notice() != noticed.as_ref() {
            noticed = hub.notice().cloned();
            note(Note::Notice(noticed.clone()));
        }
    };

    // First of all, what is to be remembered is written.
    hub.close(ended.into());
    deliver(&mut hub, &connections);
    if hub.notice() != noticed.as_ref() {
        note(Note::Notice(hub.notice().cloned()));
    }
    let closing = match ended {
        Ended::Asked => Closing::Asked,
        Ended::Signal => Closing::Signal,
        // The same for a client: a window that comes at this moment starts
        // a service of its own, which it would not after a request to end.
        Ended::Unused | Ended::Closed => Closing::Unused,
    };
    for connection in connections.values() {
        connection.mailbox.put(FromService::Closing(closing));
    }
    // Nobody new comes in, and nothing is left where clients look. The
    // queue goes before the thread that accepts is waited for: that one
    // may be waiting itself, with a connection that no loop takes any
    // more, and only finds out when there is no queue to wait at.
    stop.wake_with(None);
    close();
    drop(inputs);
    let _ = accepting.join();
    // The microphone goes, then the claim. Only now the clients are let
    // go of: for them the end of the line means the service is gone.
    drop(hub);
    drop(claim);
    for connection in connections.values() {
        connection.mailbox.close();
    }
    writers.wait(limits.farewell);
    for connection in connections.values() {
        (connection.hang_up)();
    }
    note(Note::Ending(ended));
    Ok(ended)
}

/// Hands what the hub reports to the mailboxes of whom it is for.
fn deliver<A: Audio>(hub: &mut Hub<A>, connections: &BTreeMap<u64, Connection>) {
    while let Some((client, event)) = hub.next_event() {
        let of_client = |c: &&Connection| matches!(c.phase, Phase::Greeted(id) if id == client);
        if let Some(connection) = connections.values().find(of_client) {
            connection.mailbox.put(FromService::Event(event));
        }
    }
}

/// Whether this is what a hello is answered with.
fn answers_a_hello(said: &FromService) -> bool {
    matches!(
        said,
        FromService::Refused(_) | FromService::Event(Event::Welcome(_))
    )
}

/// How a connection is let go of.
enum Parting {
    /// It is told this, in place of the reports that were still waiting
    /// for it, and hung up on once it has it.
    Told(FromService),
    /// It is hung up on once it has what it was told already.
    Heard,
    /// It has gone itself: nobody is there to be told anything.
    Gone,
}

/// Lets go of a connection. Nothing if it is gone already.
fn finish<A: Audio>(
    connections: &mut BTreeMap<u64, Connection>,
    hub: &mut Hub<A>,
    id: u64,
    parting: Parting,
) {
    let Some(connection) = connections.remove(&id) else {
        return;
    };
    if let Phase::Greeted(client) = connection.phase {
        hub.disconnect(client);
    }
    match parting {
        Parting::Told(last_words) => {
            // What is still waiting for it is of no use to it now, but
            // for the answer to its hello: that says what it is talking
            // to, and it is owed that whatever it said next.
            let waiting = std::iter::from_fn(|| connection.mailbox.try_take());
            let answer = waiting.filter(answers_a_hello).last();
            for said in answer.into_iter().chain([last_words]) {
                connection.mailbox.put(said);
            }
            connection.mailbox.close();
        }
        // The thread that writes hangs up when the mailbox is empty.
        Parting::Heard => connection.mailbox.close(),
        Parting::Gone => {
            connection.mailbox.close();
            (connection.hang_up)();
        }
    }
}

/// What the tests of the service and of its clients have in common: a
/// service on a thread, on a host in memory, with a scripted audio side;
/// and an end of a connection that says and hears lines one by one.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, channel};
    use std::thread::JoinHandle;

    use super::*;
    use crate::audio::Scripted;
    use crate::config::Config;
    use crate::core::Core;
    use crate::host::memory::Memory;
    use crate::host::{Dialer, Host};
    use crate::proto::{AudioState, Lifetime, Role, Welcome};
    use crate::wire::Hello;

    /// How long anything may take before a test gives up. Nothing waits
    /// this long unless something is broken.
    pub const PATIENCE: Duration = Duration::from_secs(30);

    /// Waits until `look` finds what the test is waiting for.
    #[track_caller]
    pub fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let give_up = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < give_up, "gave up waiting for {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// What a service is started with.
    pub struct Setup {
        pub lifetime: Lifetime,
        pub config: Config,
        pub path: Option<PathBuf>,
        pub limits: Limits,
        pub audio: Scripted,
    }

    impl Default for Setup {
        fn default() -> Self {
            Self {
                lifetime: Lifetime::Stays,
                config: Config::default(),
                path: None,
                limits: Limits::default(),
                audio: Scripted::new(AudioState::Running),
            }
        }
    }

    /// A service on a thread of its own.
    pub struct Service {
        pub audio: Scripted,
        pub stop: Stop,
        thread: Option<JoinHandle<(Ended, Vec<Note>)>>,
    }

    impl Service {
        /// A service that stays, with the configuration as it comes.
        pub fn start(host: &Memory) -> Self {
            Self::start_with(host, Setup::default()).expect("the claim is free")
        }

        /// Nothing if another service holds the claim.
        pub fn start_with(host: &Memory, setup: Setup) -> Option<Self> {
            let claim = host.claim().ok()?;
            let listener = host.listen(&claim).ok()?;
            let stop = Stop::new();
            let ask = stop.clone();
            host.on_stop(Box::new(move || ask.ask())).ok()?;
            let audio = setup.audio.clone();
            let saving = host.saving(&claim);
            let thread = {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let file = setup.path.as_ref().map(|path| path.display().to_string());
                    let core = Core::new(setup.audio, setup.config, setup.path).saving_with(saving);
                    let hub = Hub::new(core, file, setup.lifetime);
                    let mut notes = Vec::new();
                    let mut note = |said| notes.push(said);
                    let ended = serve(hub, listener, claim, &stop, setup.limits, &mut note);
                    (ended.expect("a thread to accept on"), notes)
                })
            };
            Some(Self {
                audio,
                stop,
                thread: Some(thread),
            })
        }

        /// What a service of the tests says to somebody who arrives,
        /// for a stand-in to say.
        pub fn welcome_of_a_test() -> Welcome {
            let core = Core::new(Scripted::new(AudioState::Running), Config::default(), None);
            let mut hub = Hub::new(core, None, Lifetime::Stays);
            hub.connect(Role::Window);
            let (_, first) = hub.next_event().expect("a welcome");
            welcome_in(first)
        }

        /// Whether it has ended by itself.
        pub fn has_ended(&self) -> bool {
            self.thread.as_ref().is_none_or(JoinHandle::is_finished)
        }

        /// Waits for it to end by itself: how it ended and what it noted.
        pub fn ended(mut self) -> (Ended, Vec<Note>) {
            let thread = self.thread.take().expect("it is asked once");
            eventually("the service to end", || thread.is_finished().then_some(()));
            thread.join().expect("the service not to panic")
        }
    }

    impl Drop for Service {
        fn drop(&mut self) {
            self.stop.ask();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// One end of a connection, line by line.
    pub struct Raw {
        lines: Receiver<Option<Vec<u8>>>,
        writer: Box<dyn Write + Send>,
    }

    impl Raw {
        pub fn on(stream: impl Stream) -> Self {
            let Halves { reader, writer, .. } = stream.split().expect("a stream of two halves");
            let (heard, lines) = channel();
            std::thread::spawn(move || {
                let mut reader = Lines::new(reader);
                loop {
                    let line = match reader.read() {
                        Next::Line(line) => Some(line),
                        Next::End | Next::TooLong => None,
                    };
                    let last = line.is_none();
                    if heard.send(line).is_err() || last {
                        break;
                    }
                }
            });
            Self { lines, writer }
        }

        /// A client's end of a new connection to the service on `host`.
        pub fn dial(host: &Memory) -> Self {
            Self::on(host.dial().expect("a service that listens"))
        }

        /// A client that has said hello and was welcomed.
        pub fn welcomed(host: &Memory, role: Role) -> (Self, Welcome) {
            let mut client = Self::dial(host);
            client.hello(role);
            let welcome = welcome_in(report_in(client.hear()));
            (client, welcome)
        }

        /// A client that has said hello, and what it was answered.
        /// Nothing if nobody listens or the line ended without a word.
        /// One that is told there is no room may have been turned away
        /// with that: whoever waits for room asks again.
        pub fn answered(host: &Memory, role: Role) -> Option<(Self, FromService)> {
            let mut client = Self::on(host.dial().ok()?);
            let hello = FromClient::Hello(Hello {
                protocol: PROTOCOL,
                program: PROGRAM.into(),
                role,
            });
            // If it is not taken, the answer is none.
            let _ = client.writer.write_all(&wire::encode_client(&hello));
            let answer = client.line()?;
            let answer = wire::decode_service(&answer).expect("a line of the protocol");
            Some((client, answer))
        }

        /// Writes a line as it stands, with its line feed. Whether the
        /// other end took it.
        pub fn say(&mut self, line: &str) -> bool {
            let line = format!("{line}\n");
            self.writer.write_all(line.as_bytes()).is_ok()
        }

        pub fn hello(&mut self, role: Role) {
            self.send(&FromClient::Hello(Hello {
                protocol: PROTOCOL,
                program: PROGRAM.into(),
                role,
            }));
        }

        pub fn send(&mut self, said: &FromClient) {
            let line = wire::encode_client(said);
            self.writer.write_all(&line).expect("a line that is open");
        }

        pub fn ask(&mut self, request: Request) {
            self.send(&FromClient::Request(request));
        }

        pub fn answer(&mut self, said: &FromService) {
            let line = wire::encode_service(said);
            self.writer.write_all(&line).expect("a line that is open");
        }

        /// The next line; nothing at the end of the stream.
        #[track_caller]
        pub fn line(&mut self) -> Option<Vec<u8>> {
            let heard = self.lines.recv_timeout(PATIENCE);
            let late = matches!(heard, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
            assert!(!late, "nothing was said in time");
            // If the thread that reads is gone, so is the stream.
            heard.ok().flatten()
        }

        /// The next thing the service says. This end is a client's.
        #[track_caller]
        pub fn hear(&mut self) -> FromService {
            let line = self.line().expect("the service hung up");
            wire::decode_service(&line).expect("a line of the protocol")
        }

        /// Listens until a report is `wanted`.
        #[track_caller]
        pub fn hear_some(&mut self, wanted: fn(Event) -> bool) {
            while !wanted(report_in(self.hear())) {}
        }

        /// The next thing a client says. This end is a service's.
        #[track_caller]
        pub fn heard(&mut self) -> FromClient {
            let line = self.line().expect("the client hung up");
            wire::decode_client(&line).expect("a line of the protocol")
        }

        /// Waits for the other end to hang up, and says what it said
        /// before it did.
        #[track_caller]
        pub fn rest(&mut self) -> Vec<FromService> {
            let lines = std::iter::from_fn(|| self.line());
            lines
                .map(|line| wire::decode_service(&line).expect("a line of the protocol"))
                .collect()
        }
    }

    /// A stand-in for a service of which only the conversation matters:
    /// it holds the claim, takes one connection, and does with it what
    /// `script` says. Then it is gone.
    pub fn impostor(
        host: &Memory,
        script: impl FnOnce(&mut Raw) + Send + 'static,
    ) -> JoinHandle<()> {
        let claim = host.claim().expect("the claim is free");
        let listener = host.listen(&claim).expect("a place to listen");
        std::thread::spawn(move || {
            let stream = listener.accept().expect("a client");
            let mut service = Raw::on(stream);
            script(&mut service);
            // Gone in the order a service goes.
            drop(listener);
            drop(claim);
            drop(service);
        })
    }

    /// The report that the service said. Anything else fails the test.
    #[track_caller]
    pub fn report_in(said: FromService) -> Event {
        let FromService::Event(report) = said else {
            panic!("{said:?} is no report");
        };
        report
    }

    /// The welcome that a report is. Anything else fails the test.
    #[track_caller]
    pub fn welcome_in(event: Event) -> Welcome {
        let Event::Welcome(it) = event else { panic!() };
        *it
    }

    /// The one thing in `all`. More or fewer fail the test.
    #[track_caller]
    pub fn only<T: Clone + std::fmt::Debug>(all: &[T]) -> T {
        assert_eq!(all.len(), 1, "{all:?}");
        all[0].clone()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::channel;

    use super::testing::{PATIENCE, Raw, Service, Setup, eventually, report_in};
    use super::*;
    use crate::attach::Reach;
    use crate::audio::Scripted;
    use crate::config::{Config, OnClose};
    use crate::host::memory::Memory;
    use crate::host::{Dialer, Host};
    use crate::proto::{AudioState, Delivery, Lifetime, Role, Status};
    use crate::wire::Hello;

    fn warmer(warmth: f32) -> Config {
        let mut config = Config::default();
        config.macros.warmth = warmth;
        config
    }

    fn set(config: &Config) -> Request {
        Request::SetConfig(Box::new(config.clone()))
    }

    fn status(bypass: bool) -> FromService {
        FromService::Event(Event::Status(Status {
            audio: AudioState::Running,
            bypass,
            rate: 48_000,
            processed: None,
            reach: Reach::Every,
            tray: false,
        }))
    }

    fn refusal(reason: Refusal, lifetime: Lifetime) -> FromService {
        FromService::Refused(Refused {
            reason,
            protocol: PROTOCOL,
            program: PROGRAM.into(),
            process: std::process::id(),
            lifetime,
            config_file: None,
        })
    }

    fn violation(violation: Violation) -> FromService {
        FromService::Closing(Closing::Violation(violation))
    }

    fn temporary_file(name: &str) -> PathBuf {
        let id = deinklang_engine::identity::ID;
        let path = std::env::temp_dir().join(format!("{id}-server-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_client_says_hello_is_welcomed_and_served() {
        let host = Memory::new();
        let service = Service::start(&host);
        let (mut window, welcome) = Raw::welcomed(&host, Role::Window);
        assert_eq!(*welcome.config, Config::default());
        assert_eq!(welcome.status.audio, AudioState::Running);
        let delivery = Delivery::Virtual {
            name: Scripted::MICROPHONE.into(),
        };
        assert_eq!(welcome.delivery, delivery);
        assert_eq!(welcome.service.process, std::process::id());
        assert_eq!(welcome.service.lifetime, Lifetime::Stays);
        assert_eq!(welcome.service.windows, 1);
        assert!(welcome.service.untouched);

        window.ask(Request::SetBypass(true));
        assert_eq!(window.hear(), status(true));
        assert!(service.audio.script().bypass);

        // A command that looks in is told the same, and is no window.
        let (_tool, welcome) = Raw::welcomed(&host, Role::Tool);
        assert!(welcome.status.bypass);
        assert_eq!(welcome.service.windows, 1);
        assert!(!welcome.service.untouched);
        // What it is told of a type it does not know, it ignores.
        assert!(window.say("{\"type\":\"dance\"}"));
        window.ask(Request::SetBypass(false));
        assert_eq!(window.hear(), status(false));
    }

    /// Limits under which nothing runs out while a test is at work,
    /// however busy the machine: what a test does not wait for must not
    /// happen to it.
    fn unhurried() -> Limits {
        Limits {
            hello: PATIENCE,
            refused: PATIENCE,
            ..Limits::default()
        }
    }

    /// Limits of a service that does not wait long for one it has
    /// refused. For a hello it waits longer than a test waits for
    /// anything, so that the one time cannot pass for the other.
    fn brisk() -> Limits {
        Limits {
            hello: PATIENCE * 4,
            refused: Duration::from_millis(50),
            ..Limits::default()
        }
    }

    #[test]
    fn whoever_does_not_say_hello_first_is_refused() {
        let host = Memory::new();
        let setup = Setup {
            limits: unhurried(),
            lifetime: Lifetime::WithWindows,
            ..Setup::default()
        };
        let _service = Service::start_with(&host, setup).unwrap();

        // Something else first.
        let mut hasty = Raw::dial(&host);
        hasty.ask(Request::SetBypass(true));
        let reason = refusal(Refusal::HelloFirst, Lifetime::WithWindows);
        assert_eq!(hasty.rest(), [reason]);
        // Not a line of the protocol.
        let mut rude = Raw::dial(&host);
        assert!(rude.say("GET / HTTP/1.1"));
        assert_eq!(rude.rest(), [violation(Violation::Malformed)]);

        // The service goes on for everybody else.
        let (_window, welcome) = Raw::welcomed(&host, Role::Window);
        assert!(welcome.service.untouched);

        // Nothing at all, at a service that does not wait long for it.
        let host = Memory::new();
        let limits = Limits {
            hello: Duration::from_millis(50),
            ..unhurried()
        };
        let setup = Setup {
            limits,
            ..Setup::default()
        };
        let _service = Service::start_with(&host, setup).unwrap();
        // The time counts from before the connection is made: the service
        // starts counting when it takes it.
        let started = Instant::now();
        let mut silent = Raw::dial(&host);
        assert_eq!(silent.rest(), [refusal(Refusal::Late, Lifetime::Stays)]);
        assert!(started.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn a_client_of_another_version_is_refused_and_can_still_end_the_service() {
        let other = FromClient::Hello(Hello {
            protocol: PROTOCOL + 1,
            program: "9.9.9".into(),
            role: Role::Window,
        });
        let refused = refusal(Refusal::Protocol, Lifetime::Stays);

        // Saying nothing for too long after it ends the conversation, at
        // a service that does not wait long for one it has refused, and
        // longer for a hello than this test waits for anything ...
        let host = Memory::new();
        let setup = Setup {
            limits: brisk(),
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let mut slow = Raw::dial(&host);
        slow.send(&other);
        assert_eq!(slow.rest(), std::slice::from_ref(&refused));
        assert!(!service.has_ended());

        let host = Memory::new();
        let setup = Setup {
            limits: unhurried(),
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        // ... and so does anything but `quit`.
        let mut curious = Raw::dial(&host);
        curious.send(&other);
        assert_eq!(curious.hear(), refused);
        curious.ask(Request::SetBypass(true));
        assert_eq!(curious.rest(), []);
        // One that does not wait for the answer to its hello before it
        // goes on is told what it is talking to all the same, every
        // time: that much any client of any version can rely on.
        // The same if what it goes on with is no line of this protocol,
        // as a request of a protocol to come may well be: it is told
        // that too, after what it is talking to.
        let breach = violation(Violation::Malformed);
        for _ in 0..20 {
            let mut hasty = Raw::dial(&host);
            hasty.send(&other);
            hasty.ask(Request::SetBypass(true));
            assert_eq!(hasty.rest(), std::slice::from_ref(&refused));
            let mut foreign = Raw::dial(&host);
            foreign.send(&other);
            foreign.say("{\"type\":\"set_bypass\",\"on\":\"as before\"}");
            assert_eq!(foreign.rest(), [refused.clone(), breach.clone()]);
        }
        assert!(!service.audio.script().bypass);
        assert!(!service.has_ended());

        // It was no client: no window was ever counted.
        let (mut window, welcome) = Raw::welcomed(&host, Role::Window);
        assert_eq!(welcome.service.windows, 1);

        let mut newer = Raw::dial(&host);
        newer.send(&other);
        assert_eq!(newer.hear(), refused);
        newer.ask(Request::Quit);
        assert_eq!(newer.rest(), [FromService::Closing(Closing::Asked)]);
        assert_eq!(window.rest(), [FromService::Closing(Closing::Asked)]);
        let (ended, _) = service.ended();
        assert_eq!(ended, Ended::Asked);
    }

    #[test]
    fn a_refusal_is_heard_before_the_line_is_closed_however_late_it_is_read() {
        let other = FromClient::Hello(Hello {
            protocol: PROTOCOL + 1,
            program: "9.9.9".into(),
            role: Role::Window,
        });
        let refused = refusal(Refusal::Protocol, Lifetime::Stays);
        // Whether the client is let go of for what it says next, or
        // because it says nothing for too long.
        for goes_on in [true, false] {
            // Lines that hold less than a refusal, so that it is still
            // on its way when the service lets go: it is written as it
            // is read. And room for one connection, so that a second
            // one tells when the service has let go of the first.
            let host = Memory::with_pipes(32, PATIENCE * 100);
            let limits = Limits {
                clients: 0,
                waiting: 1,
                ..if goes_on { unhurried() } else { brisk() }
            };
            let setup = Setup {
                limits,
                ..Setup::default()
            };
            let _service = Service::start_with(&host, setup).unwrap();
            let halves = host.dial().unwrap().split().unwrap();
            let (mut writer, mut lines) = (halves.writer, Lines::new(halves.reader));
            let hello = wire::encode_client(&other);
            let request = wire::encode_client(&FromClient::Request(Request::SetBypass(true)));
            writer.write_all(&hello).unwrap();
            if goes_on {
                writer.write_all(&request).unwrap();
            }
            let hello = std::str::from_utf8(&hello).unwrap().trim_end();
            let request = std::str::from_utf8(&request).unwrap().trim_end();
            eventually("the service to let go of it", || {
                // One that is turned away hears nothing here: what it
                // would be told does not fit into a line this narrow.
                // One that is let in is refused, and ends the
                // conversation itself. Whether what it says is still
                // taken does not matter.
                let mut next = Raw::dial(&host);
                next.say(hello);
                next.say(request);
                (next.rest() == std::slice::from_ref(&refused)).then_some(())
            });
            // Only now it reads. All of the refusal is there for it,
            // and then the end.
            let whole = wire::encode_service(&refused);
            assert!(whole.len() > 32);
            assert_eq!(lines.read(), Next::Line(whole), "{goes_on}");
            assert_eq!(lines.read(), Next::End);
        }
    }

    #[test]
    fn no_more_clients_are_taken_than_there_is_room_for() {
        let host = Memory::new();
        let limits = Limits {
            clients: 2,
            waiting: 2,
            ..unhurried()
        };
        let setup = Setup {
            limits,
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let (_one, _) = Raw::welcomed(&host, Role::Window);
        let (other, _) = Raw::welcomed(&host, Role::Tool);

        let mut third = Raw::dial(&host);
        third.hello(Role::Window);
        let full = refusal(Refusal::Full, Lifetime::Stays);
        assert_eq!(third.hear(), full);
        // Connections that say nothing take the rest of the room.
        let idle = Raw::dial(&host);
        // Beyond that, a connection is told that there is no room and
        // closed, whether it says something or not, and whatever it
        // says: nobody listens to it, not even for a `quit`.
        let quit = wire::encode_client(&FromClient::Request(Request::Quit));
        let quit = std::str::from_utf8(&quit).unwrap().trim_end();
        let mut beyond = Raw::dial(&host);
        assert_eq!(beyond.rest(), std::slice::from_ref(&full));
        let mut beyond = Raw::dial(&host);
        beyond.say(quit);
        assert_eq!(beyond.rest(), std::slice::from_ref(&full));
        assert!(!service.has_ended());

        // When a client goes, there is room for the next: as soon as the
        // service has noticed, which nothing tells but asking.
        drop(other);
        let _other = eventually("room for another client", || {
            let (client, answer) = Raw::answered(&host, Role::Tool)?;
            matches!(answer, FromService::Event(Event::Welcome(_))).then_some(client)
        });

        // A service that has no room for another client can still be
        // ended, by whoever it has room to listen to.
        drop((third, idle));
        eventually("room to be listened to", || {
            let (mut last, answer) = Raw::answered(&host, Role::Tool)?;
            assert_eq!(answer, full);
            last.say(quit);
            (last.rest() == [FromService::Closing(Closing::Asked)]).then_some(())
        });
        assert_eq!(service.ended().0, Ended::Asked);

        // One that was refused for want of room is not waited for longer
        // than one of another version.
        let host = Memory::new();
        let limits = Limits {
            clients: 0,
            ..brisk()
        };
        let setup = Setup {
            limits,
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let mut slow = Raw::dial(&host);
        slow.hello(Role::Tool);
        assert_eq!(slow.rest(), [full]);
        assert!(!service.has_ended());
    }

    #[test]
    fn a_breach_of_the_protocol_ends_that_connection_and_no_other() {
        let host = Memory::new();
        let service = Service::start(&host);
        let (mut steady, _) = Raw::welcomed(&host, Role::Window);

        let breaches = [
            ("{\"type\":\"set_bypass\"}".to_owned(), Violation::Malformed),
            ("not json".to_owned(), Violation::Malformed),
            (
                "{\"type\":\"set_config\",\"config\":{\"macros\":{\"air\":1e60}}}".to_owned(),
                Violation::Unusable,
            ),
            ("x".repeat(wire::MAX_LINE), Violation::TooLong),
            // Hello a second time.
            (
                "{\"type\":\"hello\",\"protocol\":1}".to_owned(),
                Violation::Malformed,
            ),
        ];
        for (line, breach) in breaches {
            let (mut client, _) = Raw::welcomed(&host, Role::Window);
            client.ask(Request::Watch(true));
            // Whether the whole of a line that is too long is taken does
            // not matter.
            client.say(&line);
            let said = client.rest();
            assert_eq!(said.last(), Some(&violation(breach)), "{line:.40}");
        }
        // One that does so right after its hello, without waiting to be
        // welcomed, is answered first all the same, every time: a hello
        // is answered before the line is closed, whatever comes after it.
        for _ in 0..20 {
            let mut hasty = Raw::dial(&host);
            hasty.hello(Role::Window);
            hasty.say("not json");
            let said = hasty.rest();
            let welcomed = matches!(said.first(), Some(FromService::Event(Event::Welcome(_))));
            assert!(welcomed, "{said:?}");
            assert_eq!(said[1..], [violation(Violation::Malformed)]);
        }
        // Nothing of it reached the chain, and nobody else was let down.
        assert_eq!(service.audio.script().settings_changes, 0);
        steady.ask(Request::SetBypass(true));
        assert_eq!(steady.hear(), status(true));
        // The displays stopped with those who watched.
        eventually("the displays to be left alone", || {
            let readings = service.audio.script().meter_readings;
            std::thread::sleep(Duration::from_millis(80));
            (service.audio.script().meter_readings == readings).then_some(())
        });
    }

    #[test]
    fn two_clients_see_and_change_the_same_state() {
        let host = Memory::new();
        let service = Service::start(&host);
        let (mut one, _) = Raw::welcomed(&host, Role::Window);
        let (mut other, welcome) = Raw::welcomed(&host, Role::Window);
        assert_eq!(welcome.service.windows, 2);

        one.ask(set(&warmer(0.3)));
        let config = FromService::Event(Event::Config {
            config: Box::new(warmer(0.3)),
            answered: 0,
        });
        assert_eq!(other.hear(), config);
        assert_eq!(
            service.audio.script().settings,
            warmer(0.3).effective_settings()
        );
        other.ask(Request::SetBypass(true));
        assert_eq!(one.hear(), status(true));
        assert_eq!(other.hear(), status(true));

        // One that arrives later finds what the two have made of it.
        let (_late, welcome) = Raw::welcomed(&host, Role::Window);
        assert_eq!(*welcome.config, warmer(0.3));
        assert!(welcome.status.bypass && !welcome.service.untouched);
        assert_eq!(welcome.service.windows, 3);
    }

    /// What a connection of a narrow host holds: a welcome, and little
    /// more.
    const ROOM: usize = 2048;

    /// A host whose connections hold little, so that a write to somebody
    /// who does not read is soon stuck, and fails after `stall`. A
    /// welcome fits, so that no write to somebody who reads has to wait
    /// for it to be read: `stall` runs for nobody else, however busy
    /// the machine.
    fn narrow(stall: Duration) -> Memory {
        Memory::with_pipes(ROOM, stall)
    }

    /// A window that has stopped reading what it is sent. Letting go of
    /// it hangs up.
    struct Stuck {
        _writer: Box<dyn Write + Send>,
        lines: Lines<Box<dyn std::io::Read + Send>>,
    }

    /// A window on `host` that watches the displays, and reads nothing
    /// of what it is sent once it has read its welcome: so it is a
    /// client for sure before it gets stuck.
    fn stuck(host: &Memory) -> Stuck {
        let halves = host.dial().unwrap().split().unwrap();
        let (mut writer, mut lines) = (halves.writer, Lines::new(halves.reader));
        let hello = FromClient::Hello(Hello {
            protocol: PROTOCOL,
            program: PROGRAM.into(),
            role: Role::Window,
        });
        writer.write_all(&wire::encode_client(&hello)).unwrap();
        let welcomed = |said| matches!(said, FromService::Event(Event::Welcome(_)));
        let first = lines.read();
        assert!(matches!(
            &first,
            Next::Line(line) if line.len() < ROOM && wire::decode_service(line).is_ok_and(welcomed)
        ));
        let watch = FromClient::Request(Request::Watch(true));
        writer.write_all(&wire::encode_client(&watch)).unwrap();
        Stuck {
            _writer: writer,
            lines,
        }
    }

    /// Has the displays move: of a silence little is said.
    fn speak(service: &Service) {
        let mut script = service.audio.script();
        let louder = script.meter_readings % 2 == 0;
        script.meters = Some(deinklang_engine::MeterSnapshot {
            input_peak_db: if louder { -10.0 } else { -30.0 },
            input_rms_db: -40.0,
            output_peak_db: -20.0,
            output_rms_db: -40.0,
            gate_db: 0.0,
            compressor_db: 0.0,
            deesser_db: 0.0,
            limiter_db: 0.0,
            leveller_db: 0.0,
            voice: 0.0,
            active: true,
        });
    }

    #[test]
    fn a_client_that_does_not_read_holds_nobody_up() {
        // A write to it is not given up within the time of this test: if
        // the service waited for it anywhere, nothing below would happen.
        let host = narrow(PATIENCE * 100);
        let service = Service::start(&host);
        let _stuck = stuck(&host);
        // The service watches the displays for it, and what it says of
        // them does not fit into the line for long.
        eventually("a write to it to be held up", || {
            speak(&service);
            host.held_up().then_some(())
        });

        // Another client is answered as if nothing were wrong, again and
        // again, and so is one that arrives.
        let (mut lively, _) = Raw::welcomed(&host, Role::Window);
        for round in 0..20 {
            lively.ask(Request::SetBypass(round % 2 == 0));
            assert_eq!(lively.hear(), status(round % 2 == 0));
        }
        let (_late, welcome) = Raw::welcomed(&host, Role::Tool);
        // The one that does not read is still a client all the while,
        // and still written to.
        assert_eq!(welcome.service.windows, 2);
        assert!(host.held_up());
        assert_eq!(host.given_up(), 0);
    }

    #[test]
    fn a_client_that_does_not_read_is_let_go_of() {
        let host = narrow(Duration::from_millis(100));
        let service = Service::start(&host);
        let mut stuck = stuck(&host);
        // It is given up on after the time a write may stall, and then
        // it is no client any more: no window is counted ...
        eventually("the write to it to be given up", || {
            speak(&service);
            (host.given_up() == 1).then_some(())
        });
        eventually("the stuck client to be let go of", || {
            let (_tool, welcome) = Raw::answered(&host, Role::Tool)?;
            let welcome = super::testing::welcome_in(report_in(welcome));
            (welcome.service.windows == 0).then_some(())
        });
        // ... and nobody watches: whatever the service does until it has
        // answered the next one, it does not read the displays.
        let readings = service.audio.script().meter_readings;
        eventually("an answer", || Raw::answered(&host, Role::Tool));
        assert_eq!(service.audio.script().meter_readings, readings);
        // What it finds when it reads after all: the rest of what was
        // on its way, and the end.
        while let Next::Line(_) = stuck.lines.read() {}
    }

    #[test]
    fn asked_to_stop_it_saves_tells_its_clients_and_lets_go_of_the_claim() {
        let host = Memory::new();
        let path = temporary_file("stop.toml");
        let setup = Setup {
            path: Some(path.clone()),
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        assert!(host.claimed());
        let (mut window, welcome) = Raw::welcomed(&host, Role::Window);
        let file = path.display().to_string();
        assert_eq!(welcome.service.config_file, Some(file));
        let (mut tool, _) = Raw::welcomed(&host, Role::Tool);

        // A change that the service has taken in: the other client has
        // heard of it. It has not been written yet, on any machine that
        // is not kept from its work for the better part of a second.
        window.ask(set(&warmer(0.7)));
        tool.hear_some(|event| matches!(event, Event::Config { .. }));

        host.stop();
        assert_eq!(window.rest(), [FromService::Closing(Closing::Signal)]);
        assert_eq!(tool.rest(), [FromService::Closing(Closing::Signal)]);
        // For a client, the end of its line means the service is gone:
        // the change is in the file, nobody listens, the claim is free.
        assert_eq!(Config::load(&path).unwrap(), warmer(0.7));
        assert!(!host.claimed());
        assert!(host.dial().is_err());
        let audio = service.audio.clone();
        let (ended, notes) = service.ended();
        assert_eq!(ended, Ended::Signal);
        assert_eq!(notes, [Note::Started, Note::Ending(Ended::Signal)]);
        assert_eq!(audio.script().leavings, [Leaving::SessionEnds]);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_stop_is_not_held_up_by_what_waits_in_front_of_it() {
        let host = Memory::new();
        let audio = Scripted::new(AudioState::Running);
        let setup = Setup {
            audio: audio.clone(),
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let (mut client, _) = Raw::welcomed(&host, Role::Window);
        // A sound system that does not answer until it is let go on, and
        // a client that has the microphone opened over and over.
        let (go_on, held) = channel::<()>();
        audio.script().start_waits_for = Some(held);
        let before = audio.script().starts.len();
        for _ in 0..200 {
            client.ask(Request::RestartAudio);
        }
        eventually("the service to be at it", || {
            audio.script().start_waits_for.is_none().then_some(())
        });
        host.stop();
        drop(go_on);
        let (ended, _) = service.ended();
        assert_eq!(ended, Ended::Signal);
        // It ended after the opening it was at, and after none of those
        // that were asked for behind it.
        assert_eq!(audio.script().starts.len(), before + 1);
    }

    #[test]
    fn a_service_ends_while_more_arrive_than_it_takes_in() {
        let host = Memory::new();
        let audio = Scripted::new(AudioState::Running);
        let setup = Setup {
            audio: audio.clone(),
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let (mut client, _) = Raw::welcomed(&host, Role::Window);
        // The loop is kept at one thing ...
        let (go_on, held) = channel::<()>();
        audio.script().start_waits_for = Some(held);
        client.ask(Request::RestartAudio);
        eventually("the service to be at it", || {
            audio.script().start_waits_for.is_none().then_some(())
        });
        // ... while more connections arrive than its queue holds. Whoever
        // accepts them ends up waiting with one that nobody takes.
        let arriving: Vec<_> = (0..QUEUE + 8)
            .map(|_| host.dial().expect("a service that listens"))
            .collect();
        host.stop();
        drop(go_on);
        // It ends all the same: it does not wait for the one that
        // accepts while that one waits for it.
        let (ended, _) = service.ended();
        assert_eq!(ended, Ended::Signal);
        assert!(!host.claimed());
        assert!(host.dial().is_err());
        drop(arriving);
    }

    /// A claim that notes, when it is given back, whether the service
    /// had let go of its audio side by then.
    struct Watched {
        _claim: crate::host::memory::MemoryClaim,
        audio: Scripted,
        /// How many hold the script besides the service.
        others: usize,
        in_order: Arc<Mutex<Option<bool>>>,
    }

    impl Drop for Watched {
        fn drop(&mut self) {
            let in_order = self.audio.shared_by() == self.others;
            *self.in_order.lock().unwrap() = Some(in_order);
        }
    }

    #[test]
    fn the_claim_is_given_back_after_the_microphone_is_let_go_of() {
        // Otherwise the next service could open its microphone while
        // this one still has its own, under the same name.
        let host = Memory::new();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let audio = Scripted::new(AudioState::Running);
        let in_order = Arc::new(Mutex::new(None));
        let core = crate::core::Core::new(audio.clone(), Config::default(), None);
        let hub = Hub::new(core, None, Lifetime::Stays);
        let claim = Watched {
            _claim: claim,
            audio: audio.clone(),
            // This test and the claim itself.
            others: 2,
            in_order: in_order.clone(),
        };
        assert_eq!(audio.shared_by(), 3);
        let stop = Stop::new();
        stop.ask();
        let ended = serve(hub, listener, claim, &stop, Limits::default(), &mut |_| {});
        assert_eq!(ended.unwrap(), Ended::Signal);
        assert_eq!(*in_order.lock().unwrap(), Some(true));
        assert!(!host.claimed());
    }

    #[test]
    fn a_service_of_a_window_ends_when_its_last_window_has_gone() {
        let host = Memory::new();
        let setup = Setup {
            lifetime: Lifetime::WithWindows,
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let (window, welcome) = Raw::welcomed(&host, Role::Window);
        assert_eq!(welcome.service.lifetime, Lifetime::WithWindows);
        let (mut tool, _) = Raw::welcomed(&host, Role::Tool);
        let left = Instant::now();
        drop(window);
        // A command that is still looking does not keep it alive, and is
        // told why it ends.
        assert_eq!(tool.rest(), [FromService::Closing(Closing::Unused)]);
        assert!(left.elapsed() >= Duration::from_secs_f64(crate::hub::LINGER_S));
        let audio = service.audio.clone();
        let (ended, notes) = service.ended();
        assert_eq!(ended, Ended::Unused);
        // Closing a window is no request for the original microphone.
        assert_eq!(audio.script().leavings, [Leaving::SessionEnds]);
        assert_eq!(notes.last(), Some(&Note::Ending(Ended::Unused)));
    }

    #[test]
    fn a_service_that_is_set_to_quit_ends_with_its_last_window_and_gives_the_microphone_back() {
        // Also one that was started to stay.
        for lifetime in [Lifetime::Stays, Lifetime::WithWindows] {
            let host = Memory::new();
            let setup = Setup {
                lifetime,
                ..Setup::default()
            };
            let service = Service::start_with(&host, setup).unwrap();
            let (mut window, _) = Raw::welcomed(&host, Role::Window);
            let (mut tool, _) = Raw::welcomed(&host, Role::Tool);
            window.ask(set(&Config {
                on_close: OnClose::Quit,
                ..Config::default()
            }));
            tool.hear_some(|event| matches!(event, Event::Config { .. }));
            drop(window);
            // Not "asked": a window that comes just now is to get a service.
            assert_eq!(tool.rest(), [FromService::Closing(Closing::Unused)]);
            let audio = service.audio.clone();
            let (ended, notes) = service.ended();
            assert_eq!(ended, Ended::Closed, "{lifetime:?}");
            assert_eq!(audio.script().leavings, [Leaving::Asked]);
            assert_eq!(notes.last(), Some(&Note::Ending(Ended::Closed)));
        }
    }

    #[test]
    fn a_problem_with_saving_is_noted_for_the_log() {
        // A file where the directory should be.
        let blocker = temporary_file("not-a-directory");
        std::fs::write(&blocker, "").unwrap();
        let host = Memory::new();
        let setup = Setup {
            path: Some(blocker.join("config.toml")),
            ..Setup::default()
        };
        let service = Service::start_with(&host, setup).unwrap();
        let (mut window, _) = Raw::welcomed(&host, Role::Window);
        window.ask(set(&warmer(0.2)));
        // Whoever asked knows what was asked: all it hears is what went
        // wrong.
        let told = report_in(window.hear());
        assert!(matches!(told, Event::Notice(Some(_))), "{told:?}");
        // The way is clear again: the end writes it after all.
        std::fs::remove_file(&blocker).unwrap();
        window.ask(Request::Quit);
        let said = window.rest();
        assert_eq!(said.last(), Some(&FromService::Closing(Closing::Asked)));
        let audio = service.audio.clone();
        let (ended, notes) = service.ended();
        assert_eq!(ended, Ended::Asked);
        assert_eq!(audio.script().leavings, [Leaving::Asked]);
        // What the window was told is what the log gets, and then that
        // it is over.
        let noted =
            |note: &Note| matches!(note, Note::Notice(it) if Event::Notice(it.clone()) == told);
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(notes[0] == Note::Started && noted(&notes[1]), "{notes:?}");
        assert_eq!(notes[2..], [Note::Notice(None), Note::Ending(Ended::Asked)]);
        assert_eq!(
            Config::load(&blocker.join("config.toml")).unwrap(),
            warmer(0.2)
        );
        std::fs::remove_dir_all(&blocker).unwrap();
    }

    #[test]
    fn asking_to_stop_wakes_the_loop_and_waits_for_nobody() {
        // What a loop gives the request to be woken with: an input that
        // is nothing but a reason to look up.
        let (inbox, inputs) = sync_channel::<Input<crate::host::memory::MemoryStream>>(1);
        let stop = Stop::new();
        assert!(!stop.wakes_a_loop());
        stop.wake_with(Some(waking(&inbox)));
        assert!(stop.wakes_a_loop());
        stop.ask();
        assert!(stop.asked());
        assert!(matches!(inputs.try_recv(), Ok(Input::Wake)));
        // A queue that is full is of a loop that is at work: asking
        // does not wait for room in it.
        inbox.try_send(Input::Gone(7)).unwrap();
        stop.ask();
        assert!(matches!(inputs.try_recv(), Ok(Input::Gone(7))));
        assert!(inputs.try_recv().is_err());

        // A service has it woken for as long as it has a loop.
        let host = Memory::new();
        let service = Service::start(&host);
        let (_window, _) = Raw::welcomed(&host, Role::Window);
        assert!(service.stop.wakes_a_loop());
        let stop = service.stop.clone();
        stop.ask();
        assert_eq!(service.ended().0, Ended::Signal);
        assert!(!stop.wakes_a_loop());
    }

    #[test]
    fn a_stop_can_be_asked_for_before_anybody_listens_for_it() {
        let stop = Stop::new();
        assert!(!stop.asked());
        stop.ask();
        assert!(stop.asked());
        // A service that is started with it ends at once, and in order.
        let host = Memory::new();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let core =
            crate::core::Core::new(Scripted::new(AudioState::Running), Config::default(), None);
        let hub = Hub::new(core, None, Lifetime::Stays);
        let started = Instant::now();
        let ended = serve(hub, listener, claim, &stop, Limits::default(), &mut |_| {});
        assert_eq!(ended.unwrap(), Ended::Signal);
        assert!(started.elapsed() < PATIENCE);
        assert!(!host.claimed());
    }
}
