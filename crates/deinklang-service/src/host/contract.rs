//! What every host has to hold to, as tests that know of none in particular:
//! the traits in [`super`] say it, and this runs it against each of them. A
//! host's own module tests what only it has.
//!
//! A host that is a stand-in ([`every_host`]) has no processes and nobody
//! else's users, so the rest is asked only of a system ([`every_system`]).

use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{CLAIM_PATIENCE, Closed, Dial, Dialer, Fault, Halves, Host, Listener, STALL, Stream};
use crate::audio::Scripted;
use crate::config::Config;
use crate::core::Core;
use crate::hub::Hub;
use crate::proto::{AudioState, Lifetime, Request, Role};
use crate::server::testing::{PATIENCE, Raw, eventually};
use crate::server::{Ended, Limits, Stop, serve};
use crate::wire::{Closing, FromService, Refusal};

/// A place of a test's own, which is gone when this is.
pub trait Place: Sized {
    type Host: Host + Send + 'static;

    /// One where a write to a peer that does not read fails after `stall`.
    fn stalling(stall: Duration) -> Self;
    fn new() -> Self {
        Self::stalling(STALL)
    }
    /// A host at this place, as one process has it.
    fn host(&self) -> Self::Host;
}

/// A place that more than one process can find.
pub trait SystemPlace: Place {
    /// What another process finds it by, and a host there.
    fn name(&self) -> OsString;
    /// It is made as the one of a program is, with nothing set by a test.
    fn named(name: &OsStr) -> Self::Host;
    /// A host whose claim waits this long for a service that is just ending.
    fn patient(&self, patience: Duration) -> Self::Host;
    /// How long the claim of `host` waits, and how long a write of its
    /// streams.
    fn waits(host: &Self::Host) -> (Duration, Duration);
    /// A host whose service lets in somebody else and not this user.
    fn for_others(&self) -> Self::Host;
    /// A host whose clients expect the service of somebody else.
    fn of_others(&self) -> Self::Host;
}

/// The tests for every host, at the places of the type `$place`.
macro_rules! every_host {
    ($place:ty) => {
        $crate::host::contract::tests_of!($place:
            one_service_at_a_time_holds_the_claim,
            nobody_answers_where_no_service_listens,
            lines_cross_in_both_directions_and_every_client_has_its_own,
            saying_nothing_is_not_the_end_of_the_line,
            what_was_said_before_hanging_up_arrives_and_a_reader_is_woken,
            what_a_client_said_that_has_gone_again_arrives,
            a_write_that_waits_is_ended_by_hanging_up,
            a_write_to_a_peer_that_does_not_read_fails_after_the_stall_time,
            a_connection_that_is_turned_away_is_told_why_and_never_waited_for,
            closing_the_listener_never_waits_however_often_it_is_asked_for,
            closing_the_listener_wakes_whoever_accepts_and_nobody_answers_any_more,
            closing_a_listener_does_nothing_to_the_next_one,
            a_service_can_follow_one_whose_client_still_holds_its_end,
            a_service_says_why_it_ends_and_the_next_one_can_start,
            a_service_that_is_full_says_so,
        );
    };
}

/// The tests for a host that is a system. They need the test
/// `the_other_process` where they are, which this makes.
macro_rules! every_system {
    ($place:ty) => {
        $crate::host::contract::tests_of!($place:
            a_claim_waits_for_a_service_that_is_just_ending,
            an_ordinary_host_has_the_patience_every_host_has,
            somebody_else_is_not_let_in,
            the_service_of_somebody_else_is_a_stranger,
            a_service_finds_its_place_by_name,
            the_other_process,
        );

        #[test]
        fn a_service_can_follow_one_that_was_killed() {
            let other = concat!(module_path!(), "::the_other_process");
            $crate::host::contract::a_service_can_follow_one_that_was_killed::<$place>(other);
        }
    };
}

macro_rules! tests_of {
    ($place:ty: $($name:ident),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                $crate::host::contract::$name::<$place>();
            }
        )+
    };
}

pub(crate) use {every_host, every_system, tests_of};

/// What a thread came to. If it does not end, that fails the test
/// instead of holding it up for ever.
#[track_caller]
pub fn ended<T>(thread: JoinHandle<T>) -> T {
    let done = || thread.is_finished().then_some(());
    eventually("the thread to end", done);
    thread.join().unwrap()
}

/// What `work` comes to, which fails the test if it never does.
#[track_caller]
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    ended(std::thread::spawn(work))
}

/// Both ends of a new connection to `listener`: the client's, then the
/// service's.
pub fn connected<H: Host>(host: &H, listener: &H::Listener) -> (Halves, Halves) {
    let client = host.dialer().unwrap().dial().ok();
    let client = client.expect("a service that listens");
    let service = listener.accept().unwrap();
    (client.split().unwrap(), service.split().unwrap())
}

/// Says `words` on one end and finds them at the other.
#[track_caller]
fn say(from: &mut Halves, to: &mut Halves, words: &[u8]) {
    from.writer.write_all(words).unwrap();
    from.writer.flush().unwrap();
    let mut heard = vec![0; words.len()];
    to.reader.read_exact(&mut heard).unwrap();
    assert_eq!(heard, words);
}

/// Everything until the end of the line.
#[track_caller]
fn rest(end: &mut Halves) -> Vec<u8> {
    let mut heard = Vec::new();
    end.reader.read_to_end(&mut heard).unwrap();
    heard
}

#[track_caller]
fn assert_nobody<H: Host>(host: &H) {
    let dialed = host.dialer().unwrap().dial();
    assert_eq!(dialed.err(), Some(Dial::Nobody));
}

pub fn one_service_at_a_time_holds_the_claim<P: Place>() {
    let place = P::new();
    let claim = place.host().claim().unwrap();
    assert_eq!(place.host().claim().err(), Some(Fault::Taken));
    drop(claim);
    let _again = place.host().claim().unwrap();
}

pub fn nobody_answers_where_no_service_listens<P: Place>() {
    let place = P::new();
    let host = place.host();
    assert_nobody(&host);
    // The claim alone is no service that answers.
    let claim = host.claim().unwrap();
    assert_nobody(&host);
    drop(host.listen(&claim).unwrap());
    assert_nobody(&host);
}

pub fn lines_cross_in_both_directions_and_every_client_has_its_own<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let (mut client, mut service) = connected(&host, &listener);
    let (mut other_client, mut other_service) = connected(&host, &listener);
    say(&mut client, &mut service, b"hello\n");
    say(&mut other_client, &mut other_service, b"good evening\n");
    say(&mut other_service, &mut other_client, b"good evening too\n");
    say(&mut service, &mut client, b"welcome\n");

    // One half waiting does not hold up the other: the client reads all
    // the while, and is heard.
    let mut reader = client.reader;
    let reading = std::thread::spawn(move || {
        let mut heard = [0; 5];
        reader.read_exact(&mut heard).unwrap();
        heard
    });
    client.writer.write_all(b"now\n").unwrap();
    let mut heard = [0; 4];
    service.reader.read_exact(&mut heard).unwrap();
    assert_eq!(&heard, b"now\n");
    service.writer.write_all(b"then\n").unwrap();
    assert_eq!(&ended(reading), b"then\n");

    // The end of one is not the end of the other.
    (service.hang_up)();
    say(&mut other_client, &mut other_service, b"still here\n");
}

pub fn saying_nothing_is_not_the_end_of_the_line<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let (mut client, mut service) = connected(&host, &listener);
    // Nobody reads yet.
    assert_eq!(client.writer.write(b"").unwrap(), 0);
    say(&mut client, &mut service, b"hello\n");
    // Somebody waits for something to read, mostly.
    let mut reader = service.reader;
    let waiting = std::thread::spawn(move || {
        let mut heard = [0; 4];
        let count = reader.read(&mut heard).unwrap();
        heard[..count].to_vec()
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(client.writer.write(b"").unwrap(), 0);
    std::thread::sleep(Duration::from_millis(50));
    client.writer.write_all(b"now\n").unwrap();
    assert_eq!(ended(waiting), b"now\n");
}

pub fn what_was_said_before_hanging_up_arrives_and_a_reader_is_woken<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let (mut client, mut service) = connected(&host, &listener);
    let mut reader = client.reader;
    let waiting = std::thread::spawn(move || reader.read(&mut [0; 8]).unwrap_or(0));
    client.writer.write_all(b"bye\n").unwrap();
    (client.hang_up)();
    assert_eq!(ended(waiting), 0);
    // The other end notices, although the half that writes is still there.
    assert_eq!(rest(&mut service), b"bye\n");
    let refused = client.writer.write(b"more\n").unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::BrokenPipe);

    // The same from the service's end, as when it ends.
    let (mut client, mut service) = connected(&host, &listener);
    service.writer.write_all(b"closing\n").unwrap();
    (service.hang_up)();
    drop(service);
    assert_eq!(rest(&mut client), b"closing\n");
}

pub fn what_a_client_said_that_has_gone_again_arrives<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    // It came, said something and went before anybody accepted.
    let client = host.dialer().unwrap().dial().ok().unwrap();
    let mut client = client.split().unwrap();
    client.writer.write_all(b"quit\n").unwrap();
    drop(client);
    let (listener, accepted) = in_time(move || {
        let accepted = listener.accept();
        (listener, accepted)
    });
    let mut service = accepted.unwrap().split().unwrap();
    assert_eq!(rest(&mut service), b"quit\n");
    // And the next one is served.
    let (mut client, mut service) = connected(&host, &listener);
    say(&mut client, &mut service, b"hello\n");
}

/// Writes to somebody who does not read, for as long as it is taken: how
/// that ended.
fn fill(writer: &mut dyn Write) -> std::io::Error {
    let started = Instant::now();
    loop {
        if let Err(error) = writer.write_all(&[0; 65_536]) {
            return error;
        }
        assert!(started.elapsed() < PATIENCE, "it takes it all");
    }
}

pub fn a_write_that_waits_is_ended_by_hanging_up<P: Place>() {
    // A write waits for longer than a test runs.
    let place = P::stalling(Duration::from_secs(3600));
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let (_client, service) = connected(&host, &listener);
    let mut writer = service.writer;
    let writing = std::thread::spawn(move || fill(&mut writer).kind());
    // Whether it waits already or is about to makes no difference.
    std::thread::sleep(Duration::from_millis(50));
    (service.hang_up)();
    assert_eq!(ended(writing), ErrorKind::BrokenPipe);
}

pub fn a_write_to_a_peer_that_does_not_read_fails_after_the_stall_time<P: Place>() {
    let stall = Duration::from_millis(100);
    let place = P::stalling(stall);
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let (client, service) = connected(&host, &listener);
    // From either end.
    for mut writer in [service.writer, client.writer] {
        let started = Instant::now();
        let stalled = in_time(move || fill(&mut writer).kind());
        assert_eq!(stalled, ErrorKind::WouldBlock);
        // And not only after the time an ordinary host gives it.
        assert!((stall..STALL).contains(&started.elapsed()));
    }
}

pub fn a_connection_that_is_turned_away_is_told_why_and_never_waited_for<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    // It has said something that nobody reads, and goes on saying
    // so after it was let go of.
    let client = host.dialer().unwrap().dial().ok().unwrap();
    let mut client = client.split().unwrap();
    client.writer.write_all(b"hello\n").unwrap();
    listener.accept().unwrap().turn_away(b"no room\n");
    let _ = client.writer.write_all(b"quit\n");
    let mut heard = [0; 16];
    let count = client.reader.read(&mut heard).unwrap();
    assert_eq!(&heard[..count], b"no room\n");
    // After that there is nothing, or the news that nobody is there.
    assert_eq!(client.reader.read(&mut heard).unwrap_or(0), 0);

    // One that takes no more is not waited for: of something far
    // longer than its line has room for, the rest is left unsaid.
    // Were it waited for, this would never come back.
    let client = host.dialer().unwrap().dial().ok().unwrap();
    let service = listener.accept().unwrap();
    let endless = vec![b'x'; 16 * 1024 * 1024];
    in_time(move || service.turn_away(&endless));
    drop(client);
}

pub fn closing_the_listener_never_waits_however_often_it_is_asked_for<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let close = listener.closer();
    // Nobody accepts, so nobody takes what the closer may write: more
    // of it than any line holds. A closer that waited for room would
    // never come back.
    in_time(move || {
        for _ in 0..100_000 {
            close();
        }
    });
    // It is closed, and stays so.
    let asked_twice = in_time(move || [listener.accept().err(), listener.accept().err()]);
    assert_eq!(asked_twice, [Some(Closed); 2]);
}

pub fn closing_the_listener_wakes_whoever_accepts_and_nobody_answers_any_more<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let close = listener.closer();
    let accepting = std::thread::spawn(move || listener.accept().err());
    // Mostly it waits by now.
    std::thread::sleep(Duration::from_millis(50));
    close();
    assert_eq!(ended(accepting), Some(Closed));
    // The listener went with the thread.
    assert_nobody(&host);
}

pub fn closing_a_listener_does_nothing_to_the_next_one<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let close = listener.closer();
    drop((listener, claim));
    let next = place.host();
    let next_claim = next.claim().unwrap();
    let next_listener = next.listen(&next_claim).unwrap();
    close();
    close();
    let (mut client, mut service) = connected(&next, &next_listener);
    say(&mut client, &mut service, b"hello\n");
}

/// The next service at `place`, while the client of the one before, which
/// has gone, still holds `left_over`.
#[track_caller]
fn the_next_one_is_found<H: Host>(host: &H, mut left_over: Halves) {
    // The connection that is left is not taken for a service, once the
    // system has cleared up after one that was killed.
    let dialer = host.dialer().unwrap();
    let nobody = || (dialer.dial().err() == Some(Dial::Nobody)).then_some(());
    eventually("the service to be gone", nobody);
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let (mut client, mut service) = connected(host, &listener);
    say(&mut client, &mut service, b"hello\n");
    say(&mut service, &mut client, b"welcome\n");
    // The other one has ended, and does not lead to the new service.
    assert_eq!(left_over.reader.read(&mut [0; 8]).unwrap_or(0), 0);
    assert!(left_over.writer.write_all(b"hello\n").is_err());
}

pub fn a_service_can_follow_one_whose_client_still_holds_its_end<P: Place>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let serving = std::thread::spawn(move || {
        let service = greet(&listener);
        // Gone in the order a service goes, which lets go of its clients
        // last.
        drop(listener);
        drop(claim);
        drop(service);
    });
    let client = host.dialer().unwrap().dial().ok().unwrap();
    let mut client = client.split().unwrap();
    hear_greeting(&mut client);
    ended(serving);
    the_next_one_is_found(&place.host(), client);
}

const GREETING: &[u8] = b"here\n";

/// The service's end of the first connection, whose client was greeted.
fn greet(listener: &impl Listener) -> Halves {
    let mut service = listener.accept().unwrap().split().unwrap();
    service.writer.write_all(GREETING).unwrap();
    service
}

#[track_caller]
fn hear_greeting(client: &mut Halves) {
    let mut heard = [0; GREETING.len()];
    client.reader.read_exact(&mut heard).unwrap();
    assert_eq!(heard, GREETING);
}

pub fn a_service_says_why_it_ends_and_the_next_one_can_start<P: Place>() {
    for asked in [false, true] {
        let place = P::new();
        let host = place.host();
        let (stop, service) = served(&host, Limits::default());
        let mut window = Raw::on(host.dialer().unwrap().dial().ok().unwrap());
        window.hello(Role::Window);
        assert!(matches!(window.hear(), FromService::Event(_)));

        let (closing, how) = if asked {
            window.ask(Request::Quit);
            (Closing::Asked, Ended::Asked)
        } else {
            stop.ask();
            (Closing::Signal, Ended::Signal)
        };
        // The last line is there, whatever reports came before it. The end
        // of the line is when the next service can start.
        assert_eq!(window.rest().last(), Some(&FromService::Closing(closing)));
        let claim = host.claim().unwrap();
        let _listener = host.listen(&claim).unwrap();
        assert_eq!(ended(service), how);
    }
}

pub fn a_service_that_is_full_says_so<P: Place>() {
    let place = P::new();
    let host = place.host();
    let limits = Limits {
        clients: 1,
        waiting: 0,
        ..Limits::default()
    };
    let (stop, service) = served(&host, limits);
    let mut window = Raw::on(host.dialer().unwrap().dial().ok().unwrap());
    window.hello(Role::Window);
    assert!(matches!(window.hear(), FromService::Event(_)));

    let mut second = Raw::on(host.dialer().unwrap().dial().ok().unwrap());
    let said = second.rest();
    assert!(
        matches!(&said[..], [FromService::Refused(refused)] if refused.reason == Refusal::Full),
        "{said:?}"
    );
    stop.ask();
    assert_eq!(ended(service), Ended::Signal);
}

/// A service at the place of `host`, and what asks it to end.
fn served<H: Host>(host: &H, limits: Limits) -> (Stop, JoinHandle<Ended>) {
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let stop = Stop::new();
    let service = std::thread::spawn({
        let stop = stop.clone();
        move || {
            let audio = Scripted::new(AudioState::Running);
            let core = Core::new(audio, Config::default(), None);
            let hub = Hub::new(core, None, Lifetime::Stays);
            serve(hub, listener, claim, &stop, limits, &mut |_| {}).unwrap()
        }
    });
    (stop, service)
}

pub fn a_claim_waits_for_a_service_that_is_just_ending<P: SystemPlace>() {
    let place = P::new();
    let claim = place.host().claim().unwrap();
    // It does not wait for ever.
    let patience = Duration::from_millis(200);
    let started = Instant::now();
    let refused = place.patient(patience).claim().err();
    assert_eq!(refused, Some(Fault::Taken));
    assert!(started.elapsed() >= patience);

    // One that ends meanwhile makes room. The one that waits for it
    // here waits for as long as it takes: how soon "meanwhile" comes
    // is up to the machine, and so is whether it is waiting already
    // or about to.
    let (trying, tried) = std::sync::mpsc::channel();
    let host = place.patient(PATIENCE);
    let waiting = std::thread::spawn(move || {
        trying.send(()).unwrap();
        host.claim().is_ok()
    });
    tried.recv().unwrap();
    drop(claim);
    assert!(ended(waiting));
}

/// The other tests show what comes of these times, with hosts that were
/// given shorter or longer ones.
pub fn an_ordinary_host_has_the_patience_every_host_has<P: SystemPlace>() {
    let place = P::new();
    let ordinary = P::named(&place.name());
    assert_eq!(P::waits(&ordinary), (CLAIM_PATIENCE, STALL));
}

pub fn somebody_else_is_not_let_in<P: SystemPlace>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();

    // A service that takes this user for a stranger. Either the system does
    // not let them in, or the connection is closed without a word; the
    // listener hands out neither, and goes on waiting.
    let listener = place.for_others().listen(&claim).unwrap();
    let close = listener.closer();
    let accepting = std::thread::spawn(move || listener.accept().err());
    let dialed = host.dialer().unwrap().dial();
    let heard = dialed.map(|stream| rest(&mut stream.split().unwrap()));
    let heard = heard.as_deref();
    assert!(matches!(heard, Ok([]) | Err(Dial::Stranger)), "{heard:?}");
    close();
    assert_eq!(ended(accepting), Some(Closed));
}

pub fn the_service_of_somebody_else_is_a_stranger<P: SystemPlace>() {
    let place = P::new();
    let host = place.host();
    let claim = host.claim().unwrap();
    let _listener = host.listen(&claim).unwrap();
    let refused = place.of_others().dialer().unwrap().dial().err();
    assert_eq!(refused, Some(Dial::Stranger));
}

/// Names the place for the process that plays the service.
const PLACE_VARIABLE: &str = "DEINKLANG_TEST_PLACE";

/// A process that is ended when the test is over, also when it failed.
struct Running(Child);

impl Running {
    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill();
    }
}

pub fn a_service_can_follow_one_that_was_killed<P: SystemPlace>(other: &str) {
    let place = P::new();
    // The name of a test begins behind the name of the crate.
    let (_, other) = other.split_once("::").unwrap();
    let mut service = Command::new(std::env::current_exe().unwrap());
    service.args(["--exact", other]);
    service.env(PLACE_VARIABLE, place.name());
    service.stdout(Stdio::null());
    let mut service = Running(service.spawn().unwrap());

    let dialer = place.host().dialer().unwrap();
    let client = eventually("the other process to listen", || dialer.dial().ok());
    let mut client = client.split().unwrap();
    hear_greeting(&mut client);
    assert_eq!(place.host().claim().err(), Some(Fault::Taken));
    service.kill();
    the_next_one_is_found(&place.patient(PATIENCE), client);
}

/// Nothing as a test of its own. Started by the test above, it is the
/// service that gets killed.
pub fn the_other_process<P: SystemPlace>() {
    let name = std::env::var_os(PLACE_VARIABLE);
    let name = name.iter().map(OsString::as_os_str);
    name.for_each(serve_one::<P>);
}

/// A service at the place called `name` that greets one client, and stays
/// until that one has gone.
fn serve_one<P: SystemPlace>(name: &OsStr) {
    let host = P::named(name);
    let claim = host.claim().unwrap();
    let listener = host.listen(&claim).unwrap();
    let mut service = greet(&listener);
    rest(&mut service);
}

/// What the process that gets killed does if it is left alone. It could
/// otherwise not be told from one that never got that far.
pub fn a_service_finds_its_place_by_name<P: SystemPlace>() {
    let place = P::new();
    let name = place.name();
    let serving = std::thread::spawn(move || serve_one::<P>(&name));
    let dialer = place.host().dialer().unwrap();
    let client = eventually("the service to listen", || dialer.dial().ok());
    let mut client = client.split().unwrap();
    hear_greeting(&mut client);
    (client.hang_up)();
    ended(serving);
}
