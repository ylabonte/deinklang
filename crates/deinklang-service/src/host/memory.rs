//! A host that exists in memory only: stands in for the platform where
//! the service and its clients are tested, so that everything that is the
//! same on every system is tested without any. The "process" of a service
//! is a thread here, a connection a pair of bounded pipes, and the claim
//! a number.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{
    Closed, Dial, Dialer, Fault, Halves, Host, Launched, Launcher, Listener, Order, Stream,
};
use crate::config::Config;
use crate::core::Save;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One direction of a connection.
struct Pipe {
    state: Mutex<PipeState>,
    changed: Condvar,
    /// How many bytes wait in it at the most, and how long a write waits
    /// for room.
    capacity: usize,
    stall: Duration,
}

struct PipeState {
    bytes: VecDeque<u8>,
    closed: bool,
    /// Whether a write is waiting for room right now, and whether one
    /// was given up for want of it: what a test goes by where a clock
    /// would not do.
    waiting: bool,
    given_up: bool,
}

impl Pipe {
    fn close(&self) {
        locked(&self.state).closed = true;
        self.changed.notify_all();
    }
}

struct PipeReader(Arc<Pipe>);

impl Read for PipeReader {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let mut state = locked(&self.0.state);
        // What was written before the end is still handed out.
        while state.bytes.is_empty() && !state.closed {
            let waited = self.0.changed.wait(state);
            state = waited.unwrap_or_else(PoisonError::into_inner);
        }
        let count = state.bytes.len().min(into.len());
        for (to, from) in into.iter_mut().zip(state.bytes.drain(..count)) {
            *to = from;
        }
        drop(state);
        self.0.changed.notify_all();
        Ok(count)
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct PipeWriter(Arc<Pipe>);

impl Write for PipeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let give_up = Instant::now() + self.0.stall;
        let mut state = locked(&self.0.state);
        loop {
            state.waiting = false;
            if state.closed {
                return Err(ErrorKind::BrokenPipe.into());
            }
            let room = self.0.capacity - state.bytes.len();
            if room > 0 {
                let count = room.min(bytes.len());
                state.bytes.extend(&bytes[..count]);
                drop(state);
                self.0.changed.notify_all();
                return Ok(count);
            }
            // Whoever is at the other end does not read.
            let Some(left) = give_up.checked_duration_since(Instant::now()) else {
                state.given_up = true;
                return Err(ErrorKind::WouldBlock.into());
            };
            state.waiting = true;
            let waited = self.0.changed.wait_timeout(state, left);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// One end of a connection in memory. Letting go of it closes it.
pub struct MemoryStream {
    incoming: Arc<Pipe>,
    outgoing: Arc<Pipe>,
    /// Whether it is still in one piece.
    whole: bool,
}

impl Stream for MemoryStream {
    fn split(mut self) -> std::io::Result<Halves> {
        // From here on each half closes its direction when it goes.
        self.whole = false;
        let (incoming, outgoing) = (self.incoming.clone(), self.outgoing.clone());
        Ok(Halves {
            reader: Box::new(PipeReader(self.incoming.clone())),
            writer: Box::new(PipeWriter(self.outgoing.clone())),
            hang_up: Box::new(move || {
                incoming.close();
                outgoing.close();
            }),
        })
    }

    fn turn_away(self, last_words: &[u8]) {
        let mut state = locked(&self.outgoing.state);
        // All of it or nothing: half a line is no line.
        let room = self.outgoing.capacity - state.bytes.len();
        if !state.closed && room >= last_words.len() {
            state.bytes.extend(last_words);
        }
        drop(state);
        // Letting go of the stream closes it, and wakes whoever reads.
    }
}

impl Drop for MemoryStream {
    fn drop(&mut self) {
        if self.whole {
            self.incoming.close();
            self.outgoing.close();
        }
    }
}

/// What arrives at a listener.
enum Knock {
    Client(MemoryStream),
    Close,
}

/// What to call when a "process" is asked to end.
type Tell = Arc<dyn Fn() + Send + Sync>;

struct Shared {
    /// The number of the claim that is held; zero if none is. Whoever
    /// changes the door or `tell` along with it holds this meanwhile, so
    /// that a crash takes all three at once.
    holder: Mutex<u64>,
    claims: AtomicU64,
    /// Where clients knock while a service listens, and the number of the
    /// claim it listens under.
    door: Mutex<Option<(u64, Sender<Knock>)>>,
    /// One for every "process" that wants to know: a service asks to be
    /// told before it claims, so there can be more than the one that
    /// holds the claim.
    tell: Mutex<Vec<Tell>>,
    /// The numbers of the claims whose services write no more. Whoever
    /// writes holds this meanwhile: a write is over before a crash, or
    /// it never happens.
    barred: Mutex<Vec<u64>>,
    /// Every pipe that was made, for cutting them all.
    pipes: Mutex<Vec<Arc<Pipe>>>,
    capacity: usize,
    stall: Duration,
    /// Whether clients find somebody else's service.
    stranger: AtomicBool,
}

/// A host in memory. Copies are the same host: a test keeps one, the
/// service on its thread another.
#[derive(Clone)]
pub struct Memory(Arc<Shared>);

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

impl Memory {
    /// A host whose connections take what a socket takes.
    pub fn new() -> Self {
        Self::with_pipes(256 * 1024, Duration::from_secs(10))
    }

    /// A host whose connections hold `capacity` bytes in each direction,
    /// and where a write to a peer that does not read fails after `stall`.
    pub fn with_pipes(capacity: usize, stall: Duration) -> Self {
        Self(Arc::new(Shared {
            holder: Mutex::new(0),
            claims: AtomicU64::new(0),
            door: Mutex::new(None),
            tell: Mutex::new(Vec::new()),
            barred: Mutex::new(Vec::new()),
            pipes: Mutex::new(Vec::new()),
            capacity,
            stall,
            stranger: AtomicBool::new(false),
        }))
    }

    /// Whether a write on a connection here is waiting for room at this
    /// moment: whoever it is for does not read.
    pub fn held_up(&self) -> bool {
        let pipes = locked(&self.0.pipes);
        pipes.iter().any(|pipe| locked(&pipe.state).waiting)
    }

    /// On how many lines here a write was given up, because whoever it
    /// was for did not read for as long as a write may stall.
    pub fn given_up(&self) -> usize {
        let pipes = locked(&self.0.pipes);
        let given_up = |pipe: &&Arc<Pipe>| locked(&pipe.state).given_up;
        pipes.iter().filter(given_up).count()
    }

    /// Asks every "process" here to end, the way the system would when
    /// the session is over.
    pub fn stop(&self) {
        // Not called with the lock held: what it calls may come back here.
        let tell = locked(&self.0.tell).clone();
        for tell in tell {
            tell();
        }
    }

    /// From here on nothing that the service which runs now writes gets
    /// to its file, and it does not notice. A change is written soon
    /// after it was made: this is for a crash that has to come before
    /// that, however long a busy machine takes to get to the crash.
    pub fn lose_what_is_written(&self) {
        let mut barred = locked(&self.0.barred);
        barred.push(*locked(&self.0.holder));
    }

    /// What a crash looks like from outside: every connection is cut
    /// without a word, nobody listens any more, the claim is free, and
    /// what was not written by now never is. The thread that stood in for
    /// the process is then told to end; it can tell nobody about it any
    /// more, and writes nothing on its way out.
    ///
    /// The claim, the door and the way to tell the "process" are taken in
    /// one step, before anybody can notice: the first thing a client does
    /// when its line is cut may be to start the next service, and nothing
    /// done here afterwards must hit that one.
    pub fn kill(&self) {
        // Held until the lines are cut: the one that dies cannot say
        // either that it has written something.
        let mut barred = locked(&self.0.barred);
        let (door, tell) = {
            let mut holder = locked(&self.0.holder);
            barred.push(*holder);
            *holder = 0;
            let tell = std::mem::take(&mut *locked(&self.0.tell));
            (locked(&self.0.door).take(), tell)
        };
        for pipe in locked(&self.0.pipes).drain(..) {
            pipe.close();
        }
        drop(barred);
        if let Some((_, door)) = door {
            let _ = door.send(Knock::Close);
        }
        for tell in tell {
            tell();
        }
    }

    /// From now on, what clients find belongs to somebody else.
    pub fn listen_as_a_stranger(&self) {
        self.0.stranger.store(true, Ordering::Relaxed);
    }

    /// Whether a service holds the claim.
    pub fn claimed(&self) -> bool {
        *locked(&self.0.holder) != 0
    }

    fn pipe(&self) -> Arc<Pipe> {
        let pipe = Arc::new(Pipe {
            state: Mutex::new(PipeState {
                bytes: VecDeque::new(),
                closed: false,
                waiting: false,
                given_up: false,
            }),
            changed: Condvar::new(),
            capacity: self.0.capacity,
            stall: self.0.stall,
        });
        locked(&self.0.pipes).push(pipe.clone());
        pipe
    }
}

/// The claim of a service in memory.
pub struct MemoryClaim {
    shared: Arc<Shared>,
    number: u64,
}

impl Drop for MemoryClaim {
    fn drop(&mut self) {
        let mut holder = locked(&self.shared.holder);
        // Not if a crash has taken it away and another holds it by now.
        if *holder == self.number {
            *holder = 0;
        }
    }
}

pub struct MemoryListener {
    shared: Arc<Shared>,
    /// The number of the claim it listens under.
    number: u64,
    knocks: Mutex<Receiver<Knock>>,
    door: Sender<Knock>,
}

impl Listener for MemoryListener {
    type Stream = MemoryStream;

    fn accept(&self) -> Result<MemoryStream, Closed> {
        match locked(&self.knocks).recv() {
            Ok(Knock::Client(stream)) => Ok(stream),
            Ok(Knock::Close) | Err(_) => Err(Closed),
        }
    }

    fn closer(&self) -> Box<dyn Fn() + Send + Sync> {
        let door = self.door.clone();
        Box::new(move || {
            let _ = door.send(Knock::Close);
        })
    }
}

impl Drop for MemoryListener {
    fn drop(&mut self) {
        let mut door = locked(&self.shared.door);
        // Not if a crash has taken it away and another listens by now.
        if door
            .as_ref()
            .is_some_and(|(number, _)| *number == self.number)
        {
            *door = None;
        }
    }
}

impl Host for Memory {
    type Claim = MemoryClaim;
    type Listener = MemoryListener;
    type Dialer = Self;

    fn claim(&self) -> Result<MemoryClaim, Fault> {
        let mut holder = locked(&self.0.holder);
        if *holder != 0 {
            return Err(Fault::Taken);
        }
        let number = self.0.claims.fetch_add(1, Ordering::Relaxed) + 1;
        *holder = number;
        Ok(MemoryClaim {
            shared: self.0.clone(),
            number,
        })
    }

    fn listen(&self, claim: &MemoryClaim) -> Result<MemoryListener, Fault> {
        let (door, knocks) = channel();
        let holder = locked(&self.0.holder);
        // A "process" that was killed has no claim to listen under: what
        // it opens now, nobody finds.
        if *holder == claim.number {
            *locked(&self.0.door) = Some((claim.number, door.clone()));
        }
        drop(holder);
        Ok(MemoryListener {
            shared: self.0.clone(),
            number: claim.number,
            knocks: Mutex::new(knocks),
            door,
        })
    }

    fn dialer(&self) -> Result<Self, Fault> {
        Ok(self.clone())
    }

    fn on_stop(&self, tell: Box<dyn Fn() + Send + Sync>) -> Result<(), Fault> {
        let holder = locked(&self.0.holder);
        locked(&self.0.tell).push(Arc::from(tell));
        drop(holder);
        Ok(())
    }

    fn saving(&self, claim: &MemoryClaim) -> Save {
        let (shared, number) = (self.0.clone(), claim.number);
        Box::new(move |config: &Config, path| {
            let barred = locked(&shared.barred);
            if barred.contains(&number) {
                return Ok(());
            }
            config.save(path)
        })
    }
}

impl Dialer for Memory {
    type Stream = MemoryStream;

    fn dial(&self) -> Result<MemoryStream, Dial> {
        let door = locked(&self.0.door).clone().ok_or(Dial::Nobody)?.1;
        if self.0.stranger.load(Ordering::Relaxed) {
            return Err(Dial::Stranger);
        }
        let (there, back) = (self.pipe(), self.pipe());
        let service = MemoryStream {
            incoming: there.clone(),
            outgoing: back.clone(),
            whole: true,
        };
        let client = MemoryStream {
            incoming: back,
            outgoing: there,
            whole: true,
        };
        let knocked = door.send(Knock::Client(service));
        knocked.map(|()| client).map_err(|_| Dial::Nobody)
    }
}

/// Starts "processes" that are whatever a test makes them.
pub struct MemoryLauncher<Start>(Start);

/// A launcher that calls `start` with the order for every service that
/// is wanted.
pub fn launcher<Start>(start: Start) -> MemoryLauncher<Start>
where
    Start: Fn(&Order) -> Result<Box<dyn Launched>, String> + Send + 'static,
{
    MemoryLauncher(start)
}

impl<Start> Launcher for MemoryLauncher<Start>
where
    Start: Fn(&Order) -> Result<Box<dyn Launched>, String> + Send + 'static,
{
    fn launch(&self, order: &Order) -> Result<Box<dyn Launched>, String> {
        (self.0)(order)
    }
}

/// A "process" that is a thread.
struct OnThread(JoinHandle<()>);

impl Launched for OnThread {
    fn ended(&mut self) -> bool {
        self.0.is_finished()
    }
}

/// Runs `process` on a thread of its own, as what a launcher started.
pub fn on_thread(process: impl FnOnce() + Send + 'static) -> Box<dyn Launched> {
    Box::new(OnThread(std::thread::spawn(process)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::contract;
    use crate::proto::Lifetime;
    use crate::server::testing::eventually;

    impl contract::Place for Memory {
        type Host = Self;

        fn stalling(stall: Duration) -> Self {
            Self::with_pipes(256 * 1024, stall)
        }

        fn host(&self) -> Self {
            self.clone()
        }
    }

    mod held_to_the_contract {
        use super::*;

        contract::every_host!(Memory);
    }

    /// A service that listens, with its claim, and one connection to it:
    /// the client's end and the service's.
    fn connected(host: &Memory) -> ((MemoryClaim, MemoryListener), Halves, Halves) {
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let client = host.dial().unwrap().split().unwrap();
        let service = listener.accept().unwrap().split().unwrap();
        ((claim, listener), client, service)
    }

    #[test]
    fn one_service_at_a_time_holds_the_claim() {
        let host = Memory::new();
        assert!(!host.claimed());
        let claim = host.claim().unwrap();
        assert!(host.claimed());
        assert_eq!(host.claim().err(), Some(Fault::Taken));
        drop(claim);
        assert!(!host.claimed());
        let _again = host.claim().unwrap();
    }

    #[test]
    fn nobody_answers_where_no_service_listens() {
        let host = Memory::default();
        assert_eq!(host.dial().err(), Some(Dial::Nobody));
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        assert!(host.dialer().unwrap().dial().is_ok());
        // A listener that was closed hands out nobody, and one that is
        // gone is nobody.
        (listener.closer())();
        assert!(listener.accept().is_ok());
        assert_eq!(listener.accept().err(), Some(Closed));
        drop(listener);
        assert_eq!(host.dial().err(), Some(Dial::Nobody));
    }

    #[test]
    fn a_listener_of_somebody_else_is_a_stranger() {
        let host = Memory::new();
        let claim = host.claim().unwrap();
        let _listener = host.listen(&claim).unwrap();
        host.listen_as_a_stranger();
        assert_eq!(host.dial().err(), Some(Dial::Stranger));
    }

    #[test]
    fn bytes_cross_in_both_directions_and_the_end_is_noticed() {
        let host = Memory::new();
        let (_listening, mut client, mut service) = connected(&host);
        client.writer.write_all(b"hello").unwrap();
        client.writer.flush().unwrap();
        let mut heard = [0; 16];
        assert_eq!(service.reader.read(&mut heard).unwrap(), 5);
        assert_eq!(&heard[..5], b"hello");
        service.writer.write_all(b"welcome").unwrap();
        assert_eq!(client.reader.read(&mut heard[..3]).unwrap(), 3);
        assert_eq!(client.reader.read(&mut heard).unwrap(), 4);

        // What was written before hanging up still arrives; then
        // nothing does, and nothing can be written.
        service.writer.write_all(b"bye").unwrap();
        (service.hang_up)();
        assert_eq!(client.reader.read(&mut heard).unwrap(), 3);
        assert_eq!(client.reader.read(&mut heard).unwrap(), 0);
        let refused = client.writer.write(b"more").unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::BrokenPipe);
    }

    #[test]
    fn hanging_up_wakes_whoever_waits_and_so_does_letting_go() {
        let host = Memory::new();
        let (_listening, client, mut service) = connected(&host);
        let waiting = std::thread::spawn(move || service.reader.read(&mut [0; 8]).unwrap());
        (client.hang_up)();
        assert_eq!(waiting.join().unwrap(), 0);

        let (_listening, client, mut service) = connected(&Memory::new());
        let waiting = std::thread::spawn(move || service.reader.read(&mut [0; 8]).unwrap());
        drop(client);
        assert_eq!(waiting.join().unwrap(), 0);
    }

    #[test]
    fn a_connection_that_is_let_go_of_before_it_is_used_is_closed() {
        let host = Memory::new();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let mut client = host.dial().unwrap().split().unwrap();
        drop(listener.accept().unwrap());
        assert_eq!(client.reader.read(&mut [0; 8]).unwrap(), 0);
    }

    #[test]
    fn a_connection_that_is_turned_away_is_told_why_and_never_waited_for() {
        // Lines that hold little, and writes that would wait for longer
        // than a test runs.
        let host = Memory::with_pipes(8, Duration::from_secs(3600));
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        // It has said something that nobody reads.
        let mut client = host.dial().unwrap().split().unwrap();
        client.writer.write_all(b"hello\n").unwrap();
        listener.accept().unwrap().turn_away(b"no room\n");
        let mut heard = Vec::new();
        client.reader.read_to_end(&mut heard).unwrap();
        assert_eq!(heard, b"no room\n");
        // What does not fit is not waited for, and not said by halves.
        let mut client = host.dial().unwrap().split().unwrap();
        listener.accept().unwrap().turn_away(b"no room at all\n");
        client.reader.read_to_end(&mut heard).unwrap();
        assert_eq!(heard, b"no room\n");
        // Nor is anything said to one that has gone already.
        drop(host.dial().unwrap());
        listener.accept().unwrap().turn_away(b"no room\n");
        assert_eq!((host.given_up(), host.held_up()), (0, false));
    }

    #[test]
    fn a_write_to_somebody_who_does_not_read_fails_after_a_while() {
        let host = Memory::with_pipes(8, Duration::from_millis(30));
        let (_listening, mut client, mut service) = connected(&host);
        // As much as fits is taken, and no more.
        assert_eq!(client.writer.write(b"0123456789").unwrap(), 8);
        assert_eq!(host.given_up(), 0);
        let started = Instant::now();
        let stalled = client.writer.write(b"89").unwrap_err();
        assert_eq!(stalled.kind(), ErrorKind::WouldBlock);
        assert!(started.elapsed() >= Duration::from_millis(30));
        assert_eq!((host.given_up(), host.held_up()), (1, false));

        // Once the other end has read, there is room again.
        let mut heard = [0; 4];
        service.reader.read_exact(&mut heard).unwrap();
        client.writer.write_all(b"89").unwrap();
        assert_eq!(&heard, b"0123");
    }

    #[test]
    fn a_write_waits_for_somebody_who_reads_late() {
        // For longer than a test runs: what ends the wait is the reading.
        let host = Memory::with_pipes(8, Duration::from_secs(3600));
        let (_listening, mut client, mut service) = connected(&host);
        client.writer.write_all(b"01234567").unwrap();
        assert!(!host.held_up());
        let writing = std::thread::spawn(move || {
            client.writer.write_all(b"89").unwrap();
            client
        });
        eventually("the write to wait", || host.held_up().then_some(()));
        let mut heard = [0; 10];
        service.reader.read_exact(&mut heard).unwrap();
        let _client = writing.join().unwrap();
        assert_eq!(&heard, b"0123456789");
        assert_eq!((host.given_up(), host.held_up()), (0, false));
    }

    #[test]
    fn a_crash_cuts_every_connection_and_frees_the_claim() {
        let host = Memory::new();
        let told = Arc::new(AtomicBool::new(false));
        let tell = told.clone();
        host.on_stop(Box::new(move || tell.store(true, Ordering::Relaxed)))
            .unwrap();
        let ((claim, listener), mut client, _service) = connected(&host);
        assert_eq!(host.claim().err(), Some(Fault::Taken));

        host.kill();
        assert_eq!(client.reader.read(&mut [0; 8]).unwrap(), 0);
        assert_eq!(listener.accept().err(), Some(Closed));
        assert_eq!(host.dial().err(), Some(Dial::Nobody));
        assert!(told.load(Ordering::Relaxed));
        // The next service can claim at once ...
        assert!(!host.claimed());
        let next = host.claim().unwrap();
        let listening = host.listen(&next).unwrap();
        // ... and keeps its claim and its place when the one that crashed
        // lets go of what it thinks it still holds.
        drop((claim, listener));
        assert!(host.claimed());
        assert!(host.dial().is_ok());
        assert!(listening.accept().is_ok());
        drop((listening, next));
        assert!(!host.claimed());
        assert_eq!(host.dial().err(), Some(Dial::Nobody));
    }

    #[test]
    fn a_service_that_crashed_writes_nothing_any_more() {
        let name = format!("deinklang-memory-test-{}.toml", std::process::id());
        let file = std::env::temp_dir().join(name);
        let warmer = |warmth| {
            let mut config = Config::default();
            config.macros.warmth = warmth;
            config
        };
        let host = Memory::new();
        let ended = host.claim().unwrap();
        let ended_saves = host.saving(&ended);
        drop(ended);
        let crashes = host.claim().unwrap();
        let crashed_saves = host.saving(&crashes);
        crashed_saves(&warmer(0.1), &file).unwrap();
        assert_eq!(Config::load(&file).unwrap(), warmer(0.1));

        host.kill();
        crashed_saves(&warmer(0.2), &file).unwrap();
        assert_eq!(Config::load(&file).unwrap(), warmer(0.1));
        // This is about the one that crashed: not about the next one, nor
        // about one that gave its claim back before.
        let next = host.claim().unwrap();
        let next_saves = host.saving(&next);
        next_saves(&warmer(0.3), &file).unwrap();
        assert_eq!(Config::load(&file).unwrap(), warmer(0.3));
        ended_saves(&warmer(0.4), &file).unwrap();
        assert_eq!(Config::load(&file).unwrap(), warmer(0.4));

        // What is lost before a crash is lost for the one that runs.
        host.lose_what_is_written();
        next_saves(&warmer(0.5), &file).unwrap();
        assert_eq!(Config::load(&file).unwrap(), warmer(0.4));
        assert!(host.claimed());
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_crash_hits_the_service_that_runs_and_not_the_one_started_in_its_place() {
        let host = Memory::new();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        // The first thing a client does when its line is cut: it starts
        // the next service, from inside the crash as far as the one that
        // crashes can tell.
        let told = Arc::new(AtomicBool::new(false));
        let next_told = Arc::new(AtomicBool::new(false));
        let next = Arc::new(Mutex::new(None));
        let restart = {
            let (host, told, next) = (host.clone(), told.clone(), next.clone());
            let next_told = next_told.clone();
            move || {
                told.store(true, Ordering::Relaxed);
                let claim = host.claim().expect("the claim is free by now");
                let listener = host.listen(&claim).unwrap();
                let next_told = next_told.clone();
                let tell = Box::new(move || next_told.store(true, Ordering::Relaxed));
                host.on_stop(tell).unwrap();
                *locked(&next) = Some((claim, listener));
            }
        };
        host.on_stop(Box::new(restart)).unwrap();

        host.kill();
        assert!(told.load(Ordering::Relaxed));
        // Nothing of the crash reached the next one: it holds the claim,
        // listens, and was not told to end.
        assert!(locked(&next).is_some() && host.claimed());
        assert!(host.dial().is_ok());
        assert!(!next_told.load(Ordering::Relaxed));
        // Nor does what the first one still does on its way out. What it
        // opens now, nobody finds.
        let late = host.listen(&claim).unwrap();
        drop((late, listener, claim));
        assert!(host.claimed() && host.dial().is_ok());
        // The next one is told when it is its turn.
        host.stop();
        assert!(next_told.load(Ordering::Relaxed));
    }

    #[test]
    fn a_client_that_starts_the_next_service_as_its_line_is_cut_does_not_get_it_killed() {
        let host = Memory::new();
        let ((claim, listener), mut client, _service) = connected(&host);
        // The one that crashes is told only when the next one is there:
        // whatever the crash still does then would hit that one, if it
        // hit anything.
        let (there, next_is_there) = channel::<()>();
        let next_is_there = Mutex::new(next_is_there);
        let wait = move || {
            let _ = locked(&next_is_there).recv();
        };
        host.on_stop(Box::new(wait)).unwrap();
        let next_told = Arc::new(AtomicBool::new(false));
        let restarting = {
            let (host, next_told) = (host.clone(), next_told.clone());
            std::thread::spawn(move || {
                // The end of the line is the first a client hears of it.
                assert_eq!(client.reader.read(&mut [0; 8]).unwrap(), 0);
                let claim = host.claim().expect("the claim is free by now");
                let listener = host.listen(&claim).unwrap();
                let tell = Box::new(move || next_told.store(true, Ordering::Relaxed));
                host.on_stop(tell).unwrap();
                drop(there);
                (claim, listener)
            })
        };
        host.kill();
        let next = restarting.join().unwrap();
        assert!(host.claimed() && host.dial().is_ok());
        assert!(!next_told.load(Ordering::Relaxed));
        drop((claim, listener));
        assert!(host.claimed() && host.dial().is_ok());
        drop(next);
        assert!(!host.claimed());
    }

    #[test]
    fn asking_to_stop_reaches_whoever_wants_to_know() {
        let host = Memory::new();
        // Nobody wants to know yet.
        host.stop();
        let told = Arc::new(AtomicBool::new(false));
        let tell = told.clone();
        host.on_stop(Box::new(move || tell.store(true, Ordering::Relaxed)))
            .unwrap();
        host.stop();
        assert!(told.load(Ordering::Relaxed));
        // Every "process" that wants to know is told, not only the last
        // that said so.
        let also_told = Arc::new(AtomicBool::new(false));
        let tell = also_told.clone();
        host.on_stop(Box::new(move || tell.store(true, Ordering::Relaxed)))
            .unwrap();
        told.store(false, Ordering::Relaxed);
        host.stop();
        assert!(told.load(Ordering::Relaxed) && also_told.load(Ordering::Relaxed));
        // Nothing to cut loose from in here.
        host.detach();
    }

    #[test]
    fn what_a_launcher_starts_is_a_thread_that_can_be_asked_whether_it_ended() {
        let (go, wait) = channel::<()>();
        let wait = Mutex::new(Some(wait));
        let launcher = launcher(move |order| {
            if order.lifetime == Lifetime::Stays {
                return Err(format!("no room for {:?}", order.config_file));
            }
            let wait = locked(&wait).take();
            Ok(on_thread(move || {
                let _ = wait.map(|wait| wait.recv());
            }))
        });
        let staying = Order {
            lifetime: Lifetime::Stays,
            config_file: Some("a.toml".into()),
        };
        assert_eq!(
            launcher.launch(&staying).err(),
            Some("no room for Some(\"a.toml\")".into())
        );
        let its_own = Order::lasting(Lifetime::WithWindows);
        let mut launched = launcher.launch(&its_own).unwrap();
        assert!(!launched.ended());
        go.send(()).unwrap();
        while !launched.ended() {
            std::thread::yield_now();
        }
    }
}
