//! The service's platform layer for Linux: a directory of the user's own
//! in the runtime directory, holding a lock file and a Unix socket.
//!
//! Who may reach the service is decided by the file system and checked on
//! every connection: the directory is the user's alone, the socket too,
//! and each end asks the kernel who is at the other. The socket is a path
//! and not an abstract name, so that a sandbox reaches it only if it was
//! given the directory.

use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags};
use rustix::fs::OFlags;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use super::{
    Closed, Dial, Dialer, Fault, Halves, Host, Launched, Launcher, Listener, NoPlace, Order, Stream,
};
use crate::paths;

const LOCK: &str = "service.lock";
const SOCKET: &str = "service.sock";

/// How long a claim waits for a service that is just ending.
const CLAIM_PATIENCE: Duration = Duration::from_secs(1);
/// How long a write may make no progress before the peer is given up on.
const STALL: Duration = Duration::from_secs(10);
/// How long after the first request to end another one is taken for
/// impatience with an end that hangs.
const FORCE_AFTER: Duration = Duration::from_secs(5);

/// For the user alone, and kept when the runtime directory is tidied:
/// the system may remove files there that nobody has touched for hours,
/// unless they are marked like this.
const KEPT_AND_PRIVATE: u32 = 0o1600;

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

fn not_private(path: &Path) -> Fault {
    Fault::NoPlace(NoPlace::NotPrivate(path.to_owned()))
}

/// The service's place on Linux.
pub struct Linux {
    /// The directory that holds the lock and the socket.
    directory: PathBuf,
    /// Whose service this is, and whom the other end of a connection has
    /// to belong to.
    user: u32,
    peers: u32,
    stall: Duration,
    /// How long a claim waits for a service that is just ending.
    patience: Duration,
}

impl Linux {
    /// The place of the user's one service, in the runtime directory of
    /// the session.
    pub fn for_this_user() -> Result<Self, Fault> {
        let missing = Fault::NoPlace(NoPlace::NotSet(paths::RUNTIME_VARIABLE));
        paths::runtime_dir().map(Self::at).ok_or(missing)
    }

    /// A place in `directory`, whose parent has to be the user's alone.
    pub fn at(directory: PathBuf) -> Self {
        let user = rustix::process::geteuid().as_raw();
        Self {
            directory,
            user,
            peers: user,
            stall: STALL,
            patience: CLAIM_PATIENCE,
        }
    }

    fn lock_file(&self) -> PathBuf {
        self.directory.join(LOCK)
    }

    fn socket_file(&self) -> PathBuf {
        self.directory.join(SOCKET)
    }

    /// Whether the directory above ours is one in which nobody else can
    /// put, move or replace anything: the user's, and writable for the
    /// user only. That is what a runtime directory has to be.
    fn check_parent(&self) -> Result<(), Fault> {
        let parent = self.directory.parent().unwrap_or(Path::new("/"));
        let found = at(parent, std::fs::metadata(parent))?;
        if found.is_dir() && found.uid() == self.user && found.mode() & 0o022 == 0 {
            Ok(())
        } else {
            Err(not_private(parent))
        }
    }

    /// Makes sure our directory is there and the user's alone.
    fn private_directory(&self) -> Result<(), Fault> {
        self.check_parent()?;
        let directory = &self.directory;
        let made = DirBuilder::new().mode(0o700).create(directory);
        at(directory, made.or_else(unless(ErrorKind::AlreadyExists)))?;
        // Opened as what it has to be, and looked at through what was
        // opened: a link in its place is not followed.
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW;
        let mut options = OpenOptions::new();
        options.read(true).custom_flags(flags.bits() as i32);
        let opened = options.open(directory).or(Err(not_private(directory)))?;
        self.keep_private(&opened)
    }

    /// Whether what was opened as our directory is the user's. If it is,
    /// it is closed to everybody else.
    fn keep_private(&self, opened: &File) -> Result<(), Fault> {
        let directory = &self.directory;
        let found = at(directory, opened.metadata())?;
        if found.uid() != self.user {
            return Err(not_private(directory));
        }
        // Ours. If it is more open than it should be, a version of the
        // audio side that knew of no service made it.
        let private = Permissions::from_mode(0o700);
        at(directory, opened.set_permissions(private))
    }
}

/// Lets an error of the kind `expected` pass for success: what was to be
/// done had been done already, or needed no doing.
fn unless(expected: ErrorKind) -> impl Fn(std::io::Error) -> std::io::Result<()> {
    move |error| {
        if error.kind() == expected {
            Ok(())
        } else {
            Err(error)
        }
    }
}

/// Whether two files are the same one.
fn same_file(one: &std::fs::Metadata, other: &std::fs::Metadata) -> bool {
    (one.dev(), one.ino()) == (other.dev(), other.ino())
}

/// Takes the lock on `file`, which was opened at `path`. Whether this
/// process is the holder now: not if somebody else is, and not if the
/// file is no longer the one at `path`. The lock is on what was opened;
/// if that was removed meanwhile, it is not what the next one will open,
/// and the lock is worth nothing.
fn take(file: &File, path: &Path) -> std::io::Result<bool> {
    match file.try_lock() {
        Ok(()) => {
            let opened = file.metadata()?;
            let there = std::fs::symlink_metadata(path);
            Ok(there.is_ok_and(|there| same_file(&there, &opened)))
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// The lock that makes a process the one service of its user. The kernel
/// lets go of it when the process ends, however it ends, so there is no
/// such thing as a lock left behind. The file stays: removing lock files
/// is what makes two holders possible.
pub struct Lock {
    _file: File,
}

/// What the kernel says about who is at the other end.
fn peer_is(stream: &UnixStream, user: u32) -> bool {
    rustix::net::sockopt::socket_peercred(stream).is_ok_and(|peer| peer.uid.as_raw() == user)
}

pub struct SocketStream {
    stream: UnixStream,
    stall: Duration,
}

impl Stream for SocketStream {
    fn split(self) -> std::io::Result<Halves> {
        let reader = self.stream.try_clone()?;
        let writer = self.stream.try_clone()?;
        // A peer that does not read fills the socket, and a write then
        // fails after this long instead of waiting for ever.
        writer.set_write_timeout(Some(self.stall))?;
        let stream = self.stream;
        Ok(Halves {
            reader: Box::new(reader),
            writer: Box::new(writer),
            hang_up: Box::new(move || {
                let _ = stream.shutdown(Shutdown::Both);
            }),
        })
    }

    fn turn_away(self, last_words: &[u8]) {
        // A socket that was only just made has room for a line. If this
        // one has not, or cannot be told not to wait, it goes without.
        let unwaiting = self.stream.set_nonblocking(true);
        let _ = unwaiting.and_then(|()| (&self.stream).write(last_words));
        // Closed by letting go of it. What the other end wrote and nobody
        // here read does not cost it this line: the system hands it what
        // was written to it first, and only then says that nobody is there.
    }
}

pub struct SocketListener {
    /// Asked without waiting: the waiting is done in `accept`, for a
    /// client and for the closer at once.
    listener: UnixListener,
    /// The two ends of a line from the closer to whoever accepts. What
    /// wakes an `accept` must not depend on the socket's place in the
    /// file system: that may be gone by then, or lead to another service.
    wake: Arc<UnixStream>,
    woken: UnixStream,
    path: PathBuf,
    /// The socket file as it was made, to remove that one and no other.
    made: std::fs::Metadata,
    closed: Arc<AtomicBool>,
    peers: u32,
    stall: Duration,
}

impl Listener for SocketListener {
    type Stream = SocketStream;

    fn accept(&self) -> Result<SocketStream, Closed> {
        loop {
            // Until a client knocks or the closer has written its byte.
            let mut waiting = [
                PollFd::new(&self.listener, PollFlags::IN),
                PollFd::new(&self.woken, PollFlags::IN),
            ];
            let ready = rustix::event::poll(&mut waiting, None);
            if self.closed.load(Ordering::SeqCst) {
                return Err(Closed);
            }
            let accepted = ready
                .map_err(std::io::Error::from)
                .and_then(|_| self.listener.accept());
            match accepted {
                // Somebody else's process is let go of without a word.
                // Where a connection takes after its listener, it does
                // not in this: its reads and writes wait.
                Ok((stream, _))
                    if peer_is(&stream, self.peers) && stream.set_nonblocking(false).is_ok() =>
                {
                    let stall = self.stall;
                    return Ok(SocketStream { stream, stall });
                }
                Ok(_) => {}
                // Out of descriptors, for one. Waited out, not spun on.
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    fn closer(&self) -> Box<dyn Fn() + Send + Sync> {
        let (closed, wake) = (self.closed.clone(), self.wake.clone());
        Box::new(move || {
            closed.store(true, Ordering::SeqCst);
            // Wakes an `accept` that is waiting. It never waits itself:
            // if the byte does not fit, enough of them are there already.
            let _ = (&*wake).write(&[0]);
        })
    }
}

impl Drop for SocketListener {
    fn drop(&mut self) {
        // Only what this listener put there. If somebody removed the
        // lock under a running service, the socket may be another one's
        // by now.
        let still_ours =
            std::fs::symlink_metadata(&self.path).is_ok_and(|found| same_file(&found, &self.made));
        if still_ours {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub struct SocketDialer {
    path: PathBuf,
    peers: u32,
    stall: Duration,
}

impl Dialer for SocketDialer {
    type Stream = SocketStream;

    fn dial(&self) -> Result<SocketStream, Dial> {
        let stall = self.stall;
        match UnixStream::connect(&self.path) {
            // The proof that what listens is a process of this user.
            Ok(stream) if peer_is(&stream, self.peers) => Ok(SocketStream { stream, stall }),
            Ok(_) => Err(Dial::Stranger),
            // No socket, or one that a service that crashed left behind.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ) =>
            {
                Err(Dial::Nobody)
            }
            Err(error) => Err(Dial::Fault(system(&self.path, &error))),
        }
    }
}

/// Whether a request to end is taken for impatience with an end that
/// hangs: a second Ctrl+C, or anything that arrives a good while after
/// the first request. Requests in quick succession are one request: a
/// session that ends sends SIGTERM and SIGHUP back to back.
fn impatient(interrupt: bool, interrupted_before: bool, since_first: Option<Duration>) -> bool {
    (interrupt && interrupted_before) || since_first.is_some_and(|since| since >= FORCE_AFTER)
}

impl Host for Linux {
    type Claim = Lock;
    type Listener = SocketListener;
    type Dialer = SocketDialer;

    fn claim(&self) -> Result<Lock, Fault> {
        self.private_directory()?;
        let path = self.lock_file();
        let give_up = Instant::now() + self.patience;
        loop {
            let mut options = OpenOptions::new();
            let options = options.read(true).write(true).create(true).mode(0o600);
            let options = options.custom_flags(OFlags::NOFOLLOW.bits() as i32);
            let file = at(&path, options.open(&path))?;
            let found = at(&path, file.metadata())?;
            if !found.is_file() || found.uid() != self.user {
                return Err(not_private(&path));
            }
            let kept = Permissions::from_mode(KEPT_AND_PRIVATE);
            at(&path, file.set_permissions(kept))?;
            if at(&path, take(&file, &path))? {
                return Ok(Lock { _file: file });
            }
            if Instant::now() >= give_up {
                return Err(Fault::Taken);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn listen(&self, _claim: &Lock) -> Result<SocketListener, Fault> {
        let path = self.socket_file();
        // With the claim in hand, a socket that is there belongs to a
        // service that crashed. Unless somebody removed the lock under a
        // service that runs: one that answers is alive.
        if UnixStream::connect(&path).is_ok() {
            return Err(Fault::Taken);
        }
        let removed = std::fs::remove_file(&path);
        at(&path, removed.or_else(unless(ErrorKind::NotFound)))?;
        let listener = at(&path, UnixListener::bind(&path))?;
        at(&path, listener.set_nonblocking(true))?;
        let (wake, woken) = at(&path, UnixStream::pair())?;
        at(&path, wake.set_nonblocking(true))?;
        let kept = Permissions::from_mode(KEPT_AND_PRIVATE);
        at(&path, std::fs::set_permissions(&path, kept))?;
        let made = at(&path, std::fs::symlink_metadata(&path))?;
        if !made.file_type().is_socket() || made.uid() != self.user {
            return Err(not_private(&path));
        }
        Ok(SocketListener {
            listener,
            wake: Arc::new(wake),
            woken,
            path,
            made,
            closed: Arc::new(AtomicBool::new(false)),
            peers: self.peers,
            stall: self.stall,
        })
    }

    fn dialer(&self) -> Result<SocketDialer, Fault> {
        self.check_parent()?;
        Ok(SocketDialer {
            path: self.socket_file(),
            peers: self.peers,
            stall: self.stall,
        })
    }

    fn on_stop(&self, tell: Box<dyn Fn() + Send + Sync>) -> Result<(), Fault> {
        let about = Path::new("signals");
        let signals = signal_hook::iterator::Signals::new([SIGTERM, SIGINT, SIGHUP]);
        let mut signals = at(about, signals)?;
        let listen = move || {
            let mut first: Option<Instant> = None;
            let mut interrupted = false;
            for signal in signals.forever() {
                let since_first = first.as_ref().map(Instant::elapsed);
                if impatient(signal == SIGINT, interrupted, since_first) {
                    // What the signal would have done without us.
                    let _ = signal_hook::low_level::emulate_default_handler(signal);
                }
                interrupted |= signal == SIGINT;
                first.get_or_insert_with(Instant::now);
                tell();
            }
        };
        let builder = std::thread::Builder::new().name("deinklang-signals".into());
        at(about, builder.spawn(listen)).map(drop)
    }

    fn detach(&self) {
        // A session of its own: neither the terminal's Ctrl+C nor its
        // hang-up reaches the service of a window. If that is refused,
        // the service is no worse off than without.
        let _ = rustix::process::setsid();
    }
}

/// The program that is running, for starting it once more. If its file
/// was replaced meanwhile (a newer version was installed), the name leads
/// nowhere, or to the other version; the kernel's own way to the program
/// that is running still leads to it. Started that way, it is listed by
/// tools under the name `exe`.
pub fn this_program() -> PathBuf {
    startable(std::env::current_exe().ok())
}

/// `program` if its file is there, the kernel's way to this program
/// otherwise.
fn startable(program: Option<PathBuf>) -> PathBuf {
    let program = program.filter(|program| program.is_file());
    program.unwrap_or_else(|| PathBuf::from("/proc/self/exe"))
}

/// Starts services as programs.
pub struct ProgramLauncher {
    command: Box<dyn Fn(&Order) -> Command + Send>,
}

impl ProgramLauncher {
    /// A launcher that runs what `command` makes of an order.
    pub fn new(command: impl Fn(&Order) -> Command + Send + 'static) -> Self {
        Self {
            command: Box::new(command),
        }
    }
}

struct Program {
    ended: Arc<AtomicBool>,
}

impl Launched for Program {
    fn ended(&mut self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }
}

impl Launcher for ProgramLauncher {
    fn launch(&self, order: &Order) -> Result<Box<dyn Launched>, String> {
        let mut command = (self.command)(order);
        // What it has to say goes where the window's own words go.
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let words = |error: std::io::Error| error.to_string();
        let mut child = command.spawn().map_err(words)?;
        let ended = Arc::new(AtomicBool::new(false));
        let wait = {
            let ended = ended.clone();
            move || {
                // Waited for, so that nothing of it is left when it ends.
                let _ = child.wait();
                ended.store(true, Ordering::SeqCst);
            }
        };
        let builder = std::thread::Builder::new().name("deinklang-child".into());
        builder.spawn(wait).map_err(words)?;
        Ok(Box::new(Program { ended }))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::proto::Lifetime;

    /// A runtime directory of a test's own, removed at the end. Under the
    /// system's temporary directory and with a short name: the path of a
    /// socket has little more than a hundred bytes.
    struct Place(PathBuf);

    impl Place {
        fn new() -> Self {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let name = format!(
                "dk-host-{}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&path);
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn ours(&self) -> PathBuf {
            self.0.join("deinklang")
        }

        fn host(&self) -> Linux {
            Linux::at(self.ours())
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    fn not_private(path: PathBuf) -> Fault {
        Fault::NoPlace(NoPlace::NotPrivate(path))
    }

    /// What a thread came to. If it does not end, that fails the test
    /// instead of holding it up for ever.
    #[track_caller]
    fn ended<T>(thread: std::thread::JoinHandle<T>) -> T {
        let done = || thread.is_finished().then_some(());
        crate::server::testing::eventually("the thread to end", done);
        thread.join().unwrap()
    }

    /// Both ends of a connection to `listener`.
    fn connected(host: &Linux, listener: &SocketListener) -> (Halves, Halves) {
        let client = host.dialer().unwrap().dial().unwrap();
        let service = listener.accept().unwrap();
        (client.split().unwrap(), service.split().unwrap())
    }

    #[test]
    fn the_directory_the_lock_and_the_socket_are_the_user_s_alone() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        assert_eq!(mode(&place.ours()), 0o700);
        // Private, and marked to be kept when the directory is tidied.
        assert_eq!(mode(&host.lock_file()), 0o1600);
        assert_eq!(mode(&host.socket_file()), 0o1600);
        let socket = std::fs::symlink_metadata(host.socket_file()).unwrap();
        assert!(socket.file_type().is_socket());

        // When the service is over, the socket is gone and the lock file
        // stays.
        drop(listener);
        drop(claim);
        assert!(!host.socket_file().exists());
        assert!(host.lock_file().exists());
    }

    #[test]
    fn a_directory_of_ours_that_is_too_open_is_closed_to_others() {
        let place = Place::new();
        // What the audio side made before there was a service.
        DirBuilder::new().mode(0o755).create(place.ours()).unwrap();
        std::fs::set_permissions(place.ours(), Permissions::from_mode(0o755)).unwrap();
        let _claim = place.host().claim().unwrap();
        assert_eq!(mode(&place.ours()), 0o700);
    }

    #[test]
    fn a_place_that_is_not_the_user_s_alone_is_refused() {
        // The runtime directory itself is open to others: anybody could
        // put something in our place.
        let place = Place::new();
        std::fs::set_permissions(&place.0, Permissions::from_mode(0o777)).unwrap();
        let host = place.host();
        assert_eq!(host.claim().err(), Some(not_private(place.0.clone())));
        assert_eq!(host.dialer().err(), Some(not_private(place.0.clone())));
        // Nothing was made there.
        assert!(!place.ours().exists());
        std::fs::set_permissions(&place.0, Permissions::from_mode(0o720)).unwrap();
        assert_eq!(host.claim().err(), Some(not_private(place.0.clone())));

        // It is not a directory, or not there at all.
        let place = Place::new();
        let file = place.0.join("file");
        std::fs::write(&file, "").unwrap();
        let inside = Linux::at(file.join("deinklang"));
        assert_eq!(inside.claim().err(), Some(not_private(file.clone())));
        let nowhere = Linux::at(place.0.join("missing/deinklang"));
        let missing = place.0.join("missing");
        let refused = nowhere.dialer().err();
        assert!(matches!(&refused, Some(Fault::System { path, .. }) if *path == missing));
        // One in which the user cannot make a directory either.
        let closed = place.0.join("closed");
        DirBuilder::new().mode(0o500).create(&closed).unwrap();
        let ours = closed.join("deinklang");
        let refused = Linux::at(ours.clone()).claim().err();
        assert!(matches!(&refused, Some(Fault::System { path, .. }) if *path == ours));

        // A link where our directory should be, also one to a directory
        // of ours: it is not followed.
        let elsewhere = place.0.join("elsewhere");
        DirBuilder::new().mode(0o700).create(&elsewhere).unwrap();
        symlink(&elsewhere, place.ours()).unwrap();
        assert_eq!(place.host().claim().err(), Some(not_private(place.ours())));
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        // A file in its place.
        std::fs::remove_file(place.ours()).unwrap();
        std::fs::write(place.ours(), "").unwrap();
        assert_eq!(place.host().claim().err(), Some(not_private(place.ours())));
    }

    #[test]
    fn a_directory_of_somebody_else_is_refused() {
        let place = Place::new();
        // As seen by a user who is not the one the directories belong to.
        let mut host = place.host();
        host.user += 1;
        assert_eq!(host.claim().err(), Some(not_private(place.0.clone())));
        // The same for our own directory, where the one above passes.
        let nested = Linux::at(place.ours().join("deinklang"));
        let _claim = place.host().claim().unwrap();
        std::fs::set_permissions(place.ours(), Permissions::from_mode(0o700)).unwrap();
        let claim = nested.claim().unwrap();
        drop(claim);
        let theirs = place.ours().join("deinklang");
        let mut stranger = Linux::at(theirs.clone());
        stranger.user += 1;
        assert!(stranger.check_parent().is_err());
        // Nor is a directory of somebody else taken for ours, or touched.
        std::fs::set_permissions(&theirs, Permissions::from_mode(0o750)).unwrap();
        let opened = File::open(&theirs).unwrap();
        let refused = stranger.keep_private(&opened).err();
        assert_eq!(refused, Some(not_private(theirs.clone())));
        assert_eq!(mode(&theirs) & 0o777, 0o750);
    }

    #[test]
    fn a_lock_that_is_a_link_or_no_file_is_not_taken() {
        let place = Place::new();
        let host = place.host();
        host.private_directory().unwrap();
        let elsewhere = place.0.join("elsewhere");
        std::fs::write(&elsewhere, "").unwrap();
        symlink(&elsewhere, host.lock_file()).unwrap();
        assert!(matches!(host.claim(), Err(Fault::System { .. })));
        // What the link points at was left alone.
        assert_eq!(mode(&elsewhere) & 0o1000, 0);

        std::fs::remove_file(host.lock_file()).unwrap();
        DirBuilder::new().create(host.lock_file()).unwrap();
        assert!(host.claim().is_err());
        // Something that can be opened and is no file: a pipe of that
        // name.
        std::fs::remove_dir(host.lock_file()).unwrap();
        let pipe = rustix::fs::FileType::Fifo;
        let mode = rustix::fs::Mode::from_raw_mode(0o600);
        rustix::fs::mknodat(rustix::fs::CWD, host.lock_file(), pipe, mode, 0).unwrap();
        assert_eq!(host.claim().err(), Some(not_private(host.lock_file())));
    }

    #[test]
    fn only_one_service_holds_the_claim_at_a_time() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let started = Instant::now();
        assert_eq!(place.host().claim().err(), Some(Fault::Taken));
        // Not without waiting a moment for a service that is just ending.
        assert!(started.elapsed() >= CLAIM_PATIENCE);

        // One that ends meanwhile makes room. The one that waits for it
        // here waits for as long as it takes: how soon "meanwhile" comes
        // is up to the machine, and so is whether it is waiting already
        // or about to.
        let (trying, tried) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn({
            let mut host = place.host();
            host.patience = Duration::from_secs(600);
            move || {
                trying.send(()).unwrap();
                host.claim().is_ok()
            }
        });
        tried.recv().unwrap();
        drop(claim);
        assert!(waiting.join().unwrap());
        // And then the claim is there for the taking.
        let _again = host.claim().unwrap();
    }

    #[test]
    fn a_lock_on_a_file_that_is_no_longer_in_its_place_is_not_taken() {
        let place = Place::new();
        let host = place.host();
        host.private_directory().unwrap();
        let path = host.lock_file();
        let holder = File::create(&path).unwrap();
        assert_eq!(take(&holder, &path).ok(), Some(true));
        // Held: nobody else gets it, through whichever opening.
        let again = File::open(&path).unwrap();
        assert_eq!(take(&again, &path).ok(), Some(false));
        drop((holder, again));

        // Somebody tidies the runtime directory between the opening and
        // the locking: nobody holds a lock on what was opened, but the
        // next one would open another file, and both would hold "the"
        // lock.
        let opened = File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(take(&opened, &path).ok(), Some(false));
        let replaced = File::create(&path).unwrap();
        assert_eq!(take(&opened, &path).ok(), Some(false));
        assert_eq!(take(&replaced, &path).ok(), Some(true));
    }

    #[test]
    fn what_a_service_that_crashed_left_behind_is_cleared_away() {
        let place = Place::new();
        let host = place.host();
        // A socket nobody listens on. Never listened on in this process
        // either: a test next to this one may be starting a program, and
        // what that takes along for a moment would answer.
        host.private_directory().unwrap();
        let family = rustix::net::AddressFamily::UNIX;
        let socket = rustix::net::socket(family, rustix::net::SocketType::STREAM, None).unwrap();
        let address = rustix::net::SocketAddrUnix::new(host.socket_file()).unwrap();
        rustix::net::bind(&socket, &address).unwrap();
        drop(socket);
        assert!(host.socket_file().exists());
        assert_eq!(host.dialer().unwrap().dial().err(), Some(Dial::Nobody));

        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let (mut client, mut service) = connected(&host, &listener);
        client.writer.write_all(b"hello\n").unwrap();
        let mut heard = [0; 6];
        service.reader.read_exact(&mut heard).unwrap();
        assert_eq!(&heard, b"hello\n");
    }

    #[test]
    fn nobody_answers_where_no_service_runs() {
        let place = Place::new();
        let host = place.host();
        // Neither the directory nor the socket is there.
        assert_eq!(host.dialer().unwrap().dial().err(), Some(Dial::Nobody));
        assert!(!place.ours().exists());
        // Something in the place of the socket that is none.
        host.private_directory().unwrap();
        DirBuilder::new().create(host.socket_file()).unwrap();
        assert_eq!(host.dialer().unwrap().dial().err(), Some(Dial::Nobody));
        std::fs::remove_dir(host.socket_file()).unwrap();
        // A socket in a directory that cannot be entered.
        std::fs::set_permissions(place.ours(), Permissions::from_mode(0o600)).unwrap();
        let fault = host.dialer().unwrap().dial().err();
        assert!(
            matches!(fault, Some(Dial::Fault(Fault::System { .. }))),
            "{fault:?}"
        );
    }

    #[test]
    fn a_service_whose_lock_was_removed_is_still_the_only_one() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let accepting = std::thread::spawn(move || {
            let accepted = listener.accept();
            (listener, accepted.is_ok())
        });
        // Somebody tidies the runtime directory.
        std::fs::remove_file(host.lock_file()).unwrap();

        // The next one gets a lock, on a new file. But the socket answers.
        let second = place.host();
        let other_claim = second.claim().unwrap();
        assert_eq!(second.listen(&other_claim).err(), Some(Fault::Taken));
        let (listener, asked) = accepting.join().unwrap();
        assert!(asked);
        assert!(host.socket_file().exists());

        // And if a second socket had taken the place of the first, the
        // first would leave it alone when it goes.
        std::fs::remove_file(host.socket_file()).unwrap();
        let newer = UnixListener::bind(host.socket_file()).unwrap();
        drop(listener);
        assert!(host.socket_file().exists());
        drop(newer);
    }

    #[test]
    fn a_lock_file_that_is_replaced_while_it_is_taken_is_not_the_lock() {
        let place = Place::new();
        let host = place.host();
        let first = host.claim().unwrap();
        // Removed and claimed again and again while a third one claims:
        // whatever that one gets is the file that is there.
        std::fs::remove_file(host.lock_file()).unwrap();
        let second = host.claim().unwrap();
        let there = std::fs::symlink_metadata(host.lock_file()).unwrap();
        assert!(same_file(&there, &second._file.metadata().unwrap()));
        assert!(!same_file(&there, &first._file.metadata().unwrap()));
        assert_eq!(host.claim().err(), Some(Fault::Taken));
    }

    #[test]
    fn hanging_up_wakes_a_reader_and_the_other_end_notices() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let (client, mut service) = connected(&host, &listener);
        let mut client_reader = client.reader;
        let waiting = std::thread::spawn(move || client_reader.read(&mut [0; 8]).unwrap_or(0));
        // What was written before is still delivered.
        let mut writer = client.writer;
        writer.write_all(b"bye\n").unwrap();
        (client.hang_up)();
        assert_eq!(waiting.join().unwrap(), 0);
        let mut heard = Vec::new();
        service.reader.read_to_end(&mut heard).unwrap();
        assert_eq!(heard, b"bye\n");
    }

    #[test]
    fn a_write_to_a_peer_that_does_not_read_fails_after_the_stall_time() {
        let place = Place::new();
        let mut host = place.host();
        host.stall = Duration::from_millis(100);
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let (_client, mut service) = connected(&host, &listener);
        let block = [0_u8; 65_536];
        let started = Instant::now();
        let stalled = loop {
            if let Err(error) = service.writer.write_all(&block) {
                break error;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "it takes it all"
            );
        };
        assert_eq!(stalled.kind(), ErrorKind::WouldBlock);
    }

    #[test]
    fn a_connection_that_is_turned_away_is_told_why_and_never_waited_for() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        // It has said something that nobody reads, and goes on saying
        // so after it was let go of.
        let mut client = host.dialer().unwrap().dial().unwrap().split().unwrap();
        client.writer.write_all(b"hello\n").unwrap();
        listener.accept().unwrap().turn_away(b"no room\n");
        let _ = client.writer.write_all(b"quit\n");
        let mut heard = [0; 16];
        let count = client.reader.read(&mut heard).unwrap();
        assert_eq!(&heard[..count], b"no room\n");
        // After that there is nothing, or the news that nobody is there.
        assert_eq!(client.reader.read(&mut heard).unwrap_or(0), 0);

        // One that takes no more is not waited for: of something far
        // longer than its socket has room for, the rest is left unsaid.
        // Were it waited for, this would never come back.
        let client = host.dialer().unwrap().dial().unwrap();
        let service = listener.accept().unwrap();
        let endless = vec![b'x'; 16 * 1024 * 1024];
        let turning_away = std::thread::spawn(move || service.turn_away(&endless));
        ended(turning_away);
        drop(client);
    }

    #[test]
    fn closing_the_listener_never_waits_however_often_it_is_asked_for() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let close = listener.closer();
        // Nobody accepts, so nobody takes what the closer writes: more
        // of it than any line holds. A closer that waited for room would
        // never come back.
        let closing = std::thread::spawn(move || {
            for _ in 0..100_000 {
                close();
            }
        });
        ended(closing);
        assert_eq!(listener.accept().err(), Some(Closed));
    }

    #[test]
    fn closing_the_listener_wakes_whoever_accepts() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let close = listener.closer();
        let accepting = std::thread::spawn(move || listener.accept().err());
        close();
        assert_eq!(ended(accepting), Some(Closed));
        // The listener went with the thread, and the socket with it.
        assert!(!host.socket_file().exists());
    }

    #[test]
    fn closing_the_listener_needs_no_way_to_the_socket() {
        // The socket file is gone: somebody has tidied the directory.
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let close = listener.closer();
        let accepting = std::thread::spawn(move || listener.accept().err());
        std::fs::remove_file(host.socket_file()).unwrap();
        close();
        assert_eq!(ended(accepting), Some(Closed));

        // The whole directory is gone, as after the end of a session
        // that the service outlived, and another service has taken the
        // place. Closing the first is none of the second's business.
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let close = listener.closer();
        let accepting = std::thread::spawn(move || listener.accept().err());
        std::fs::remove_dir_all(place.ours()).unwrap();
        let second = place.host();
        let second_claim = second.claim().unwrap();
        let second_listener = second.listen(&second_claim).unwrap();
        close();
        assert_eq!(ended(accepting), Some(Closed));
        // The second was not asked for anything, and still listens: the
        // one that comes now is the first it hears of.
        assert!(second.socket_file().exists());
        let (mut client, mut service) = connected(&second, &second_listener);
        client.writer.write_all(b"hello\n").unwrap();
        let mut heard = [0; 6];
        service.reader.read_exact(&mut heard).unwrap();
        assert_eq!(&heard, b"hello\n");
        // More than once is no more than once.
        close();
        close();
    }

    #[test]
    fn a_service_whose_socket_file_is_gone_still_ends_when_it_is_told_or_asked_to() {
        use crate::audio::Scripted;
        use crate::config::Config;
        use crate::core::Core;
        use crate::hub::Hub;
        use crate::proto::{AudioState, Request, Role};
        use crate::server::testing::{Raw, eventually};
        use crate::server::{Ended, Limits, Stop, serve};
        use crate::wire::{Closing, FromService};

        for asked in [false, true] {
            let place = Place::new();
            let host = place.host();
            let claim = host.claim().unwrap();
            let listener = host.listen(&claim).unwrap();
            let stop = Stop::new();
            let service = std::thread::spawn({
                let stop = stop.clone();
                move || {
                    let audio = Scripted::new(AudioState::Running);
                    let core = Core::new(audio, Config::default(), None);
                    let hub = Hub::new(core, "Microphone".into(), None, Lifetime::Stays);
                    serve(hub, listener, claim, &stop, Limits::default(), &mut |_| {})
                }
            });
            // A window that has been there since before.
            let mut window = Raw::on(host.dialer().unwrap().dial().unwrap());
            window.hello(Role::Window);
            assert!(matches!(window.hear(), FromService::Event(_)));
            std::fs::remove_file(host.socket_file()).unwrap();

            let (closing, ended) = if asked {
                window.ask(Request::Quit);
                (Closing::Asked, Ended::Asked)
            } else {
                stop.ask();
                (Closing::Signal, Ended::Signal)
            };
            assert_eq!(window.rest(), [FromService::Closing(closing)]);
            eventually("the service to end", || service.is_finished().then_some(()));
            assert_eq!(service.join().unwrap().unwrap(), ended);
            // The claim is free for the next one.
            let _next = host.claim().unwrap();
        }
    }

    #[test]
    fn a_process_of_another_user_is_turned_away_at_both_ends() {
        let place = Place::new();
        let host = place.host();
        let claim = host.claim().unwrap();

        // A service that takes this user for a stranger: the connection
        // is closed without a word, and the next one is waited for.
        let mut wary = place.host();
        wary.peers += 1;
        let listener = wary.listen(&claim).unwrap();
        let close = listener.closer();
        let accepting = std::thread::spawn(move || listener.accept().err());
        let mut refused = host.dialer().unwrap().dial().unwrap().split().unwrap();
        assert_eq!(refused.reader.read(&mut [0; 8]).unwrap_or(0), 0);
        close();
        assert_eq!(ended(accepting), Some(Closed));

        // A client that finds somebody else listening does not talk.
        let listener = host.listen(&claim).unwrap();
        assert_eq!(wary.dialer().unwrap().dial().err(), Some(Dial::Stranger));
        drop(listener);
    }

    #[test]
    fn a_path_that_is_too_long_for_a_socket_is_said_to_be() {
        let place = Place::new();
        let deep = place.0.join("x".repeat(120));
        DirBuilder::new().mode(0o700).create(&deep).unwrap();
        let host = Linux::at(deep.join("deinklang"));
        let claim = host.claim().unwrap();
        let refused = host.listen(&claim).err();
        let socket = host.socket_file();
        assert!(matches!(
            &refused,
            Some(Fault::System { path, words }) if *path == socket && !words.is_empty()
        ));
    }

    #[test]
    fn the_place_is_where_the_session_says() {
        let place = Linux::for_this_user().map(|host| host.directory);
        let missing = Fault::NoPlace(NoPlace::NotSet("XDG_RUNTIME_DIR"));
        assert_eq!(place, paths::runtime_dir().ok_or(missing));
    }

    #[test]
    fn requests_to_end_in_quick_succession_are_one_and_a_repeated_one_is_impatience() {
        let moment = Some(Duration::from_millis(1));
        // The first of anything.
        assert!(!impatient(true, false, None));
        assert!(!impatient(false, false, None));
        // SIGTERM and SIGHUP back to back, as a session that ends sends
        // them, or a terminal that hangs up twice.
        assert!(!impatient(false, false, moment));
        // Ctrl+C after another signal is the first Ctrl+C.
        assert!(!impatient(true, false, moment));
        // Ctrl+C twice: the end takes too long for whoever sits there.
        assert!(impatient(true, true, moment));
        // Anything that comes when the end should long be over.
        assert!(impatient(false, false, Some(FORCE_AFTER)));
        assert!(!impatient(
            false,
            true,
            Some(FORCE_AFTER - Duration::from_millis(1))
        ));
    }

    #[test]
    fn a_program_that_is_started_is_waited_for() {
        let launcher = ProgramLauncher::new(|order| {
            let mut command = Command::new("sh");
            let code = match order.lifetime {
                Lifetime::Stays => "exit 0",
                Lifetime::WithWindows => "read -r _ && test \"$1\" = podcast.toml",
            };
            command.args(["-c", code, "sh"]).args(&order.config_file);
            command
        });
        // Its input is nothing, so both end at once.
        for lifetime in [Lifetime::Stays, Lifetime::WithWindows] {
            let order = Order {
                lifetime,
                config_file: Some("podcast.toml".into()),
            };
            let mut launched = launcher.launch(&order).unwrap();
            let started = Instant::now();
            while !launched.ended() {
                assert!(started.elapsed() < Duration::from_secs(30));
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let nothing = ProgramLauncher::new(|_| Command::new("/nonexistent/program"));
        let order = Order::lasting(Lifetime::Stays);
        let said = nothing.launch(&order).err().unwrap();
        assert!(!said.is_empty());
    }

    #[test]
    fn the_program_that_runs_can_be_started_again_also_when_its_file_is_gone() {
        // The tests are a program whose file is there.
        assert_eq!(this_program(), std::env::current_exe().unwrap());
        // A program whose file was replaced is called "... (deleted)".
        let gone = PathBuf::from("/usr/bin/deinklang (deleted)");
        assert_eq!(startable(Some(gone)), Path::new("/proc/self/exe"));
        assert_eq!(startable(None), Path::new("/proc/self/exe"));
        // The kernel's way to it works whatever became of the file.
        let mut again = Command::new("/proc/self/exe");
        again.args(["--list", "--exact", "no test of this name"]);
        let output = again.stdout(Stdio::null()).stderr(Stdio::null()).status();
        assert!(output.unwrap().success());
    }
}
