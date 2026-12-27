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

use super::{Closed, Dial, Dialer, Fault, Halves, Host, Launched, Launcher, Listener, Stream};
use crate::proto::Lifetime;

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
                return Err(ErrorKind::WouldBlock.into());
            };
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

struct Shared {
    /// The number of the claim that is held; zero if none is.
    holder: Mutex<u64>,
    claims: AtomicU64,
    /// Where clients knock while a service listens.
    door: Mutex<Option<Sender<Knock>>>,
    /// What to call when the "process" is asked to end.
    tell: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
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
            tell: Mutex::new(None),
            pipes: Mutex::new(Vec::new()),
            capacity,
            stall,
            stranger: AtomicBool::new(false),
        }))
    }

    /// Asks the service to end, the way the system would.
    pub fn stop(&self) {
        if let Some(tell) = locked(&self.0.tell).as_ref() {
            tell();
        }
    }

    /// What a crash looks like from outside: every connection is cut
    /// without a word, nobody listens any more, and the claim is free.
    /// The thread that stood in for the process is then told to end; it
    /// can tell nobody about it any more.
    pub fn kill(&self) {
        for pipe in locked(&self.0.pipes).drain(..) {
            pipe.close();
        }
        if let Some(door) = locked(&self.0.door).take() {
            let _ = door.send(Knock::Close);
        }
        *locked(&self.0.holder) = 0;
        self.stop();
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
        *locked(&self.shared.door) = None;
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

    fn listen(&self, _claim: &MemoryClaim) -> Result<MemoryListener, Fault> {
        let (door, knocks) = channel();
        *locked(&self.0.door) = Some(door.clone());
        Ok(MemoryListener {
            shared: self.0.clone(),
            knocks: Mutex::new(knocks),
            door,
        })
    }

    fn dialer(&self) -> Result<Self, Fault> {
        Ok(self.clone())
    }

    fn on_stop(&self, tell: Box<dyn Fn() + Send + Sync>) -> Result<(), Fault> {
        *locked(&self.0.tell) = Some(tell);
        Ok(())
    }
}

impl Dialer for Memory {
    type Stream = MemoryStream;

    fn dial(&self) -> Result<MemoryStream, Dial> {
        let door = locked(&self.0.door).clone().ok_or(Dial::Nobody)?;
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

/// A launcher that calls `start` for every service that is wanted.
pub fn launcher<Start>(start: Start) -> MemoryLauncher<Start>
where
    Start: Fn(Lifetime) -> Result<Box<dyn Launched>, String> + Send + 'static,
{
    MemoryLauncher(start)
}

impl<Start> Launcher for MemoryLauncher<Start>
where
    Start: Fn(Lifetime) -> Result<Box<dyn Launched>, String> + Send + 'static,
{
    fn launch(&self, lifetime: Lifetime) -> Result<Box<dyn Launched>, String> {
        (self.0)(lifetime)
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
    fn a_write_to_somebody_who_does_not_read_fails_after_a_while() {
        let host = Memory::with_pipes(8, Duration::from_millis(30));
        let (_listening, mut client, mut service) = connected(&host);
        // As much as fits is taken, and no more.
        assert_eq!(client.writer.write(b"0123456789").unwrap(), 8);
        let started = Instant::now();
        let stalled = client.writer.write(b"89").unwrap_err();
        assert_eq!(stalled.kind(), ErrorKind::WouldBlock);
        assert!(started.elapsed() >= Duration::from_millis(30));

        // Once the other end reads, there is room again.
        let reading = std::thread::spawn(move || {
            let mut heard = [0; 4];
            service.reader.read_exact(&mut heard).unwrap();
            (heard, service)
        });
        client.writer.write_all(b"89").unwrap();
        let (heard, _service) = reading.join().unwrap();
        assert_eq!(&heard, b"0123");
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
        // ... and keeps its claim when the one that crashed lets go of
        // what it thinks it still holds.
        drop((claim, listener));
        assert!(host.claimed());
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
        // Nothing to cut loose from in here.
        host.detach();
    }

    #[test]
    fn what_a_launcher_starts_is_a_thread_that_can_be_asked_whether_it_ended() {
        let (go, wait) = channel::<()>();
        let wait = Mutex::new(Some(wait));
        let launcher = launcher(move |lifetime| {
            if lifetime == Lifetime::Stays {
                return Err("no room".into());
            }
            let wait = locked(&wait).take();
            Ok(on_thread(move || {
                let _ = wait.map(|wait| wait.recv());
            }))
        });
        assert_eq!(
            launcher.launch(Lifetime::Stays).err().as_deref(),
            Some("no room")
        );
        let mut launched = launcher.launch(Lifetime::WithWindows).unwrap();
        assert!(!launched.ended());
        go.send(()).unwrap();
        while !launched.ended() {
            std::thread::yield_now();
        }
    }
}
