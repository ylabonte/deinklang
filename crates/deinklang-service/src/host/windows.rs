//! The service's platform layer for Windows: a lock file in the user's
//! local application data, and a named pipe that carries the user's
//! identifier (SID) in its name.
//!
//! The program has no service here yet: on Windows [`super::Native`] is still
//! the layer that has nothing, because a service there needs to be told of
//! the end of the session first ([`Host::on_stop`]). What it does use is the
//! lock ([`Host::claim`]): until then a window does the processing itself, and
//! it has to be the only one, as a service has to be.
//!
//! # Who may reach the service
//!
//! The access list of the pipe admits the user and nobody else, and Windows
//! applies it when a client opens the pipe, so whoever the listener hears
//! of has passed it. That list is one for all instances of a pipe, and the
//! name of a pipe is free for whoever comes first: another program may have
//! made the pipe, with a list of its own. So both ends look at what is in
//! force, the service before it listens and with every further instance, a
//! client before it says a word. Owner, access list and label all have to be
//! what this module gives a pipe. Nobody whom they shut out can make one like
//! that: Windows lets nobody name another user as the owner without special
//! rights, or give a label above their own level.
//!
//! So programs find each other only if they agree on all three. Whoever
//! changes the description in `Pipe::new` parts the windows of one version
//! from the services of another, which are strangers to each other then.
//!
//! # Why the pipe's name is not claimed
//!
//! Windows can be asked to create a pipe only if there is none of that name
//! (`FILE_FLAG_FIRST_PIPE_INSTANCE`). That is not asked here, because the
//! name outlives a service: it stays for as long as anybody holds an end of
//! a connection, and a window whose service crashed may hold one for
//! a while. The next service would then find its name taken by nobody. What
//! makes a service the only one is the lock; whoever holds that adds an
//! instance to what is there, and looks whose it is.

use std::fs::{File, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use deinklang_windows::security::{self, Access, Descriptor};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, NAMED_PIPE_MODE, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CreateEventW, DETACHED_PROCESS, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR};

use super::{
    CLAIM_PATIENCE, Closed, Dial, Dialer, Fault, Halves, Host, Listener, NoPlace, STALL, Stream,
};
use crate::paths;

const LOCK: &str = "service.lock";

/// How long to wait before something that may pass is tried again.
const PAUSE: Duration = Duration::from_millis(50);
/// How long a client waits for a service that holds its lock and has no
/// instance free. Mostly it is about to make the next one. But it may be
/// ending: then it no longer listens, its connections keep the pipe there,
/// and it holds the lock until it has let go of the microphone. So this is as
/// long as a service is given to end ([`crate::client::Patience::quit`]).
const BUSY_PATIENCE: Duration = Duration::from_secs(5);
/// What kind of pipe it is: one of bytes, and not for other machines.
const KIND: NAMED_PIPE_MODE = NAMED_PIPE_MODE(
    PIPE_TYPE_BYTE.0 | PIPE_READMODE_BYTE.0 | PIPE_WAIT.0 | PIPE_REJECT_REMOTE_CLIENTS.0,
);
/// How much a pipe holds in each direction: the longest line of the
/// protocol, so that one can be said without waiting.
const BUFFER: u32 = 64 * 1024;
/// How much is written at a time. Windows says of a write that it is
/// finished or not, and nothing in between, so this much has to be read
/// within the stall time for a peer to count as one that reads.
const PIECE: usize = 16 * 1024;

fn system(path: &Path, error: &std::io::Error) -> Fault {
    Fault::System {
        path: path.to_owned(),
        words: error.to_string(),
    }
}

/// What the system answered about `path`, or what it refused.
fn at<T>(path: &Path, answer: std::io::Result<T>) -> Result<T, Fault> {
    answer.map_err(|error| system(path, &error))
}

fn is(error: &std::io::Error, code: WIN32_ERROR) -> bool {
    error.raw_os_error() == Some(code.0 as i32)
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes over a handle that was just made.
///
/// # Safety
///
/// `handle` has to be open, and nobody else may close it.
unsafe fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: by the contract above.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// Something to wait for. Once set it stays set, but for the event of an
/// operation, which Windows takes back when the next one begins.
struct Event(OwnedHandle);

impl Event {
    fn new() -> std::io::Result<Self> {
        // SAFETY: no pointers are handed over, and the handle is ours.
        let made = unsafe { owned(CreateEventW(None, true, false, PCWSTR::null())?) };
        Ok(Self(made))
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    fn set(&self) {
        // SAFETY: the handle is open for as long as `self` lives. With one
        // that is, there is nothing that could fail.
        let _ = unsafe { SetEvent(self.handle()) };
    }

    /// Whether it is set, after waiting for that for `patience` at the most.
    fn wait(&self, patience: Duration) -> bool {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.handle(), milliseconds(patience)) == WAIT_OBJECT_0 }
    }
}

/// Rounded up, so that whoever waits for the rest of a time does not ask for
/// none of it over and over.
fn milliseconds(patience: Duration) -> u32 {
    let time = patience.as_nanos().div_ceil(1_000_000);
    // The highest number means for ever.
    u32::try_from(time).map_or(INFINITE - 1, |time| time.min(INFINITE - 1))
}

/// Has `wait` wait for this many milliseconds until something came of it or
/// `patience` has really run out; without patience for as long as it takes.
/// Windows counts such a wait in ticks of its clock, usually 15.6 ms long, and
/// may end it up to one of them early.
fn wait_out(patience: Option<Duration>, mut wait: impl FnMut(u32) -> WAIT_EVENT) -> WAIT_EVENT {
    let Some(patience) = patience else {
        return wait(INFINITE);
    };
    let started = Instant::now();
    let mut left = patience;
    loop {
        let woken = wait(milliseconds(left));
        left = patience.saturating_sub(started.elapsed());
        if woken != WAIT_TIMEOUT || left.is_zero() {
            return woken;
        }
    }
}

/// What came of an operation on a pipe.
enum Outcome {
    /// It is done, with this many bytes.
    Done(usize),
    /// What to stop for came first.
    Stopped,
    /// It took too long.
    Late,
    Refused(std::io::Error),
}

/// Starts an operation on `pipe` and waits until it is over, `stop` is set
/// or `patience` has run out; without patience for as long as it takes.
/// `done` is the operation's own event.
///
/// `start` is handed what Windows calls an overlapped structure. Windows
/// writes to that, and to the buffer of the operation, until the operation
/// is over. So this does not return before it is: one that is given up is
/// cancelled, and its end waited for. If it was finished in the last moment
/// after all, it counts as done, and no byte that was read is lost.
fn perform(
    pipe: &OwnedHandle,
    done: &Event,
    stop: &Event,
    patience: Option<Duration>,
    start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>,
) -> Outcome {
    let pipe = HANDLE(pipe.as_raw_handle());
    let mut work = OVERLAPPED {
        hEvent: done.handle(),
        ..OVERLAPPED::default()
    };
    let work = &raw mut work;
    let mut given_up = None;
    if let Err(error) = start(pipe, work) {
        let error = std::io::Error::from(error);
        if !is(&error, ERROR_IO_PENDING) {
            return Outcome::Refused(error);
        }
        // The operation first: if both are set, it is the one that counts.
        let either = [done.handle(), stop.handle()];
        // SAFETY: both events are open for the duration of the call.
        let wait = |time| unsafe { WaitForMultipleObjects(&either, false, time) };
        let woken = wait_out(patience, wait);
        if woken != WAIT_OBJECT_0 {
            let late = woken == WAIT_TIMEOUT;
            given_up = Some(if late {
                Outcome::Late
            } else {
                Outcome::Stopped
            });
            // SAFETY: the operation was started on this handle with this
            // structure. That there is nothing left to cancel is no failure.
            let _ = unsafe { CancelIoEx(pipe, Some(work)) };
        }
    }
    let mut bytes = 0;
    // SAFETY: as above. This returns when the operation is over, and from
    // then on nobody writes to the structure or the buffer any more.
    let result = unsafe { GetOverlappedResult(pipe, work, &mut bytes, true) };
    match (result, given_up) {
        (Ok(()), _) => Outcome::Done(bytes as usize),
        (Err(_), Some(given_up)) => given_up,
        (Err(error), None) => Outcome::Refused(error.into()),
    }
}

/// The pipe by its name: how it is made and how it is opened.
#[derive(Clone)]
struct Pipe {
    /// `\\.\pipe\...`, for Windows and for people.
    name: HSTRING,
    path: PathBuf,
    /// Whose it is and who may open it, in Windows' notation.
    access: String,
}

impl Pipe {
    /// The pipe called `name`, which belongs to `owner` and which `user` may
    /// use. The two are the same but in tests.
    fn new(name: &str, owner: &str, user: &str) -> Self {
        let path = format!(r"\\.\pipe\{name}");
        Self {
            name: HSTRING::from(&path),
            path: path.into(),
            // The owner is named, because a process with administrator
            // rights would otherwise make the group of the administrators the
            // owner, and no client would know whose it is. `P`: nothing is
            // handed down. Nobody comes in through the network (`NU`), which
            // the pipe refuses once more by itself. That also shuts out the
            // user's own programs in a session that counts as one from the
            // network, as one through SSH does.
            //
            // The label (`ML`) keeps out what runs below the ordinary level
            // (`ME`), such as the part of a browser that shows pages: from
            // reading, writing and executing. Nobody executes a pipe, but
            // that right includes reading the attributes and the access list
            // and waiting (Learn, "File Security and Access Rights"), and a
            // label withholds only the rights it names (MS-DTYP,
            // "MandatoryIntegrityCheck Algorithm Pseudocode"). Without `NX`
            // such a program could open the pipe for no more than that. It
            // could say and read nothing, but would be a client all the same,
            // and by coming again and again leave no room for any other.
            //
            // The level is said, so that the pipe of a service with
            // administrator rights has no higher one and is open to an
            // ordinary window.
            //
            // The rights are those Windows keeps for "everything" (`FA`),
            // so that what is in force can be compared with this.
            access: format!("O:{owner}D:P(D;;FA;;;NU)(A;;FA;;;{user})S:(ML;;NWNRNX;;;ME)"),
        }
    }

    fn fault(&self, error: &std::io::Error) -> Fault {
        // Whoever has the name does not let us in, or has made a pipe of so
        // many instances and no more. Ours has no such limit: it is not ours.
        if is(error, ERROR_ACCESS_DENIED) || is(error, ERROR_PIPE_BUSY) {
            return self.not_ours();
        }
        system(&self.path, error)
    }

    fn not_ours(&self) -> Fault {
        Fault::NoPlace(NoPlace::NameTaken(self.path.clone()))
    }

    /// Whether the pipe that was opened is the user's, and open to nobody
    /// to whom ours would not be.
    fn is_ours(&self, opened: &OwnedHandle) -> std::io::Result<bool> {
        let ours = Descriptor::new(&self.access)?.access()?;
        Ok(Access::to(opened.as_handle())? == ours)
    }

    /// One more instance, for one more client, of a pipe that is ours.
    fn instance(&self) -> Result<OwnedHandle, Fault> {
        let made = self.create()?;
        // The access list counts for the first instance only. If the pipe
        // was there and somebody else made it, theirs is in force. A client
        // that comes in between is hung up on.
        match self.is_ours(&made) {
            Ok(true) => Ok(made),
            Ok(false) => Err(self.not_ours()),
            Err(error) => Err(self.fault(&error)),
        }
    }

    /// One more instance, of whatever pipe has the name.
    fn create(&self) -> Result<OwnedHandle, Fault> {
        self.create_as(KIND, PIPE_UNLIMITED_INSTANCES)
    }

    /// The same with the kind and the greatest number of instances said,
    /// which differ from ours in tests only.
    fn create_as(&self, kind: NAMED_PIPE_MODE, most: u32) -> Result<OwnedHandle, Fault> {
        let access = Descriptor::new(&self.access).map_err(|error| self.fault(&error))?;
        // All instances of a pipe have to agree on its kind, their number
        // and the time-out, those of an older service that are still there
        // included. So none of these depends on anything.
        //
        // SAFETY: name and attributes are valid for the duration of the call.
        let made = unsafe {
            CreateNamedPipeW(
                &self.name,
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                kind,
                most,
                BUFFER,
                BUFFER,
                0,
                Some(&access.attributes()),
            )
        };
        if made == INVALID_HANDLE_VALUE {
            return Err(self.fault(&std::io::Error::last_os_error()));
        }
        // SAFETY: it was just made, for us.
        Ok(unsafe { owned(made) })
    }

    /// Opens a client's end.
    fn open(&self) -> std::io::Result<OwnedHandle> {
        self.open_for((GENERIC_READ | GENERIC_WRITE).0)
    }

    /// The same with the rights said, which are others in tests only.
    fn open_for(&self, rights: u32) -> std::io::Result<OwnedHandle> {
        // Whoever listens learns who we are and cannot act in our name,
        // which it otherwise could (Learn, "Impersonating a Named Pipe
        // Client").
        let guarded = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        // SAFETY: the name is valid for the duration of the call, and the
        // handle is ours.
        unsafe {
            Ok(owned(CreateFileW(
                &self.name,
                rights,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                guarded,
                None,
            )?))
        }
    }
}

/// The service's place on Windows.
pub struct Windows {
    /// The directory that holds the lock.
    directory: PathBuf,
    pipe: Pipe,
    stall: Duration,
    /// How long a claim waits for a service that is just ending.
    patience: Duration,
}

impl Windows {
    /// The place of the user's one service. The lock is in
    /// `%LOCALAPPDATA%\deinklang`, which Windows keeps for the user alone.
    pub fn for_this_user() -> Result<Self, Fault> {
        let missing = Fault::NoPlace(NoPlace::NotSet(paths::STATE_VARIABLE));
        let directory = paths::state_dir().ok_or(missing)?;
        let user = at(Path::new("the user's identifier"), security::own_sid())?;
        let pipe = Pipe::new(&format!("deinklang-{user}"), &user, &user);
        Ok(Self::at(directory, pipe))
    }

    fn at(directory: PathBuf, pipe: Pipe) -> Self {
        Self {
            directory,
            pipe,
            stall: STALL,
            patience: CLAIM_PATIENCE,
        }
    }

    fn lock_file(&self) -> PathBuf {
        self.directory.join(LOCK)
    }
}

/// The lock that makes a process the one service of its user. Windows lets
/// go of it when the process ends, however it ends. The file stays.
pub struct Lock {
    _file: File,
}

/// Whether some service holds the claim on `lock`.
fn claimed(lock: &Path) -> Result<bool, Fault> {
    let file = match File::open(lock) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        opened => at(lock, opened)?,
    };
    // Shared, and let go of with the file at once. A service that is just
    // starting tries for longer than this takes.
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(system(lock, &error)),
    }
}

/// Whether the other end of `pipe` is still there after `patience`, or has
/// something to say, as a service that is full has.
fn stays(pipe: &OwnedHandle, done: &Event, stop: &Event, patience: Duration) -> bool {
    let mut heard = [0];
    let start = |pipe, work| {
        // SAFETY: buffer and structure are left alone until the operation is
        // over, which `perform` waits for.
        unsafe { ReadFile(pipe, Some(&mut heard), None, Some(work)) }
    };
    !matches!(
        perform(pipe, done, stop, Some(patience), start),
        Outcome::Refused(_)
    )
}

/// A connection as its users share it.
struct Line {
    /// Nothing once it was hung up on. Whoever reads or writes holds on to
    /// the pipe meanwhile, so the last of them closes it.
    pipe: Mutex<Option<Arc<OwnedHandle>>>,
    /// Set when it is hung up on.
    over: Event,
}

impl Line {
    fn pipe(&self) -> Option<Arc<OwnedHandle>> {
        locked(&self.pipe).clone()
    }

    /// Closes this end, once nobody is using it any more, and wakes who is.
    /// Not with `DisconnectNamedPipe`, which throws away what the other end
    /// has not read yet: closing leaves it that.
    fn hang_up(&self) {
        let pipe = locked(&self.pipe).take();
        self.over.set();
        drop(pipe);
    }
}

pub struct PipeStream {
    line: Line,
    stall: Duration,
}

impl PipeStream {
    fn new(pipe: OwnedHandle, stall: Duration) -> std::io::Result<Self> {
        let line = Line {
            pipe: Mutex::new(Some(Arc::new(pipe))),
            over: Event::new()?,
        };
        Ok(Self { line, stall })
    }
}

struct PipeReader {
    line: Arc<Line>,
    done: Event,
}

impl Read for PipeReader {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let Some(pipe) = self.line.pipe() else {
            return Ok(0);
        };
        let start = |pipe, work| {
            // SAFETY: as in `stays`.
            unsafe { ReadFile(pipe, Some(into), None, Some(work)) }
        };
        match perform(&pipe, &self.done, &self.line.over, None, start) {
            Outcome::Done(count) => Ok(count),
            Outcome::Stopped | Outcome::Late => Ok(0),
            // The other end has gone, and everything it said was read.
            Outcome::Refused(error) if is(&error, ERROR_BROKEN_PIPE) => Ok(0),
            Outcome::Refused(error) => Err(error),
        }
    }
}

struct PipeWriter {
    line: Arc<Line>,
    done: Event,
    stall: Duration,
}

impl Write for PipeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        // Not even begun: the other end would read a write of nothing as
        // the end of the line.
        if bytes.is_empty() {
            return Ok(0);
        }
        let pipe = self.line.pipe().ok_or(ErrorKind::BrokenPipe)?;
        let piece = &bytes[..bytes.len().min(PIECE)];
        let start = |pipe, work| {
            // SAFETY: as in `stays`.
            unsafe { WriteFile(pipe, Some(piece), None, Some(work)) }
        };
        match perform(&pipe, &self.done, &self.line.over, Some(self.stall), start) {
            Outcome::Done(count) => Ok(count),
            Outcome::Stopped => Err(ErrorKind::BrokenPipe.into()),
            // Whoever is at the other end does not read.
            Outcome::Late => Err(ErrorKind::WouldBlock.into()),
            Outcome::Refused(error) => Err(error),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        // Nothing is held back here. `FlushFileBuffers` would wait until
        // the other end has read everything, for as long as that takes.
        Ok(())
    }
}

impl Stream for PipeStream {
    fn split(self) -> std::io::Result<Halves> {
        let line = Arc::new(self.line);
        let (read, written) = (Event::new()?, Event::new()?);
        Ok(Halves {
            reader: Box::new(PipeReader {
                line: line.clone(),
                done: read,
            }),
            writer: Box::new(PipeWriter {
                line: line.clone(),
                done: written,
                stall: self.stall,
            }),
            hang_up: Box::new(move || line.hang_up()),
        })
    }

    fn turn_away(self, last_words: &[u8]) {
        let (Some(pipe), Ok(done)) = (self.line.pipe(), Event::new()) else {
            return;
        };
        let start = |pipe, work| {
            // SAFETY: as in `stays`.
            unsafe { WriteFile(pipe, Some(last_words), None, Some(work)) }
        };
        // One write and no patience: a pipe that was only just made has room
        // for a line, and what it has no room for is cancelled.
        let _ = perform(&pipe, &done, &self.line.over, Some(Duration::ZERO), start);
        // Closed by letting go of it, which leaves the other end what was
        // written.
    }
}

pub struct PipeListener {
    pipe: Pipe,
    /// The instance the next client gets. It is there before the client
    /// before it is handed out, so that whoever comes finds one. Nothing if
    /// Windows had none left; then it is tried again.
    next: Mutex<Option<OwnedHandle>>,
    connected: Event,
    closed: Arc<Event>,
    stall: Duration,
}

impl PipeListener {
    /// Waits until a client comes to the instance `pipe`, or the listener is
    /// closed.
    fn client(&self, pipe: &OwnedHandle) -> Outcome {
        let start = |pipe, work| {
            // SAFETY: the structure is left alone until the operation is
            // over, which `perform` waits for.
            unsafe { ConnectNamedPipe(pipe, Some(work)) }
        };
        perform(pipe, &self.connected, &self.closed, None, start)
    }

    /// [`Listener::accept`], with `client` to wait for one at an instance.
    fn accept_with(&self, client: impl Fn(&OwnedHandle) -> Outcome) -> Result<PipeStream, Closed> {
        let mut next = locked(&self.next);
        while !self.closed.wait(Duration::ZERO) {
            let instance = next.take().or_else(|| self.pipe.instance().ok());
            let Some(pipe) = instance else {
                // Waited out, not spun on.
                self.closed.wait(PAUSE);
                continue;
            };
            let came = match client(&pipe) {
                Outcome::Done(_) => true,
                // It came before it was waited for, and may have gone again
                // since. What it said is still there then.
                Outcome::Refused(error) => {
                    is(&error, ERROR_PIPE_CONNECTED) || is(&error, ERROR_NO_DATA)
                }
                Outcome::Stopped | Outcome::Late => false,
            };
            // Closed meanwhile: whoever closed it counts on nobody coming
            // out any more, also if a client was faster by a moment.
            if self.closed.wait(Duration::ZERO) {
                break;
            }
            *next = self.pipe.instance().ok();
            let stream = came.then(|| PipeStream::new(pipe, self.stall));
            if let Some(Ok(stream)) = stream {
                return Ok(stream);
            }
            self.closed.wait(PAUSE);
        }
        Err(Closed)
    }
}

impl Listener for PipeListener {
    type Stream = PipeStream;

    fn accept(&self) -> Result<PipeStream, Closed> {
        self.accept_with(|pipe| self.client(pipe))
    }

    fn closer(&self) -> Box<dyn Fn() + Send + Sync> {
        let closed = self.closed.clone();
        // Whoever accepts cancels the waiting itself. Nothing is waited for
        // here, and nothing asked of the pipe.
        Box::new(move || closed.set())
    }
}

pub struct PipeDialer {
    pipe: Pipe,
    lock: PathBuf,
    stall: Duration,
    patience: Duration,
}

impl Dialer for PipeDialer {
    type Stream = PipeStream;

    fn dial(&self) -> Result<PipeStream, Dial> {
        let fault = |error: &std::io::Error| Dial::Fault(system(&self.pipe.path, error));
        let give_up = Instant::now() + self.patience;
        loop {
            let error = match self.pipe.open() {
                Ok(opened) => {
                    // The proof that what listens belongs to this user.
                    if !self.pipe.is_ours(&opened).map_err(|error| fault(&error))? {
                        return Err(Dial::Stranger);
                    }
                    return PipeStream::new(opened, self.stall).map_err(|error| fault(&error));
                }
                Err(error) => error,
            };
            if is(&error, ERROR_FILE_NOT_FOUND) {
                return Err(Dial::Nobody);
            }
            if is(&error, ERROR_ACCESS_DENIED) {
                return Err(Dial::Stranger);
            }
            if !is(&error, ERROR_PIPE_BUSY) {
                return Err(fault(&error));
            }
            // The pipe is there and nobody waits at it: a service that has
            // gone, of whose connections somebody still holds an end, or one
            // that lives and is just about to make the next instance. Or it
            // is a stranger's: nobody can look at a pipe that is busy. That
            // counts as nobody, and a service that is started then finds out.
            if !claimed(&self.lock).map_err(Dial::Fault)? {
                return Err(Dial::Nobody);
            }
            let left = give_up.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(fault(&error));
            }
            // At least one: zero stands for the time-out of the pipe. In
            // short stretches, because the service may end meanwhile.
            let patience = milliseconds(left.min(PAUSE)).max(1);
            // SAFETY: the name is valid for the duration of the call. What
            // it says does not matter: the next opening shows how it is.
            let _ = unsafe { WaitNamedPipeW(&self.pipe.name, patience) };
        }
    }
}

impl Host for Windows {
    type Claim = Lock;
    type Listener = PipeListener;
    type Dialer = PipeDialer;

    fn claim(&self) -> Result<Lock, Fault> {
        at(&self.directory, std::fs::create_dir_all(&self.directory))?;
        let path = self.lock_file();
        // Others may read and write it meanwhile, but not remove or rename
        // it: the next one would lock another file of the same name, and
        // there would be two services.
        let shared = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;
        let mut options = File::options();
        let options = options.read(true).write(true).create(true).truncate(false);
        let file = at(&path, options.share_mode(shared).open(&path))?;
        let give_up = Instant::now() + self.patience;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Lock { _file: file }),
                Err(TryLockError::Error(error)) => return Err(system(&path, &error)),
                Err(TryLockError::WouldBlock) if Instant::now() >= give_up => {
                    return Err(Fault::Taken);
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(PAUSE),
            }
        }
    }

    fn listen(&self, _claim: &Lock) -> Result<PipeListener, Fault> {
        let event = || at(&self.pipe.path, Event::new());
        let closed = event()?;
        let connected = event()?;
        // With the claim in hand, nobody should be waiting at the pipe. Two
        // programs of a user that were told different places for their files
        // have a lock each, though, and the same pipe: one that answers is
        // alive. Only if it stays, because a service that was killed lets go
        // of its lock and its pipe one after the other.
        let give_up = Instant::now() + self.patience;
        while let Ok(opened) = self.pipe.open() {
            let ours = self.pipe.is_ours(&opened);
            if !ours.map_err(|error| self.pipe.fault(&error))? {
                return Err(self.pipe.not_ours());
            }
            let left = give_up.saturating_duration_since(Instant::now());
            if left.is_zero() || stays(&opened, &connected, &closed, left) {
                return Err(Fault::Taken);
            }
        }
        Ok(PipeListener {
            next: Mutex::new(Some(self.pipe.instance()?)),
            pipe: self.pipe.clone(),
            connected,
            closed: Arc::new(closed),
            stall: self.stall,
        })
    }

    fn dialer(&self) -> Result<PipeDialer, Fault> {
        Ok(PipeDialer {
            pipe: self.pipe.clone(),
            lock: self.lock_file(),
            stall: self.stall,
            patience: BUSY_PATIENCE,
        })
    }

    /// Not there yet. Refused and not passed over in silence: a service that
    /// is not told of the end of the session would lose what was changed
    /// last.
    fn on_stop(&self, _tell: Box<dyn Fn() + Send + Sync>) -> Result<(), Fault> {
        Err(Fault::NoPlace(NoPlace::Unsupported))
    }
}

/// Makes `command` start a program that has nothing to do with the console
/// of this one, whose Ctrl+C and whose closing would end it.
pub(super) fn cut_loose(command: &mut Command) {
    // Without a console there is nowhere to complain to.
    command.stderr(Stdio::null());
    command.creation_flags(DETACHED_PROCESS.0);
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows::Win32::Security::{
        CreateWellKnownSid, DuplicateTokenEx, GetTokenInformation, ImpersonateLoggedOnUser, PSID,
        RevertToSelf, SECURITY_IMPERSONATION_LEVEL, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES,
        SecurityIdentification, SecurityImpersonation, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
        TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenImpersonation,
        TokenImpersonationLevel, TokenIntegrityLevel, WinLowLabelSid,
    };
    use windows::Win32::Storage::FileSystem::{FILE_READ_ATTRIBUTES, READ_CONTROL, SYNCHRONIZE};
    use windows::Win32::System::Pipes::ImpersonateNamedPipeClient;
    use windows::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
    };

    use super::*;
    use crate::host::contract::{self, Place as _, SystemPlace as _, connected, ended};
    use crate::server::testing::{PATIENCE, eventually};

    /// The system's own account: a user who exists everywhere and is never
    /// the one the tests run as.
    const SOMEBODY_ELSE: &str = "S-1-5-18";

    /// A directory and a pipe of a test's own; the directory is removed at
    /// the end.
    struct Place(PathBuf, Duration);

    impl contract::Place for Place {
        type Host = Windows;

        fn stalling(stall: Duration) -> Self {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let name = format!(
                "deinklang-host-test-{}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            );
            let directory = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&directory);
            Self(directory, stall)
        }

        fn host(&self) -> Windows {
            Windows {
                stall: self.1,
                ..Self::named(self.0.as_os_str())
            }
        }
    }

    impl contract::SystemPlace for Place {
        fn name(&self) -> OsString {
            self.0.clone().into()
        }

        /// The pipe is called like the directory.
        fn named(name: &OsStr) -> Windows {
            let directory = PathBuf::from(name);
            let user = security::own_sid().unwrap();
            let pipe = Pipe::new(&pipe_of(&directory), &user, &user);
            Windows::at(directory, pipe)
        }

        fn patient(&self, patience: Duration) -> Windows {
            Windows {
                patience,
                ..self.host()
            }
        }

        fn waits(host: &Windows) -> (Duration, Duration) {
            (host.patience, host.stall)
        }

        fn for_others(&self) -> Windows {
            let mut host = self.host();
            // It belongs to this user all the same: to make a pipe in the
            // name of another one takes special rights.
            let user = security::own_sid().unwrap();
            host.pipe = Pipe::new(&pipe_of(&self.0), &user, SOMEBODY_ELSE);
            host
        }

        fn of_others(&self) -> Windows {
            let mut host = self.host();
            let user = security::own_sid().unwrap();
            host.pipe = Pipe::new(&pipe_of(&self.0), SOMEBODY_ELSE, &user);
            host
        }
    }

    fn pipe_of(directory: &Path) -> String {
        directory.file_name().unwrap().to_str().unwrap().to_owned()
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    mod held_to_the_contract {
        use super::*;

        contract::every_host!(Place);
        contract::every_system!(Place);
    }

    /// The pipe of `host` as it is while a service is between two clients, or
    /// after it has gone and somebody still holds a connection: it is there,
    /// and nobody waits at it. The service's end, and the client's.
    fn left_over(host: &Windows) -> (OwnedHandle, OwnedHandle) {
        let service = host.pipe.instance().unwrap();
        (service, host.pipe.open().unwrap())
    }

    #[test]
    fn the_pipe_is_named_after_the_user_and_the_lock_is_in_the_profile() {
        let host = Windows::for_this_user().unwrap();
        let user = security::own_sid().unwrap();
        assert_eq!(
            host.pipe.path,
            Path::new(&format!(r"\\.\pipe\deinklang-{user}"))
        );
        let directory = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        assert_eq!(host.lock_file(), directory.join(r"deinklang\service.lock"));
    }

    #[test]
    fn the_lock_of_a_service_cannot_be_put_out_of_the_way() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let lock = host.lock_file();
        assert!(std::fs::remove_file(&lock).is_err());
        assert!(std::fs::rename(&lock, lock.with_extension("old")).is_err());
        assert_eq!(host.claim().err(), Some(Fault::Taken));
        // It stays when the service goes, and is no lock then.
        drop(claim);
        assert!(lock.exists());
        assert!(!claimed(&lock).unwrap());
        std::fs::remove_file(&lock).unwrap();
        assert!(!claimed(&lock).unwrap());
    }

    #[test]
    fn two_services_with_a_lock_each_are_not_two_at_one_pipe() {
        let (place, elsewhere) = (Place::new(), Place::new());
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let mut second = elsewhere.host();
        second.pipe = host.pipe.clone();
        let second_claim = second.claim().unwrap();
        let refused = second.listen(&second_claim).err();
        assert_eq!(refused, Some(Fault::Taken));
        drop(listener);
        let listener = second.listen(&second_claim).unwrap();
        connected(&second, &listener);
    }

    #[test]
    fn a_service_that_was_killed_and_still_answers_for_a_moment_is_no_second_one() {
        let place = Place::new();
        let host = place.patient(PATIENCE);
        let claim = host.claim().unwrap();
        // Its lock is free already. Its pipe goes once the next service has
        // come to it, so that one has seen it answer.
        let killed = host.listen(&claim).unwrap();
        let going = std::thread::spawn(move || {
            let last = killed.accept();
            drop(killed);
            drop(last);
        });
        let listener = host.listen(&claim).unwrap();
        ended(going);
        connected(&host, &listener);
    }

    #[test]
    fn a_listener_that_got_no_further_instance_tries_again() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        // It got none after its last client, and gets none now: as long as
        // the name is somebody else's, each one it makes is refused.
        *locked(&listener.next) = None;
        let loose = Pipe {
            access: place.for_others().pipe.access,
            ..host.pipe.clone()
        };
        let in_the_way = loose.create().unwrap();
        assert!(host.pipe.instance().is_err());
        let accepting = std::thread::spawn(move || listener.accept().is_ok());
        std::thread::sleep(PAUSE);
        assert!(!accepting.is_finished());
        drop(in_the_way);
        let dialer = host.dialer().unwrap();
        let _client = eventually("the listener to be there", || dialer.dial().ok());
        assert!(ended(accepting));
    }

    #[test]
    fn a_client_that_comes_while_the_listener_is_closed_is_not_handed_out() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let _client = host.dialer().unwrap().dial().ok().unwrap();
        let accepted = listener.accept_with(|pipe| {
            let came = listener.client(pipe);
            assert!(!matches!(came, Outcome::Stopped));
            (listener.closer())();
            came
        });
        assert!(matches!(accepted, Err(Closed)));
    }

    fn not_ours(host: &Windows) -> Option<Fault> {
        let path = host.pipe.path.clone();
        Some(Fault::NoPlace(NoPlace::NameTaken(path)))
    }

    #[test]
    fn a_pipe_that_does_not_let_us_in_is_somebody_else_s() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let _listener = place.for_others().listen(&claim).unwrap();
        assert_eq!(host.listen(&claim).err(), not_ours(&host));
    }

    #[test]
    fn a_pipe_with_no_room_for_an_instance_of_ours_is_somebody_else_s() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        // Whoever made it uses the only instance there may be.
        let service = host.pipe.create_as(KIND, 1).unwrap();
        let _held = (service, host.pipe.open().unwrap());
        assert_eq!(host.listen(&claim).err(), not_ours(&host));
    }

    #[test]
    fn a_pipe_is_open_to_this_user_on_this_machine_and_to_nobody_else() {
        // What SECURITY.md promises, written out once more: whoever changes
        // the description has to change it here, and look there.
        let user = security::own_sid().unwrap();
        let promised = format!("O:{user}D:P(D;;FA;;;NU)(A;;FA;;;{user})S:(ML;;NWNRNX;;;ME)");
        let promised = Descriptor::new(&promised).unwrap().access().unwrap();
        let host = Windows::for_this_user().unwrap();
        // Under a name of the test's own: the user's service may be running.
        let pipe = Pipe {
            access: host.pipe.access,
            ..Place::new().host().pipe
        };
        let made = pipe.instance().unwrap();
        assert_eq!(Access::to(made.as_handle()).unwrap(), promised);
        // A handle does not tell this, so it is asked of what it is made with.
        assert!(KIND.contains(PIPE_REJECT_REMOTE_CLIENTS));
    }

    /// Goes to this machine by way of the network. That needs Windows' file
    /// server, which not every machine runs: where a pipe that is open to the
    /// network is not found either, this says so and shows nothing.
    #[test]
    fn a_pipe_is_not_opened_through_the_network() {
        let user = security::own_sid().unwrap();
        let through_the_network = |kind| {
            // The access list would let the network in: it is the kind
            // of the pipe that is looked at here.
            let near = Pipe {
                access: format!("O:{user}D:P(A;;FA;;;{user})"),
                ..Place::new().host().pipe
            };
            let _waiting = near.create_as(kind, PIPE_UNLIMITED_INSTANCES).unwrap();
            let far = near.path.to_str().unwrap().replacen('.', "127.0.0.1", 1);
            let far = Pipe {
                name: HSTRING::from(far),
                ..near
            };
            far.open().map(drop)
        };
        let open_to_it = NAMED_PIPE_MODE(KIND.0 & !PIPE_REJECT_REMOTE_CLIENTS.0);
        let said = match through_the_network(open_to_it) {
            Ok(()) => {
                assert!(through_the_network(KIND).is_err());
                "tried, and refused".to_owned()
            }
            Err(error) => format!("not tried, there is no way through it here: {error}"),
        };
        // Not with `eprintln!`, which nobody sees of a test that passes.
        let _ = writeln!(std::io::stderr(), "a pipe through the network: {said}");
    }

    #[test]
    fn a_pipe_that_somebody_else_made_is_not_listened_at() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        // It would let us in, and waits for our clients.
        let listener = host.listen(&claim).unwrap();
        let expecting_others = place.of_others();
        let refused = expecting_others.listen(&claim).err();
        assert_eq!(refused, not_ours(&host));
        drop(listener);
        // One at which nobody waits at this moment.
        let _held = left_over(&host);
        assert_eq!(expecting_others.listen(&claim).err(), not_ours(&host));
        // A client cannot look at it, and takes it for left over: that leads
        // to a new service, which is refused as above.
        drop(claim);
        let dialed = expecting_others.dialer().unwrap().dial().err();
        assert_eq!(dialed, Some(Dial::Nobody));
    }

    #[test]
    fn a_pipe_of_our_user_that_is_open_to_others_is_not_used() {
        let user = security::own_sid().unwrap();
        let ours = format!("(D;;FA;;;NU)(A;;FA;;;{user})");
        for access in [
            // Everybody, or one more than ours.
            format!("O:{user}D:P(A;;FA;;;WD)S:(ML;;NWNRNX;;;ME)"),
            format!("O:{user}D:P{ours}(A;;FR;;;WD)S:(ML;;NWNRNX;;;ME)"),
            // Programs below the ordinary level, for everything, for
            // reading, or for no more than being a client.
            format!("O:{user}D:P{ours}S:(ML;;NWNRNX;;;LW)"),
            format!("O:{user}D:P{ours}S:(ML;;NW;;;ME)"),
            format!("O:{user}D:P{ours}S:(ML;;NWNR;;;ME)"),
        ] {
            let place = Place::new();
            let host = place.host();
            let claim = host.claim().unwrap();
            let loose = Pipe {
                access: access.clone(),
                ..host.pipe.clone()
            };
            let waiting = loose.create().unwrap();
            let dialed = host.dialer().unwrap().dial().err();
            assert_eq!(dialed, Some(Dial::Stranger), "{access}");
            drop(waiting);
            let waiting = loose.create().unwrap();
            assert_eq!(host.listen(&claim).err(), not_ours(&host), "{access}");
            drop(waiting);
            // Whoever made it keeps it busy, so nobody can look at it from
            // a client's end.
            let held = (loose.create().unwrap(), loose.open().unwrap());
            assert_eq!(host.listen(&claim).err(), not_ours(&host), "{access}");
            drop(held);
            let listener = host.listen(&claim).unwrap();
            connected(&host, &listener);
        }
    }

    /// How far whoever listens at the other end of `service`, which has read
    /// something from it, may go in the client's name.
    fn power_over_the_client(service: &OwnedHandle) -> SECURITY_IMPERSONATION_LEVEL {
        let mut level = SECURITY_IMPERSONATION_LEVEL::default();
        let (mut token, mut length) = (HANDLE::default(), 0);
        // SAFETY: the pipe is open, the token is closed by its owner, and
        // the place for the answer is as long as is said. This thread gives
        // the client's rights back before anything can fail.
        unsafe {
            ImpersonateNamedPipeClient(HANDLE(service.as_raw_handle())).unwrap();
            let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
            RevertToSelf().unwrap();
            opened.unwrap();
            let _token = owned(token);
            GetTokenInformation(
                token,
                TokenImpersonationLevel,
                Some((&raw mut level).cast()),
                size_of_val(&level) as u32,
                &mut length,
            )
            .unwrap();
        }
        level
    }

    #[test]
    fn whoever_listens_learns_who_a_client_is_and_cannot_act_in_its_name() {
        let place = Place::new();
        let host = place.host();
        let service = host.pipe.instance().unwrap();
        let client = host.dialer().unwrap().dial().ok().unwrap();
        // Windows allows it only after something was read.
        let mut client = client.split().unwrap();
        client.writer.write_all(b"x").unwrap();
        let heard = PipeStream::new(service, STALL).unwrap();
        let service = heard.line.pipe().unwrap();
        let mut heard = heard.split().unwrap();
        heard.reader.read_exact(&mut [0]).unwrap();
        assert_eq!(power_over_the_client(&service), SecurityIdentification);
    }

    /// What the other end would make of it is in `contract.rs`, and shows on
    /// Windows itself but not under Wine.
    #[test]
    fn a_write_of_nothing_never_gets_as_far_as_the_pipe() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let (mut client, _service) = connected(&host, &listener);
        // There is no pipe any more, which a write of something finds out.
        (client.hang_up)();
        let refused = client.writer.write(b"x").unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::BrokenPipe);
        assert_eq!(client.writer.write(b"").unwrap(), 0);
    }

    #[test]
    fn a_long_line_goes_in_pieces_that_a_slow_reader_gets_through_in_time() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let (_client, mut service) = connected(&host, &listener);
        let line = [b'x'; BUFFER as usize];
        assert_eq!(service.writer.write(&line).unwrap(), PIECE);
    }

    #[test]
    fn what_was_read_in_the_moment_it_was_given_up_is_not_lost() {
        let place = Place::new();
        let host = place.host();
        let service = host.pipe.instance().unwrap();
        let client = host.pipe.open().unwrap();
        let mut client = PipeStream::new(client, STALL).unwrap().split().unwrap();
        let (done, unseen, stop) = (Event::new(), Event::new(), Event::new());
        let (done, unseen, stop) = (done.unwrap(), unseen.unwrap(), stop.unwrap());
        let mut heard = [0; 4];
        let outcome = perform(&service, &done, &stop, None, |pipe, work| {
            // Its end is told to another event, so that whoever waits sees
            // the request to stop and not that it is over already.
            //
            // SAFETY: as in `stays`; nobody else looks at the structure yet.
            let started = unsafe {
                (*work).hEvent = unseen.handle();
                ReadFile(pipe, Some(&mut heard), None, Some(work))
            };
            client.writer.write_all(b"bye\n").unwrap();
            assert!(unseen.wait(PATIENCE));
            stop.set();
            started
        });
        assert!(matches!(outcome, Outcome::Done(4)));
        assert_eq!(&heard, b"bye\n");
    }

    #[test]
    fn a_busy_pipe_is_waited_for_only_while_its_service_lives() {
        let place = Place::new();
        let host = place.host();
        let mut dialer = host.dialer().unwrap();
        let held = left_over(&host);
        // Whoever made it has gone.
        assert_eq!(dialer.dial().err(), Some(Dial::Nobody));

        // It lives and does not get to its next client: that is no reason
        // to start another service.
        let _claim = host.claim().unwrap();
        dialer.patience = Duration::from_millis(100);
        let refused = dialer.dial().err();
        assert!(
            matches!(&refused, Some(Dial::Fault(Fault::System { path, .. })) if *path == host.pipe.path),
            "{refused:?}"
        );
        // It does get to it.
        dialer.patience = PATIENCE;
        let dialing = std::thread::spawn(move || dialer.dial().is_ok());
        std::thread::sleep(PAUSE);
        let _next = host.pipe.instance().unwrap();
        assert!(ended(dialing));
        drop(held);
    }

    #[test]
    fn a_service_that_is_ending_is_waited_for_until_it_has_gone() {
        let place = Place::new();
        let host = place.host();
        // It listens no more, has a connection left and holds the lock still.
        let _held = left_over(&host);
        let claim = host.claim().unwrap();
        let mut dialer = host.dialer().unwrap();
        // An ordinary client waits for as long as one may take to end.
        let to_end = crate::client::Patience::default().quit;
        assert!(dialer.patience >= to_end, "{:?}", dialer.patience);
        dialer.patience = PATIENCE;
        let dialing = std::thread::spawn(move || dialer.dial().err());
        std::thread::sleep(PAUSE);
        drop(claim);
        assert_eq!(ended(dialing), Some(Dial::Nobody));
    }

    #[test]
    fn a_line_of_the_greatest_length_is_said_to_whoever_is_turned_away() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let client = host.dialer().unwrap().dial().ok().unwrap();
        let line = vec![b'x'; BUFFER as usize];
        listener.accept().unwrap().turn_away(&line);
        let mut heard = Vec::new();
        let mut client = client.split().unwrap();
        client.reader.read_to_end(&mut heard).unwrap();
        assert!(heard == line, "{} bytes arrived", heard.len());
    }

    /// What `work` comes to with the rights of a program that Windows keeps
    /// below the ordinary ones, such as the part of a browser that shows
    /// pages. It is the same user.
    fn at_low_integrity<T: Send>(work: impl FnOnce() -> T + Send) -> T {
        let lowered = || {
            let mut low = [0_u32; SECURITY_MAX_SID_SIZE as usize / 4];
            let mut size = SECURITY_MAX_SID_SIZE;
            let sid = PSID(low.as_mut_ptr().cast());
            let rights = TOKEN_ADJUST_DEFAULT | TOKEN_IMPERSONATE | TOKEN_QUERY;
            let (mut own, mut token) = (HANDLE::default(), HANDLE::default());
            // SAFETY: the buffer is as long as `size` says and outlives the
            // calls. The tokens are ours and closed by their owners. Only
            // this thread takes the lower rights, and gives them back.
            unsafe {
                CreateWellKnownSid(WinLowLabelSid, None, Some(sid), &mut size).unwrap();
                OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &mut own).unwrap();
                let own = owned(own);
                DuplicateTokenEx(
                    HANDLE(own.as_raw_handle()),
                    rights,
                    None,
                    SecurityImpersonation,
                    TokenImpersonation,
                    &mut token,
                )
                .unwrap();
                let _token = owned(token);
                let label = TOKEN_MANDATORY_LABEL {
                    Label: SID_AND_ATTRIBUTES {
                        Sid: sid,
                        Attributes: SE_GROUP_INTEGRITY as u32,
                    },
                };
                SetTokenInformation(
                    token,
                    TokenIntegrityLevel,
                    (&raw const label).cast(),
                    size_of_val(&label) as u32,
                )
                .unwrap();
                ImpersonateLoggedOnUser(token).unwrap();
                let result = work();
                RevertToSelf().unwrap();
                result
            }
        };
        std::thread::scope(|scope| scope.spawn(lowered).join().unwrap())
    }

    #[test]
    fn a_program_below_the_ordinary_level_is_not_let_in() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let _listener = host.listen(&claim).unwrap();
        let dialer = host.dialer().unwrap();
        let refused = at_low_integrity(|| dialer.dial().err());
        assert_eq!(refused, Some(Dial::Stranger));
        // It is the level: the same user is let in otherwise.
        assert!(dialer.dial().is_ok());
    }

    /// Whoever opens the pipe is a client, whatever for.
    #[test]
    fn a_program_below_the_ordinary_level_cannot_even_take_up_room() {
        let place = Place::new();
        let pipe = place.host().pipe;
        for rights in [FILE_READ_ATTRIBUTES, READ_CONTROL, SYNCHRONIZE] {
            let _waiting = pipe.instance().unwrap();
            let refused = at_low_integrity(|| pipe.open_for(rights.0).err());
            let refused = refused.unwrap_or_else(|| panic!("let in for {rights:?}"));
            assert!(is(&refused, ERROR_ACCESS_DENIED), "{rights:?}: {refused}");
            assert!(pipe.open_for(rights.0).is_ok(), "{rights:?}");
        }
    }

    #[test]
    fn a_service_is_not_made_to_believe_that_it_will_be_told_to_end() {
        let refused = Place::new().host().on_stop(Box::new(|| {})).err();
        assert_eq!(refused, Some(Fault::NoPlace(NoPlace::Unsupported)));
    }

    #[test]
    fn no_patience_is_taken_for_one_without_an_end() {
        assert_eq!(milliseconds(Duration::ZERO), 0);
        assert_eq!(milliseconds(STALL), 10_000);
        assert_eq!(milliseconds(Duration::from_micros(1)), 1);
        assert!(milliseconds(Duration::MAX) < INFINITE);
    }

    #[test]
    fn a_wait_that_windows_ends_too_early_goes_on() {
        let patience = Duration::from_millis(40);
        let started = Instant::now();
        let mut asked = Vec::new();
        let early = |time: u32| {
            asked.push(time);
            std::thread::sleep(Duration::from_millis(u64::from(time / 2)));
            WAIT_TIMEOUT
        };
        assert_eq!(wait_out(Some(patience), early), WAIT_TIMEOUT);
        assert!(started.elapsed() >= patience);
        // For what was left of the time, and never for nothing at all. How
        // much was left is not said: a sleep may be a little short as well.
        assert_eq!(asked[0], 40);
        assert!(
            asked[1..].iter().all(|time| (1..40).contains(time)),
            "{asked:?}"
        );

        // What came of it ends it, and so does having no patience.
        let mut asked = Vec::new();
        let mut once = |patience, woken| {
            wait_out(patience, |time| {
                asked.push(time);
                woken
            })
        };
        assert_eq!(once(Some(patience), WAIT_OBJECT_0), WAIT_OBJECT_0);
        assert_eq!(once(Some(Duration::ZERO), WAIT_TIMEOUT), WAIT_TIMEOUT);
        assert_eq!(once(None, WAIT_OBJECT_0), WAIT_OBJECT_0);
        assert_eq!(asked, [40, 0, INFINITE]);
    }
}
