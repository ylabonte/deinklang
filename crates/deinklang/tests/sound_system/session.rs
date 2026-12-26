//! A sound system of the tests' own.
//!
//! What is under test finds PipeWire through the environment of its
//! process, and a process has one environment for all of its threads:
//! changing it while the tests run side by side is not an option. So every
//! test here runs in a process of its own. The test as cargo starts it sets
//! up a place, starts a PipeWire server in it, and runs itself once more as
//! a child whose environment names that server and nothing else. The body
//! of the test only runs in the child. That way every test also has a
//! server to itself, they all run at the same time, and a test can try what
//! happens without a server or when the server goes away.
//!
//! Nothing of the user's session is in reach of the server or of the child.
//! Their environment is built from nothing: a runtime directory, a
//! configuration directory and a home that were made for this one test, the
//! socket of the server by its full path, and no session bus. The server
//! reads a configuration written here, which names no sound card.
//!
//! There is no session manager either. The two things one would do are done
//! here: programs set up their own ports (a line of client configuration),
//! and the tests connect ports themselves with `pw-link`.
//!
//! Nobody grants realtime priority in here (there is no bus to ask RTKit
//! on), as on a build server: everything has to work without it.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt::Debug;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Names the session's directory to the process the test body runs in.
const INSIDE: &str = "DEINKLANG_TEST_SESSION";
/// Names the process of the session's server, where there is one.
const SERVER: &str = "DEINKLANG_TEST_SERVER";

/// How long anything may take before the test gives up. Nothing waits this
/// long unless something is broken.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long a whole test may take in its own process.
const TEST_PATIENCE: Duration = Duration::from_secs(120);
/// How long one of PipeWire's tools may take. They are done within
/// milliseconds, except that now and then one of them never is: `pw-cli`
/// of PipeWire 1.0 has been seen waiting for ever on a busy machine. Such
/// a one is stopped and asked again.
const TOOL_PATIENCE: Duration = Duration::from_secs(5);

/// The microphone that hums: a steady tone.
pub const MICROPHONE: &str = "test-microphone";
pub const MICROPHONE_NAME: &str = "Test microphone";
/// Where the hum comes out.
pub const MICROPHONE_PORT: &str = "test-microphone:capture_MONO";
/// A second microphone like the first, with a higher hum.
pub const SPARE_MICROPHONE: &str = "spare-microphone";
pub const SPARE_MICROPHONE_NAME: &str = "A spare microphone";
pub const SPARE_MICROPHONE_PORT: &str = "spare-microphone:capture_MONO";
/// A microphone that has a nickname and no description.
pub const NICKNAMED_MICROPHONE: &str = "nicknamed-microphone";
pub const NICKNAMED_MICROPHONE_NAME: &str = "Nickname of a microphone";
/// A microphone that has neither.
pub const UNNAMED_MICROPHONE: &str = "unnamed-microphone";
/// All the microphones of the server.
pub const MICROPHONES: [&str; 4] = [
    MICROPHONE,
    SPARE_MICROPHONE,
    NICKNAMED_MICROPHONE,
    UNNAMED_MICROPHONE,
];

/// The pitch of the test microphone's hum and of the spare one's.
pub const HUM_HZ: f32 = 440.0;
pub const SPARE_HUM_HZ: f32 = 1_000.0;
/// Peak of both, as a fraction of full scale (-20 dBFS).
pub const HUM_AMPLITUDE: f32 = 0.1;

/// Where a program that captures has its input, and where the virtual
/// microphone has its output.
pub const CAPTURE_PORT: &str = "deinklang_capture:input_MONO";
pub const VIRTUAL_MICROPHONE_PORT: &str = "deinklang:capture_MONO";

const RECORDER: &str = "test-recorder";
const RECORDER_PORT: &str = "test-recorder:input_MONO";

/// The programs the tests start, and where to get them.
const PROGRAMS: [&str; 4] = ["pipewire", "pw-cli", "pw-link", "pw-record"];
const INSTALL: &str = "These tests start a PipeWire server of their own and need its programs. \
     On Debian and Ubuntu: sudo apt install pipewire-bin";

/// Four microphones and a loudspeaker, none of them hardware. The two
/// that hum are generators of the server itself (it wants them to have an
/// input as well, which stays unused). The server gets its own name for
/// the file so that no addition a system or a user keeps for
/// `pipewire.conf` applies to it.
const SERVER_CONFIGURATION: &str = r#"
context.properties = {
    core.daemon  = true
    core.name    = pipewire-0
    support.dbus = false
    default.clock.rate    = 48000
    default.clock.quantum = 256
}
context.spa-libs = {
    audio.convert.* = audioconvert/libspa-audioconvert
    support.*       = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-spa-node-factory }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-access }
    { name = libpipewire-module-adapter }
    { name = libpipewire-module-link-factory }
    { name = libpipewire-module-filter-chain
        args = {
            audio.rate     = 48000
            audio.channels = 1
            audio.position = [ MONO ]
            filter.graph = {
                nodes = [
                    { type = builtin label = sine name = hum control = { "Freq" = 440.0 "Ampl" = 0.1 } }
                    { type = builtin label = mixer name = mix }
                ]
                links   = [ { output = "hum:Out" input = "mix:In 2" } ]
                inputs  = [ "mix:In 1" ]
                outputs = [ "mix:Out" ]
            }
            capture.props = {
                node.name = "test-microphone-unused"
                adapter.auto-port-config = { mode = dsp monitor = false position = preserve }
            }
            playback.props = {
                node.name        = "test-microphone"
                node.description = "Test microphone"
                media.class      = "Audio/Source"
                adapter.auto-port-config = { mode = dsp monitor = false position = preserve }
            }
        }
    }
    { name = libpipewire-module-filter-chain
        args = {
            audio.rate     = 48000
            audio.channels = 1
            audio.position = [ MONO ]
            filter.graph = {
                nodes = [
                    { type = builtin label = sine name = hum control = { "Freq" = 1000.0 "Ampl" = 0.1 } }
                    { type = builtin label = mixer name = mix }
                ]
                links   = [ { output = "hum:Out" input = "mix:In 2" } ]
                inputs  = [ "mix:In 1" ]
                outputs = [ "mix:Out" ]
            }
            capture.props = {
                node.name = "spare-microphone-unused"
                adapter.auto-port-config = { mode = dsp monitor = false position = preserve }
            }
            playback.props = {
                node.name        = "spare-microphone"
                node.description = "A spare microphone"
                media.class      = "Audio/Source/Virtual"
                adapter.auto-port-config = { mode = dsp monitor = false position = preserve }
            }
        }
    }
]
context.objects = [
    { factory = spa-node-factory
        args = {
            factory.name    = support.node.driver
            node.name       = Dummy-Driver
            node.group      = pipewire.dummy
            priority.driver = 20000
        }
    }
    { factory = adapter
        args = {
            factory.name   = support.null-audio-sink
            node.name      = "nicknamed-microphone"
            node.nick      = "Nickname of a microphone"
            media.class    = "Audio/Source"
            audio.position = "MONO"
        }
    }
    { factory = adapter
        args = {
            factory.name   = support.null-audio-sink
            node.name      = "unnamed-microphone"
            media.class    = "Audio/Source"
            audio.position = "MONO"
        }
    }
    { factory = adapter
        args = {
            factory.name     = support.null-audio-sink
            node.name        = "test-loudspeaker"
            node.description = "Test loudspeaker"
            media.class      = "Audio/Sink"
            audio.position   = "MONO"
        }
    }
]
"#;

/// What a session manager would do for every program that plays or
/// records: give it its ports.
const CLIENT_CONFIGURATION: &str = "\
stream.properties = {
    adapter.auto-port-config = { mode = dsp monitor = false position = preserve }
}
";

/// Starts the server and stays with it: when the test process goes away,
/// however that happens, its end of the pipe closes, the `read` returns,
/// and the server is stopped.
const KEEPER: &str = r#"
"$@" >&2 &
server=$!
trap 'kill "$server" 2>/dev/null; wait "$server"' EXIT
trap 'exit' HUP INT TERM
echo "$server"
read -r _
"#;

/// Waits until `look` succeeds. Other processes are involved everywhere
/// here, and they take the time they take. What `look` has to say about a
/// failure goes into the complaint, should the wait be given up.
fn wait<T>(what: &str, mut look: impl FnMut() -> Result<T, String>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match look() {
            Ok(found) => return found,
            Err(remark) => assert!(
                Instant::now() < deadline,
                "gave up waiting for {what}{remark}"
            ),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Waits until `look` finds what the test is waiting for.
pub fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    wait(what, || look().ok_or_else(String::new))
}

/// Like [`eventually`], for a `look` that can show what it found instead:
/// the last of that is part of the complaint.
pub fn eventually_or<T, Instead: Debug>(
    what: &str,
    mut look: impl FnMut() -> Result<T, Instead>,
) -> T {
    wait(what, || {
        look().map_err(|instead| format!("; the last was {instead:?}"))
    })
}

/// Waits for a program to end by itself. Nothing if it takes longer than
/// `patience`.
fn ended_within(program: &mut Child, patience: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + patience;
    loop {
        if let Some(status) = program.try_wait().unwrap() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn program(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("the program `{name}` was not found. {INSTALL}"))
}

/// The test's own place in the file system, gone when the test is over.
struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let mut builder = std::fs::DirBuilder::new();
        // What a runtime directory has to be: the user's alone.
        builder.mode(0o700);
        loop {
            let directory = std::env::temp_dir().join(format!(
                "deinklang-pipewire-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            match builder.create(&directory) {
                Ok(()) => break Self(directory),
                // Left behind by a process of the same number that was killed.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{}: {error}", directory.display()),
            }
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The server and the shell that keeps it. Dropping it stops both.
struct Server {
    keeper: Child,
    /// The keeper stops the server when this closes.
    lifeline: Option<ChildStdin>,
    process: u32,
}

impl Server {
    fn start(session: &Session) -> Self {
        let configuration = session.file("deinklang-test-server.conf");
        std::fs::write(&configuration, SERVER_CONFIGURATION).unwrap();
        let log = session.file("server.log");

        let mut keeper = session
            .command("sh")
            .args(["-c", KEEPER, "sh"])
            .arg(program("pipewire"))
            .arg("-c")
            .arg(&configuration)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .expect("could not start a shell");
        let lifeline = keeper.stdin.take();
        let mut line = String::new();
        BufReader::new(keeper.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let process = line
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("the server did not start: {line:?}"));
        let server = Self {
            keeper,
            lifeline,
            process,
        };

        // The server takes connections before all of its microphones are
        // there.
        let deadline = Instant::now() + PATIENCE;
        while UnixStream::connect(session.socket()).is_err()
            || MICROPHONES
                .iter()
                .any(|microphone| session.node(microphone).is_none())
        {
            assert!(
                at_work(process) && Instant::now() < deadline,
                "the PipeWire server did not come up. {INSTALL}\nIt said:\n{}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        server
    }
}

/// Whether a process is still running, and not just waiting to be
/// collected by the one that started it.
fn at_work(process: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{process}/stat"))
        .is_ok_and(|status| !status.contains(") Z "))
}

impl Drop for Server {
    fn drop(&mut self) {
        self.lifeline = None;
        let _ = self.keeper.wait();
    }
}

/// The private sound system as the body of a test sees it.
pub struct Session {
    directory: PathBuf,
    server: Option<u32>,
}

/// Something the sound server keeps: a node (a microphone, a stream of a
/// program) or a client (a program that is connected).
#[derive(Debug)]
pub struct Object {
    pub id: u32,
    properties: HashMap<String, String>,
}

impl Object {
    pub fn property(&self, key: &str) -> Option<&str> {
        self.properties.get(key).map(String::as_str)
    }
}

impl Session {
    /// A path in the session's directory, for whatever a test wants to keep
    /// in a file.
    pub fn file(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    fn socket(&self) -> PathBuf {
        self.directory.join("runtime/pipewire-0")
    }

    /// A program that will see this session and nothing of the user's.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command.env_clear();
        // The second is where a measurement of the test coverage is kept.
        for inherited in ["PATH", "LLVM_PROFILE_FILE", "RUST_BACKTRACE"] {
            if let Some(value) = std::env::var_os(inherited) {
                command.env(inherited, value);
            }
        }
        command
            .env("HOME", self.directory.join("home"))
            .env("XDG_CONFIG_HOME", self.directory.join("config"))
            .env("XDG_RUNTIME_DIR", self.directory.join("runtime"))
            .env("PIPEWIRE_RUNTIME_DIR", self.directory.join("runtime"))
            // By its full path: PipeWire then looks nowhere else.
            .env("PIPEWIRE_REMOTE", self.socket())
            // Nobody to ask for realtime priority, as on a build server.
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", self.directory.join("no-bus").display()),
            )
            .stdin(Stdio::null());
        command
    }

    /// The program under test.
    pub fn deinklang(&self) -> Command {
        self.command(env!("CARGO_BIN_EXE_deinklang"))
    }

    /// Runs one of PipeWire's tools to its end; what it printed if it
    /// succeeded, what it complained about if not.
    fn tool(&self, name: &str, arguments: &[&str]) -> Result<String, String> {
        // It prints into files, so that nobody has to read while it runs.
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let [printed, complained] = ["printed", "complained"].map(|what| {
            self.file(&format!(
                "{name}-{}-{}.{what}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ))
        });
        let mut tool = Running(
            self.command(program(name))
                .args(arguments)
                .stdout(std::fs::File::create(&printed).unwrap())
                .stderr(std::fs::File::create(&complained).unwrap())
                .spawn()
                .unwrap_or_else(|error| panic!("{name}: {error}")),
        );
        let ended = ended_within(&mut tool.0, TOOL_PATIENCE);
        // Stopped, if it is still at it.
        drop(tool);
        let [printed, complained] = [printed, complained].map(|file| {
            let said = std::fs::read(&file).unwrap_or_default();
            let _ = std::fs::remove_file(file);
            String::from_utf8_lossy(&said).into_owned()
        });
        match ended {
            Some(status) if status.success() => Ok(printed),
            Some(_) => Err(complained),
            None => Err(format!("{name} did not end")),
        }
    }

    /// Everything the server knows about its objects of one kind: `Node`
    /// or `Client`.
    fn objects(&self, kind: &str) -> Vec<Object> {
        let listing = eventually_or("the server to say what it has", || {
            self.tool("pw-cli", &["info", "all"])
        });
        let kind = format!("PipeWire:Interface:{kind}/");
        let mut objects = Vec::new();
        let mut current: Option<Object> = None;
        let mut wanted = false;
        for line in listing.lines() {
            let line = line.trim_start_matches('*').trim();
            if let Some(id) = line.strip_prefix("id: ") {
                objects.extend(current.take().filter(|_| wanted));
                wanted = false;
                current = Some(Object {
                    id: id.parse().unwrap(),
                    properties: HashMap::new(),
                });
            } else if let Some(interface) = line.strip_prefix("type: ") {
                wanted = interface.starts_with(&kind);
            } else if let (Some((key, value)), Some(object)) =
                (line.split_once(" = "), &mut current)
            {
                object
                    .properties
                    .insert(key.to_owned(), value.trim_matches('"').to_owned());
            }
        }
        objects.extend(current.filter(|_| wanted));
        objects
    }

    /// Everything the server knows about its nodes.
    pub fn nodes(&self) -> Vec<Object> {
        self.objects("Node")
    }

    pub fn node(&self, name: &str) -> Option<Object> {
        self.nodes()
            .into_iter()
            .find(|node| node.property("node.name") == Some(name))
    }

    /// A node that is there or about to be. A program that has just
    /// connected has not been heard by the server yet, let alone its
    /// streams.
    pub fn awaited(&self, name: &str) -> Object {
        eventually(&format!("the node {name}"), || self.node(name))
    }

    /// The program a node belongs to, as the server knows it.
    pub fn client_of(&self, node: &Object) -> Object {
        let id = node.property("client.id").and_then(|id| id.parse().ok());
        self.objects("Client")
            .into_iter()
            .find(|client| Some(client.id) == id)
            .unwrap_or_else(|| panic!("the server does not know whose this is: {node:?}"))
    }

    /// Connects an output to an input, as soon as both exist.
    pub fn connect(&self, output: &str, input: &str) {
        eventually_or(&format!("{output} and {input} to be connected"), || {
            match self.tool("pw-link", &[output, input]) {
                // An attempt that did not end may have got that far.
                Err(complaint) if !complaint.contains("File exists") => Err(complaint),
                _ => Ok(()),
            }
        });
    }

    /// Takes a node away, the way unplugging a microphone does.
    pub fn remove(&self, node: &str) {
        let id = self
            .node(node)
            .unwrap_or_else(|| panic!("there is no node {node}"))
            .id;
        eventually_or(&format!("{node} to be gone"), || {
            let asked = self.tool("pw-cli", &["destroy", &id.to_string()]);
            if self.node(node).is_none() {
                Ok(())
            } else {
                Err(asked)
            }
        });
    }

    /// Ends the sound server while everything else carries on.
    pub fn stop_server(&self) {
        let server = self.server.expect("this session has no server");
        signal("TERM", server);
        eventually("the server to be gone", || {
            UnixStream::connect(self.socket()).is_err().then_some(())
        });
    }

    /// Starts recording what the virtual microphone delivers, like a voice
    /// chat would.
    pub fn record(&self) -> Recorder {
        let file = self.file("recording.wav");
        let recorder = self
            .command(program("pw-record"))
            // The test connects it, nobody else is to.
            .args(["--target", "0"])
            .args(["--rate", "48000", "--channels", "1", "--format", "f32"])
            .args(["--properties", &format!("{{ node.name = {RECORDER} }}")])
            .arg(&file)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let recorder = Recorder {
            process: Running(recorder),
            file,
        };
        self.connect(VIRTUAL_MICROPHONE_PORT, RECORDER_PORT);
        recorder
    }
}

fn signal(name: &str, process: u32) {
    let status = Command::new("sh")
        .args(["-c", "kill -s \"$1\" \"$2\"", "sh", name])
        .arg(process.to_string())
        .status()
        .unwrap();
    assert!(status.success(), "could not send {name} to {process}");
}

/// A program that records the virtual microphone into a file.
pub struct Recorder {
    process: Running,
    file: PathBuf,
}

impl Recorder {
    /// Lets the recording grow to `samples`, ends it and returns all of it.
    pub fn finish(mut self, samples: usize) -> Vec<f32> {
        let bytes = (samples * size_of::<f32>()) as u64;
        eventually("the recording", || {
            let written = std::fs::metadata(&self.file).map_or(0, |file| file.len());
            (written >= bytes).then_some(())
        });
        // Asked to stop, the program completes the file.
        signal("INT", self.process.0.id());
        ended_within(&mut self.process.0, PATIENCE).expect("the recorder did not end");
        hound::WavReader::open(&self.file)
            .unwrap()
            .samples::<f32>()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

/// A child process that is stopped when the test lets go of it, whatever
/// the reason.
pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs `body` in a process of its own, with a sound server of its own.
pub fn with_sound_server(body: impl FnOnce(&Session)) {
    isolated(true, body);
}

/// Runs `body` in a process of its own that has nowhere to find a sound
/// server.
pub fn without_sound_server(body: impl FnOnce(&Session)) {
    isolated(false, body);
}

fn isolated(with_server: bool, body: impl FnOnce(&Session)) {
    // In the process that was started for it, the test is its body.
    if let Some(directory) = std::env::var_os(INSIDE) {
        let session = Session {
            directory: directory.into(),
            server: std::env::var(SERVER).ok().and_then(|id| id.parse().ok()),
        };
        body(&session);
        // Tells the test outside that the body ran, and ran to its end.
        std::fs::write(session.file("done"), "").unwrap();
        return;
    }

    for name in PROGRAMS {
        program(name);
    }
    let place = Place::new();
    let mut session = Session::set_up(&place.0);
    let server = with_server.then(|| Server::start(&session));
    session.server = server.as_ref().map(|server| server.process);

    let ended = session.run_this_test();
    let said = std::fs::read_to_string(session.file("test.log")).unwrap_or_default();
    let server_said = std::fs::read_to_string(session.file("server.log")).unwrap_or_default();
    let done = session.file("done").exists();
    // Everything is put away before the verdict, which may be a panic.
    drop(server);
    drop(place);

    let report = format!("It said:\n{said}\nThe sound server said:\n{server_said}");
    match ended {
        None => panic!("the test did not end in time. {report}"),
        Some(status) if !status.success() => panic!("the test failed. {report}"),
        Some(_) => assert!(done, "the test did not run. {report}"),
    }
}

impl Session {
    /// Fills a new place with what a session consists of.
    fn set_up(directory: &Path) -> Self {
        let session = Self {
            directory: directory.to_owned(),
            server: None,
        };
        let mut private = std::fs::DirBuilder::new();
        private.mode(0o700);
        private.create(session.file("runtime")).unwrap();
        std::fs::create_dir(session.file("home")).unwrap();
        // PipeWire 1.0 has two configurations for programs, later versions
        // one.
        for configuration in ["client.conf.d", "client-rt.conf.d"] {
            let directory = session.file("config/pipewire").join(configuration);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("ports.conf"), CLIENT_CONFIGURATION).unwrap();
        }
        session
    }

    /// Runs the test that is calling once more, in a process that sees
    /// this session, and waits for it. Nothing if it does not end.
    fn run_this_test(&self) -> Option<ExitStatus> {
        // The test framework runs every test in a thread that has the
        // name of the test.
        let thread = std::thread::current();
        let test = thread
            .name()
            .filter(|name| *name != "main")
            .expect("the tests here have to run in a thread named after them");

        let output = std::fs::File::create(self.file("test.log")).unwrap();
        let mut command = self.command(std::env::current_exe().unwrap());
        command
            .args([test, "--exact", "--nocapture", "--test-threads", "1"])
            .env(INSIDE, &self.directory)
            .stdout(output.try_clone().unwrap())
            .stderr(output);
        if let Some(server) = self.server {
            command.env(SERVER, server.to_string());
        }
        let mut child = Running(command.spawn().unwrap());
        ended_within(&mut child.0, TEST_PATIENCE)
    }
}
