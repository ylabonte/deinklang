//! Linux: PipeWire.
//!
//! Two streams on one connection. The first captures the microphone and runs
//! the callback. The second is a node of the class `Audio/Source`, which is
//! all it takes for PipeWire (and through it PulseAudio and JACK programs) to
//! list it as a microphone. Both share a node group, so the graph schedules
//! them from the same clock and no resampling is needed between them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamBox, StreamFlags};

use super::{AudioCallback, Error, InputDevice, StreamConfig, StreamState};
use crate::VIRTUAL_MIC_ID;
use crate::identity::ID;

const BYTES_PER_SAMPLE: usize = size_of::<f32>();
/// Largest block handed to the callback at once.
const MAX_BLOCK: usize = 8_192;
/// Capacity of the hand-over between the two streams, in samples.
const HANDOVER_CAPACITY: usize = 65_536;
/// Samples waiting in the hand-over beyond this many blocks are stale (the
/// virtual microphone was not being read) and are skipped.
const STALE_BLOCKS: usize = 3;
/// Block size asked of the graph. Smaller blocks mean less delay; other
/// programs in the same graph can still ask for less.
const BLOCK_FRAMES: u32 = 256;
/// How long to wait for the list of devices.
const LIST_TIMEOUT: Duration = Duration::from_secs(2);

/// A problem as PipeWire describes it, marked as its words.
fn in_its_words(problem: impl std::fmt::Display) -> Error {
    Error::Backend(format!("PipeWire: {problem}"))
}

impl From<pw::Error> for Error {
    fn from(error: pw::Error) -> Self {
        in_its_words(error)
    }
}

struct Stop;

pub struct Stream {
    stop: pw::channel::Sender<Stop>,
    thread: Option<JoinHandle<()>>,
    state: Arc<Mutex<StreamState>>,
}

impl Stream {
    pub fn state(&self) -> StreamState {
        self.state
            .lock()
            .map_or_else(|poisoned| poisoned.into_inner().clone(), |s| s.clone())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // The thread may already have ended on its own after an error.
        let _ = self.stop.send(Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn set_state(state: &Mutex<StreamState>, new: StreamState) {
    if let Ok(mut state) = state.lock() {
        // A failure is final; later state changes of a dying stream must not
        // hide what went wrong.
        if !matches!(*state, StreamState::Failed(_)) {
            *state = new;
        }
    }
}

pub fn open(config: StreamConfig, callback: Box<dyn AudioCallback>) -> Result<Stream, Error> {
    // A second instance would put a second virtual microphone of the same
    // name next to the first. A node of this process does not count: a
    // stream that was just closed may still be listed for a moment.
    if sources()?
        .iter()
        .any(|node| node.name == VIRTUAL_MIC_ID && node.process != Some(std::process::id()))
    {
        return Err(Error::AlreadyRunning);
    }

    let (stop, stop_receiver) = pw::channel::channel::<Stop>();
    let (ready, ready_receiver) = mpsc::channel::<Result<(), Error>>();
    let state = Arc::new(Mutex::new(StreamState::Connecting));

    let thread_state = state.clone();
    let thread = std::thread::Builder::new()
        .name(format!("{ID}-pipewire"))
        .spawn(move || {
            if let Err(error) = run(&config, callback, stop_receiver, &ready, &thread_state) {
                set_state(&thread_state, StreamState::Failed(error.clone()));
                let _ = ready.send(Err(error));
            }
        })
        .map_err(|e| Error::ThreadNotStarted(e.to_string()))?;

    match ready_receiver.recv() {
        Ok(Ok(())) => Ok(Stream {
            stop,
            thread: Some(thread),
            state,
        }),
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(error)
        }
        Err(_) => {
            let _ = thread.join();
            Err(Error::ThreadEnded)
        }
    }
}

/// A mono 32-bit float format at the given rate, serialised the way stream
/// parameters want it.
fn mono_format(sample_rate: u32) -> Result<Vec<u8>, Error> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(sample_rate);
    info.set_channels(1);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    info.set_position(position);

    let object = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(object),
    )
    .map(|(cursor, _)| cursor.into_inner())
    .map_err(|_| Error::Format)
}

struct Capture {
    callback: Box<dyn AudioCallback>,
    to_source: rtrb::Producer<f32>,
    source_reading: Arc<AtomicBool>,
    input: Vec<f32>,
    output: Vec<f32>,
}

struct Source {
    from_capture: rtrb::Consumer<f32>,
}

fn capture_process(stream: &pw::stream::Stream, capture: &mut Capture) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let Some(data) = buffer.datas_mut().first_mut() else {
        return;
    };
    let offset = data.chunk().offset() as usize;
    let size = data.chunk().size() as usize;
    let Some(bytes) = data.data() else {
        return;
    };
    let end = offset.saturating_add(size).min(bytes.len());
    let bytes = &bytes[offset.min(end)..end];

    for block in bytes.chunks(MAX_BLOCK * BYTES_PER_SAMPLE) {
        let frames = block.len() / BYTES_PER_SAMPLE;
        let input = &mut capture.input[..frames];
        let output = &mut capture.output[..frames];
        for (sample, raw) in input
            .iter_mut()
            .zip(block.as_chunks::<BYTES_PER_SAMPLE>().0)
        {
            *sample = f32::from_le_bytes(*raw);
        }
        capture.callback.process(input, output);

        // Hand the result to the virtual microphone, if a program is reading
        // from it. Should the hand-over be full the block is lost; the other
        // side skips what has become stale.
        if capture.source_reading.load(Ordering::Relaxed) {
            let space = capture.to_source.slots().min(frames);
            if let Ok(chunk) = capture.to_source.write_chunk_uninit(space) {
                chunk.fill_from_iter(output.iter().copied());
            }
        }
    }
}

fn source_process(stream: &pw::stream::Stream, source: &mut Source) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let requested = usize::try_from(buffer.requested()).unwrap_or(usize::MAX);
    let Some(data) = buffer.datas_mut().first_mut() else {
        return;
    };
    let frames = {
        let Some(bytes) = data.data() else {
            return;
        };
        let capacity = bytes.len() / BYTES_PER_SAMPLE;
        let frames = if requested > 0 {
            requested.min(capacity)
        } else {
            capacity
        };

        let mut available = source.from_capture.slots();
        if available > STALE_BLOCKS * frames.max(BLOCK_FRAMES as usize) {
            if let Ok(stale) = source.from_capture.read_chunk(available) {
                stale.commit_all();
            }
            available = 0;
        }
        let ready = available.min(frames);
        // If the capture side has not delivered enough yet (it runs later in
        // the same cycle, or the stream has just started), silence comes
        // first, so that what follows continues without another gap.
        let silence = frames - ready;
        bytes[..silence * BYTES_PER_SAMPLE].fill(0);
        if let Ok(chunk) = source.from_capture.read_chunk(ready) {
            let (first, second) = chunk.as_slices();
            let (target, _) = bytes[silence * BYTES_PER_SAMPLE..frames * BYTES_PER_SAMPLE]
                .as_chunks_mut::<BYTES_PER_SAMPLE>();
            for (raw, sample) in target.iter_mut().zip(first.iter().chain(second)) {
                *raw = sample.to_le_bytes();
            }
            chunk.commit_all();
        }
        frames
    };
    let chunk = data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.stride_mut() = BYTES_PER_SAMPLE as i32;
    *chunk.size_mut() = (frames * BYTES_PER_SAMPLE) as u32;
}

/// From this version on PipeWire gives the audio thread of every client
/// realtime priority. Before, the configuration for clients does not load
/// the module that does it.
const REALTIME_BY_DEFAULT_SINCE: (u32, u32, u32) = (1, 3, 81);

/// An addition to the client configuration that loads the realtime module.
///
/// The module is told to leave out the desktop portal. That route is meant
/// for sandboxed programs. xdg-desktop-portal 1.20 needs a process handle
/// for it that the D-Bus daemon 1.14 does not hand out (Linux Mint 22.3
/// ships that pair): the portal refuses, the module believes it succeeded,
/// and the thread stays as it was. Without the portal the module uses the
/// user's own limits where they allow realtime scheduling, and asks RTKit
/// otherwise.
///
/// PipeWire reads such an addition from 0.3.57 on, and the module knows
/// the option from 0.3.73 on. Older libraries ignore what they do not know
/// and behave as they did without this.
const REALTIME_OVERRIDE: &str = "\
context.modules = [
    { name = libpipewire-module-rt
        args = { rtportal.enabled = false }
        flags = [ ifexists nofail ]
    }
]
";
const REALTIME_OVERRIDE_NAME: &str = "realtime.conf";

/// Version of the PipeWire library this process runs with.
fn library_version() -> String {
    // SAFETY: the function takes nothing and returns a pointer to a static,
    // NUL-terminated string (or, defensively, null).
    let version = unsafe { pw::sys::pw_get_library_version() };
    if version.is_null() {
        return String::new();
    }
    // SAFETY: not null, and static and NUL-terminated as said above.
    unsafe { std::ffi::CStr::from_ptr(version) }
        .to_string_lossy()
        .into_owned()
}

/// Whether a library of this version leaves it to the client to load the
/// realtime module.
fn needs_realtime_module(version: &str) -> bool {
    let mut numbers = version.split('.').map(|part| {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    });
    match (numbers.next(), numbers.next(), numbers.next()) {
        (Some(Some(major)), Some(Some(minor)), Some(Some(micro))) => {
            (major, minor, micro) < REALTIME_BY_DEFAULT_SINCE
        }
        // A version that does not look like the ones known today is more
        // likely to be new than old.
        _ => false,
    }
}

/// Puts [`REALTIME_OVERRIDE`] where PipeWire can read it and returns the
/// directory, or nothing if there is no suitable place.
fn write_realtime_override(runtime_dir: Option<std::ffi::OsString>) -> Option<PathBuf> {
    // The runtime directory belongs to the user alone. Anywhere else,
    // somebody else could plant the file.
    let runtime_dir = PathBuf::from(runtime_dir?);
    if !runtime_dir.is_absolute() {
        return None;
    }
    let directory = runtime_dir.join(ID);
    // For the user alone, like what it stands in: the service keeps its
    // socket here too.
    let mut private = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
    private.recursive(true).create(&directory).ok()?;
    std::fs::write(directory.join(REALTIME_OVERRIDE_NAME), REALTIME_OVERRIDE).ok()?;
    Some(directory)
}

/// A context whose audio thread runs with realtime priority where the
/// system grants it. Without that the thread competes with everything else
/// on the machine, and the sound drops out when the machine is busy.
fn realtime_context(
    mainloop: &pw::main_loop::MainLoopRc,
) -> Result<pw::context::ContextRc, pw::Error> {
    if needs_realtime_module(&library_version())
        && let Some(directory) = write_realtime_override(std::env::var_os("XDG_RUNTIME_DIR"))
        && let Some(directory) = directory.to_str()
    {
        // By name: the constants for these keys would raise the PipeWire
        // version needed to build. A library too old to know them ignores
        // them.
        let properties = properties! {
            "config.override.prefix" => directory,
            "config.override.name" => REALTIME_OVERRIDE_NAME,
        };
        // Should PipeWire not accept the addition: sound without the
        // priority is better than no sound.
        if let Ok(context) = pw::context::ContextRc::new(mainloop, Some(properties)) {
            return Ok(context);
        }
    }
    pw::context::ContextRc::new(mainloop, None)
}

fn run(
    config: &StreamConfig,
    callback: Box<dyn AudioCallback>,
    stop: pw::channel::Receiver<Stop>,
    ready: &mpsc::Sender<Result<(), Error>>,
    state: &Arc<Mutex<StreamState>>,
) -> Result<(), Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = realtime_context(&mainloop)?;
    let core = context.connect_rc(None)?;

    let _stop = stop.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        move |Stop| mainloop.quit()
    });

    // Losing the connection to PipeWire ends the stream.
    let _core_listener = core
        .add_listener_local()
        .error({
            let mainloop = mainloop.clone();
            let state = state.clone();
            move |id, _seq, _res, message| {
                if id == pw::core::PW_ID_CORE {
                    set_state(&state, StreamState::Failed(in_its_words(message)));
                    mainloop.quit();
                }
            }
        })
        .register();

    let (to_source, from_capture) = rtrb::RingBuffer::new(HANDOVER_CAPACITY);
    let source_reading = Arc::new(AtomicBool::new(false));
    // The group makes the graph run both streams from the same clock; the
    // link group keeps the session manager from wiring the virtual
    // microphone into its own capture stream.
    let group = format!("{VIRTUAL_MIC_ID}-{}", std::process::id());
    let latency = format!("{BLOCK_FRAMES}/{}", config.sample_rate);
    let format = mono_format(config.sample_rate)?;

    let mut capture_properties = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Communication",
        *pw::keys::NODE_NAME => format!("{VIRTUAL_MIC_ID}_capture"),
        *pw::keys::NODE_DESCRIPTION => config.names.capture.clone(),
        *pw::keys::NODE_GROUP => group.clone(),
        *pw::keys::NODE_LINK_GROUP => group.clone(),
        *pw::keys::NODE_LATENCY => latency.clone(),
    };
    if let Some(input) = &config.input {
        capture_properties.insert("target.object", input.clone());
    }
    let capture = StreamBox::new(&core, &format!("{ID}-capture"), capture_properties)?;
    let _capture_listener = capture
        .add_local_listener_with_user_data(Capture {
            callback,
            to_source,
            source_reading: source_reading.clone(),
            input: vec![0.0; MAX_BLOCK],
            output: vec![0.0; MAX_BLOCK],
        })
        .state_changed({
            let state = state.clone();
            move |_, _, _, new| {
                set_state(
                    &state,
                    match new {
                        pw::stream::StreamState::Streaming => StreamState::Running,
                        pw::stream::StreamState::Error(message) => {
                            StreamState::Failed(in_its_words(message))
                        }
                        _ => StreamState::Connecting,
                    },
                );
            }
        })
        .process(capture_process)
        .register()?;
    capture.connect(
        spa::utils::Direction::Input,
        None,
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
        &mut [pod(&format)?],
    )?;

    let source_properties = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CLASS => "Audio/Source",
        *pw::keys::NODE_NAME => VIRTUAL_MIC_ID,
        *pw::keys::NODE_DESCRIPTION => config.names.microphone.clone(),
        *pw::keys::NODE_GROUP => group.clone(),
        *pw::keys::NODE_LINK_GROUP => group,
        *pw::keys::NODE_LATENCY => latency,
    };
    let source = StreamBox::new(&core, &format!("{ID}-source"), source_properties)?;
    let _source_listener = source
        .add_local_listener_with_user_data(Source { from_capture })
        .state_changed(move |_, _, _, new| {
            source_reading.store(
                matches!(new, pw::stream::StreamState::Streaming),
                Ordering::Relaxed,
            );
        })
        .process(source_process)
        .register()?;
    source.connect(
        spa::utils::Direction::Output,
        None,
        StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
        &mut [pod(&format)?],
    )?;

    let _ = ready.send(Ok(()));
    mainloop.run();
    Ok(())
}

fn pod(bytes: &[u8]) -> Result<&spa::pod::Pod, Error> {
    spa::pod::Pod::from_bytes(bytes).ok_or(Error::Format)
}

/// What the registry knows about an audio source node.
struct SourceNode {
    name: String,
    description: String,
    /// Process that created the node, if PipeWire told.
    process: Option<u32>,
}

/// Asks PipeWire for all audio sources, hardware and virtual.
fn sources() -> Result<Vec<SourceNode>, Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry()?;

    // Nodes name the client that owns them, clients name their process.
    let nodes = Rc::new(RefCell::new(Vec::new()));
    let processes = Rc::new(RefCell::new(HashMap::new()));
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let nodes = nodes.clone();
            let processes = processes.clone();
            move |global| {
                let Some(properties) = global.props else {
                    return;
                };
                let number = |key: &str| properties.get(key).and_then(|v| v.parse::<u32>().ok());
                match global.type_ {
                    pw::types::ObjectType::Client => {
                        if let Some(process) = number("pipewire.sec.pid") {
                            processes.borrow_mut().insert(global.id, process);
                        }
                    }
                    pw::types::ObjectType::Node => {
                        let class = properties.get("media.class").unwrap_or_default();
                        if class != "Audio/Source" && class != "Audio/Source/Virtual" {
                            return;
                        }
                        let Some(name) = properties.get("node.name") else {
                            return;
                        };
                        let description = properties
                            .get("node.description")
                            .or_else(|| properties.get("node.nick"))
                            .unwrap_or(name);
                        nodes.borrow_mut().push((
                            name.to_owned(),
                            description.to_owned(),
                            number("client.id"),
                        ));
                    }
                    _ => {}
                }
            }
        })
        .register();

    // The server answers the sync after it has announced everything it has.
    let pending = core.sync(0)?;
    let complete = Rc::new(std::cell::Cell::new(false));
    let _core_listener = core
        .add_listener_local()
        .done({
            let mainloop = mainloop.clone();
            let complete = complete.clone();
            move |id, seq| {
                if id == pw::core::PW_ID_CORE && seq == pending {
                    complete.set(true);
                    mainloop.quit();
                }
            }
        })
        .register();
    let timeout = mainloop.loop_().add_timer({
        let mainloop = mainloop.clone();
        move |_| mainloop.quit()
    });
    timeout
        .update_timer(Some(LIST_TIMEOUT), None)
        .into_result()
        .map_err(in_its_words)?;

    mainloop.run();
    if !complete.get() {
        return Err(Error::NoAnswer);
    }

    let processes = processes.take();
    Ok(nodes
        .take()
        .into_iter()
        .map(|(name, description, client)| SourceNode {
            name,
            description,
            process: client.and_then(|client| processes.get(&client).copied()),
        })
        .collect())
}

pub fn inputs() -> Result<Vec<InputDevice>, Error> {
    let mut inputs: Vec<InputDevice> = sources()?
        .into_iter()
        // The virtual microphone is not something to capture from.
        .filter(|node| node.name != VIRTUAL_MIC_ID)
        .map(|node| InputDevice {
            id: node.name,
            name: node.description,
        })
        .collect();
    inputs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_libraries_get_the_realtime_module_from_us() {
        for old in ["0.3.49", "0.3.65", "1.0.5", "1.2.7", "1.3.80"] {
            assert!(needs_realtime_module(old), "{old}");
        }
        for new in ["1.3.81", "1.4.0", "1.4.9", "1.6.0", "2.0.0"] {
            assert!(!needs_realtime_module(new), "{new}");
        }
        // Whatever a distribution appends does not matter.
        assert!(needs_realtime_module("1.0.5-1ubuntu3"));
        assert!(!needs_realtime_module("1.6.0+git"));
        // Not a version at all: leave the defaults alone.
        for odd in ["", "unknown", "1.4", "x.y.z"] {
            assert!(!needs_realtime_module(odd), "{odd:?}");
        }
    }

    #[test]
    fn a_failure_stays_when_the_stream_changes_state_afterwards() {
        let state = Mutex::new(StreamState::Connecting);
        set_state(&state, StreamState::Running);
        assert_eq!(*state.lock().unwrap(), StreamState::Running);
        set_state(&state, StreamState::Failed(Error::NoAnswer));
        // What a stream goes through while it is taken down.
        set_state(&state, StreamState::Connecting);
        set_state(&state, StreamState::Failed(Error::ThreadEnded));
        assert_eq!(*state.lock().unwrap(), StreamState::Failed(Error::NoAnswer));
    }

    #[test]
    fn the_library_reports_a_version() {
        let version = library_version();
        assert!(
            version.split('.').count() >= 3 && version.starts_with(|c: char| c.is_ascii_digit()),
            "{version:?}"
        );
    }

    #[test]
    fn the_override_goes_into_the_runtime_directory_only() {
        let runtime = std::env::temp_dir().join(format!("{ID}-rt-{}", std::process::id()));
        std::fs::create_dir_all(&runtime).unwrap();
        let directory = write_realtime_override(Some(runtime.clone().into())).unwrap();
        assert_eq!(directory, runtime.join(ID));
        let written = std::fs::read_to_string(directory.join(REALTIME_OVERRIDE_NAME)).unwrap();
        assert_eq!(written, REALTIME_OVERRIDE);
        // Nobody else gets into the directory.
        let mode = std::os::unix::fs::MetadataExt::mode(&directory.metadata().unwrap());
        assert_eq!(mode & 0o777, 0o700);
        // Writing again (the next start) is fine.
        assert!(write_realtime_override(Some(runtime.clone().into())).is_some());
        std::fs::remove_dir_all(&runtime).unwrap();

        // No runtime directory, or one that is not a full path: no file.
        assert_eq!(write_realtime_override(None), None);
        assert_eq!(write_realtime_override(Some("".into())), None);
        assert_eq!(write_realtime_override(Some("relative/dir".into())), None);
    }
}
