//! The real machine: everything the setup does that is not a decision.
//! This module exists on Windows only and is, unlike the rest of the
//! crate, not covered by the tests that run everywhere.

mod elevation;
mod endpoints;
mod registry;
mod services;
mod streams;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use deinklang_service::attach::{Outcome, Reach, Stage};
use deinklang_windows::block::Trouble;
use deinklang_windows::identity::{BLOCK_FILE, DIRECTORY, is_block_name, is_library_name};
use deinklang_windows::{Block, Control, Mode, mapping};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::Security::{SE_BACKUP_NAME, SE_RESTORE_NAME};
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, HSTRING};

use self::registry::WindowsRegistry;
use self::services::ServiceManager;
use crate::args::{self, Command, Invocation};
use crate::endpoint::Endpoint;
use crate::install::{self, Request, System};
use crate::journal::{self, Journal};
use crate::library::{self, Library};
use crate::registry::{Registry, Value};
use crate::report::{self, BlockReport, Snapshot};
use crate::selftest::{self, Judgement, ModeResult, StreamFault};
use crate::services::AudioServices;
use crate::shared_block::{self, Installation};
use crate::{chain_settings, exit_code, lock, names, retry, text};

/// See `crate::console_width`. One less than there is room for: after a
/// line that is full Windows' older console begins the next one by itself,
/// and the end of the line would leave an empty one.
pub fn console_width() -> Option<usize> {
    let mut information = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: takes a number and a place for the answer. An output that is
    // no console is refused, which leaves lines as they are.
    unsafe {
        let console = GetStdHandle(STD_OUTPUT_HANDLE).ok()?;
        GetConsoleScreenBufferInfo(console, &mut information).ok()?;
    }
    let window = information.srWindow;
    usize::try_from(i32::from(window.Right) - i32::from(window.Left))
        .ok()
        .filter(|width| *width > 0)
}

/// Puts a file in the place of another. The caller flushes it afterwards
/// (see `settle` in `crate::journal`).
pub fn rename_through(from: &Path, to: &Path) -> io::Result<()> {
    // SAFETY: both paths are valid for the duration of the call. Within
    // one directory this is a rename. With the second flag it is to return
    // when that is on the disk (Learn, "MoveFileExW"), but the last one
    // before a power failure was seen to be lost all the same.
    unsafe {
        MoveFileExW(
            &HSTRING::from(from),
            &HSTRING::from(to),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }?;
    Ok(())
}

/// See `crate::load_from_windows_only`.
pub fn load_from_windows_only() -> io::Result<()> {
    // SAFETY: takes a flag and changes how later calls look for libraries.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
    Ok(())
}

/// Where Windows keeps one of its folders, such as `%ProgramData%`. Asked
/// of Windows and not of the environment: whoever starts the program can
/// put anything into that, and these paths decide which backup a program
/// with administrator rights follows and which library it registers.
/// (Both folders are fixed ones that no user's settings move; Learn,
/// "KNOWNFOLDERID".)
fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    // SAFETY: a valid identifier. The path is a wide string that Windows
    // allocated; it is copied and then freed the way the function's
    // documentation asks for.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let copy = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.as_ptr().cast_const().cast()));
        Ok(copy)
    }
}

/// Where the setup keeps its files.
struct Paths {
    /// `%ProgramData%\Deinklang`.
    directory: PathBuf,
    backup: PathBuf,
    log: PathBuf,
    /// Held while a setup changes the machine ([`lock`]).
    lock: PathBuf,
}

impl Paths {
    fn new() -> io::Result<Self> {
        let directory = known_folder(&FOLDERID_ProgramData)?.join(DIRECTORY);
        Ok(Self {
            backup: directory.join("backup.toml"),
            log: directory.join("setup.log"),
            lock: directory.join("setup.lock"),
            directory,
        })
    }

    /// The shared block in the file of this name. The processing object in
    /// the audio engine finds it by that process's environment
    /// (`mapping::block_path`).
    fn block(&self, file: &str) -> PathBuf {
        self.directory.join(file)
    }

    /// The one the installed effect works with, which may be that of
    /// another version; without an installation the one of this.
    fn installed_block(&self, backup: &io::Result<Option<Journal>>) -> PathBuf {
        let there = backup.as_ref().ok().and_then(Option::as_ref);
        self.block(there.map_or(BLOCK_FILE, |journal| journal.backup.block_file()))
    }

    /// Makes sure that the directory and what the setup keeps in it are
    /// the setup's own (`deinklang_windows::trust`), before a program with
    /// administrator rights writes there or follows what it finds.
    fn secure(&self) -> Result<(), String> {
        let secured = mapping::secure_directory(&self.directory).and_then(|()| {
            [&self.log, &self.lock]
                .into_iter()
                .chain(&journal::files(&self.backup))
                .chain(&library::files(&self.directory, is_block_name)?)
                .try_for_each(|file| mapping::verify_file(file))
        });
        secured.map_err(|error| {
            format!(
                "{} cannot be used: {error}. Nothing was changed. If something is there that \
                 the setup did not put there, have a look at what it is, remove it, and run \
                 this again.",
                self.directory.display()
            )
        })
    }
}

/// Where the library goes: `%ProgramFiles%\Deinklang`, which every account
/// may read and only administrators may write.
fn library_directory() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?.join(DIRECTORY))
}

/// The library to install: the one the user names, or else the one inside
/// this program.
fn library_at_hand(named: Option<&Path>) -> Result<Library, String> {
    match named {
        Some(path) => Library::read(path)
            .map_err(|error| format!("{} cannot be read: {error}.", path.display())),
        None => Library::embedded().ok_or_else(|| text::NO_LIBRARY.to_owned()),
    }
}

/// The machine as [`install`] sees it.
struct Machine<'a> {
    out: &'a mut dyn Write,
    /// `setup.log`, if it can be written.
    log: Option<File>,
    registry: WindowsRegistry,
    services: AudioServices,
    paths: Paths,
    /// What there is to install, or why there is nothing.
    library: Result<Library, String>,
}

impl<'a> Machine<'a> {
    fn new(out: &'a mut dyn Write, paths: Paths, library: Result<Library, String>) -> Self {
        let log = File::options().create(true).append(true).open(&paths.log);
        let path = paths.log.display().to_string();
        let mut machine = Self::without_log(out, paths, library);
        match log {
            Ok(file) => machine.log = Some(file),
            Err(error) => machine.say(&format!("No log is written: {path}: {error}")),
        }
        machine
    }

    fn without_log(out: &'a mut dyn Write, paths: Paths, library: Result<Library, String>) -> Self {
        Self {
            out,
            log: None,
            registry: WindowsRegistry::machine(),
            services: AudioServices::default(),
            paths,
            library,
        }
    }

    /// Writes a line to the log alone.
    fn record(&mut self, line: &str) {
        let Some(log) = &mut self.log else {
            return;
        };
        // SAFETY: takes no arguments and cannot fail.
        let now = unsafe { GetLocalTime() };
        // A log that cannot be written must not stop the work it records.
        let _ = writeln!(
            log,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}  {line}",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
        );
    }

    /// Records a step that changes the machine, and how it ended.
    fn step(&mut self, what: &str, result: io::Result<()>) -> io::Result<()> {
        match &result {
            Ok(()) => self.record(what),
            Err(error) => self.record(&format!("{what}: FAILED: {error}")),
        }
        result
    }
}

impl Registry for Machine<'_> {
    fn key_exists(&self, key: &str) -> io::Result<bool> {
        self.registry.key_exists(key)
    }

    fn subkeys(&self, key: &str) -> io::Result<Vec<String>> {
        self.registry.subkeys(key)
    }

    fn values(&self, key: &str) -> io::Result<Vec<(String, Value)>> {
        self.registry.values(key)
    }

    fn get(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
        self.registry.get(key, name)
    }

    fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        let result = self.registry.set(key, name, value);
        self.step(&format!("registry: set HKLM\\{key} \"{name}\""), result)
    }

    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
        let result = self.registry.delete_value(key, name);
        self.step(&format!("registry: delete HKLM\\{key} \"{name}\""), result)
    }

    fn create_key(&mut self, key: &str) -> io::Result<()> {
        let result = self.registry.create_key(key);
        self.step(&format!("registry: create key HKLM\\{key}"), result)
    }

    fn delete_key(&mut self, key: &str) -> io::Result<()> {
        let result = self.registry.delete_key(key);
        self.step(&format!("registry: delete key HKLM\\{key}"), result)
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = self.registry.flush();
        self.step("registry: waited until it is on the disk", result)
    }
}

impl System for Machine<'_> {
    fn stop_audio(&mut self) -> io::Result<()> {
        let stopped = if services::closing() {
            // The window is being closed and the audio services were
            // started for good: see `services::guard_console`.
            Err(io::Error::other("the program is being closed"))
        } else {
            ServiceManager::connect().and_then(|mut manager| self.services.stop(&mut manager))
        };
        let what = match &stopped {
            Ok(names) if names.is_empty() => "services: nothing to stop".to_owned(),
            Ok(names) => format!("services: stopped {}", names.join(", ")),
            Err(_) => "services: stop".to_owned(),
        };
        self.step(&what, stopped.map(|_| ()))
    }

    fn start_audio(&mut self) -> io::Result<()> {
        let started =
            ServiceManager::connect().and_then(|mut manager| self.services.start(&mut manager));
        let left = match started {
            Ok(left) => left,
            Err(error) => return self.step("services: start the audio services", Err(error)),
        };
        self.record("services: started the audio services");
        for service in left {
            self.say(&format!(
                "A service that had to stop with the audio services did not start again \
                 ({service}). The audio services run; a restart of the computer starts the \
                 rest."
            ));
        }
        Ok(())
    }

    fn endpoints(&mut self) -> io::Result<Vec<Endpoint>> {
        endpoints::capture()
    }

    fn wait_for_microphone(&mut self, endpoint: &str) -> Result<(), String> {
        streams::wait_until_active(&HSTRING::from(endpoint))
    }

    fn try_microphone(&mut self, endpoint: &str) -> Result<(), StreamFault> {
        self.record("trying the microphone");
        streams::deliver(endpoint)
    }

    fn library(&self) -> Result<u64, String> {
        self.library
            .as_ref()
            .map(|library| library.build)
            .map_err(Clone::clone)
    }

    fn install_library(&mut self) -> io::Result<String> {
        let stored = match &self.library {
            Ok(library) => library_directory().and_then(|directory| library.store(&directory)),
            Err(reason) => Err(io::Error::other(reason.clone())),
        };
        let what = match &stored {
            Ok(path) => format!("files: stored the library as {}", path.display()),
            Err(_) => "files: store the library".to_owned(),
        };
        self.step(&what, stored.as_ref().map(|_| ()).map_err(clone_error))?;
        stored.map(|path| path.display().to_string())
    }

    fn has_library(&self, path: &str) -> io::Result<bool> {
        let files = library::files(&library_directory()?, is_library_name)?;
        Ok(files.iter().any(|file| file == Path::new(path)))
    }

    fn remove_libraries(&mut self, keep: Option<&str>) -> io::Result<()> {
        let removed =
            library_directory().and_then(|directory| library::remove_all(&directory, keep));
        let what = match keep {
            Some(path) => format!("files: removed the libraries but {path}"),
            None => "files: removed the libraries".to_owned(),
        };
        self.step(&what, removed)
    }

    fn read_block(&self, file: &str) -> Option<Control> {
        let bytes = std::fs::read(self.paths.block(file)).ok()?;
        Block::stored_control(&bytes).ok()
    }

    fn read_mode(&self, file: &str) -> Option<Mode> {
        let bytes = std::fs::read(self.paths.block(file)).ok()?;
        Block::stored_mode(&bytes)
    }

    fn prepare_block(&mut self, control: &Control) -> io::Result<()> {
        let path = self.paths.block(BLOCK_FILE);
        let prepared = (|| {
            let block = mapping::open_or_create(&path, control)?;
            block.write_control(control);
            // Before the installation counts as done: Windows would leave
            // it in memory for minutes, and a power failure in them would
            // leave a file of zeros.
            mapping::save(&path, &block)
        })();
        let what = format!(
            "files: shared block {} in {} mode",
            path.display(),
            control.mode.name()
        );
        self.step(&what, prepared)
    }

    fn remove_blocks(&mut self, keep: Option<&str>) -> io::Result<()> {
        let removed = library::remove_files(&self.paths.directory, is_block_name, keep);
        let what = match keep {
            Some(file) => format!("files: removed the shared blocks but {file}"),
            None => "files: removed the shared blocks".to_owned(),
        };
        self.step(&what, removed)
    }

    fn self_test(&mut self, endpoint: &str, block: &str) -> io::Result<Vec<ModeResult>> {
        self.record("self-test");
        // What is wrong with the block now is wrong with this attempt, and
        // goes with it.
        self_test(endpoint, &self.paths.block(block), io::Error::to_string)
    }

    fn stage(&mut self, stage: Stage) {
        self.record(&format!("stage: {stage:?}"));
    }

    fn keep_log(&mut self) {
        if let Some(log) = &self.log {
            // As for writing it: nothing depends on it.
            let _ = log.sync_all();
        }
    }

    fn say(&mut self, line: &str) {
        // Nothing to do about a console that is gone.
        let _ = writeln!(self.out, "{line}");
        let _ = self.out.flush();
        self.record(line);
    }
}

/// An error to report twice: `io::Error` cannot be cloned.
fn clone_error(error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), error.to_string())
}

/// `why` says what it means that the block cannot be used.
fn self_test(
    endpoint: &str,
    block: &Path,
    why: impl Fn(&io::Error) -> String,
) -> io::Result<Vec<ModeResult>> {
    let block = mapping::open(block)
        .map_err(|error| io::Error::other(format!("the shared block: {}", why(&error))))?;
    Ok(streams::test(endpoint, block))
}

impl Drop for Machine<'_> {
    /// Nothing the setup does is meant to panic. If something does all the
    /// same while the audio services are stopped, they come back before the
    /// program goes; the backup has the rest.
    ///
    /// Then the log is put on the disk: whoever tries the setup is asked to
    /// send it, and after a power failure right behind the last line it was
    /// empty.
    fn drop(&mut self) {
        if std::thread::panicking() && self.services.down() {
            let _ = self.start_audio();
        }
        self.keep_log();
    }
}

fn print(out: &mut dyn Write, lines: impl IntoIterator<Item = String>) {
    for line in lines {
        // Nothing to do about a console that is gone.
        let _ = writeln!(out, "{line}");
    }
}

/// What a command that only looks came to: whether it did what it was
/// asked, or why it could not begin.
type Looked = Result<bool, String>;

fn explained<T>(what: &str, result: io::Result<T>) -> Result<T, String> {
    result.map_err(|error| format!("{what}: {error}"))
}

fn list(out: &mut dyn Write) -> Looked {
    explained("COM", endpoints::initialize_com())?;
    let endpoints = explained("Listing the microphones", endpoints::capture())?;
    let lines = report::list(&WindowsRegistry::machine(), &endpoints);
    print(out, explained("Reading the registry", lines)?);
    Ok(true)
}

fn status(out: &mut dyn Write) -> Looked {
    let paths = explained("Paths", Paths::new())?;
    let journal = Journal::load(&paths.backup);
    let installation = Installation::of(&journal);
    let block = mapping::open(&paths.installed_block(&journal))
        .map(|block| {
            let earlier = block.status();
            std::thread::sleep(Duration::from_millis(300));
            BlockReport {
                control: block.read_control().map(|(_, control)| control),
                earlier,
                now: block.status(),
                levels: block.peek_levels(),
            }
        })
        .map_err(|error| shared_block::explained(&error, installation));
    let registry = WindowsRegistry::machine();
    let registered = explained(
        "Reading the registry",
        registry.get(&names::server_key(), ""),
    )?
    .and_then(|value| value.as_string());
    let snapshot = Snapshot {
        backup: match &journal {
            Ok(journal) => Ok(journal.as_ref()),
            Err(error) => Err(text::reason(error)),
        },
        carried: library::BUILD,
        library_present: registered.is_some_and(|library| Path::new(&library).is_file()),
        block,
    };
    let lines = report::status(&registry, &snapshot);
    print(out, explained("Reading the registry", lines)?);
    Ok(true)
}

fn set_mode(out: &mut dyn Write, mode: Mode, config: Option<&Path>) -> Looked {
    let paths = explained("Paths", Paths::new())?;
    let backup = Journal::load(&paths.backup);
    let path = paths.installed_block(&backup);
    let (block, made_anew) = match mapping::open(&path) {
        Ok(block) => (block, false),
        Err(error) => {
            let installation = Installation::of(&backup);
            let why = |error: &io::Error| {
                format!(
                    "Shared block: {}",
                    shared_block::explained(error, installation)
                )
            };
            if !shared_block::can_be_made_anew(Trouble::of(&error), installation) {
                return Err(why(&error));
            }
            let control = Control {
                mode,
                settings: chain_settings(config)?,
            };
            let block = mapping::mend(&path, &control).map_err(|error| why(&error))?;
            (block, true)
        }
    };
    let settings = match (config, block.read_control()) {
        // Without a file the chain keeps the settings it has.
        (None, Some((_, control))) => control.settings,
        _ => chain_settings(config)?,
    };
    block.write_control(&Control { mode, settings });
    if let Err(error) = mapping::save(&path, &block) {
        print(out, [shared_block::not_on_the_disk(&error)]);
    }
    if made_anew {
        print(out, [shared_block::MADE_ANEW.to_owned()]);
        if config.is_none() {
            print(out, [shared_block::WITH_DEFAULTS.to_owned()]);
        }
    }
    print(out, [text::after_install(mode).to_owned()]);
    Ok(true)
}

fn run_self_test(out: &mut dyn Write) -> Looked {
    let paths = explained("Paths", Paths::new())?;
    let backup = Journal::load(&paths.backup);
    let installation = Installation::of(&backup);
    let block = paths.installed_block(&backup);
    let journal = backup
        .map_err(|error| format!("The backup cannot be read: {}", text::reason(&error)))?
        .ok_or("The effect is not installed (there is no backup).")?;
    explained("COM", endpoints::initialize_com())?;
    let results = explained(
        "The self-test",
        self_test(&journal.backup.endpoint, &block, |error| {
            shared_block::explained(error, installation)
        }),
    )?;
    print(out, selftest::table(&results));
    let guid = journal.backup.endpoint_guid();
    let notes = report::after_self_test(&WindowsRegistry::machine(), guid, &results);
    print(
        out,
        explained("Reading the registry", notes)?
            .into_iter()
            .map(str::to_owned),
    );
    // Not if it runs but keeps recordings from opening.
    Ok(selftest::judge(&results) == Judgement::Loaded)
}

/// Switches on the two privileges that let the registry work get past
/// access lists (see [`registry`]).
fn enable_privileges(machine: &mut Machine) {
    for (privilege, name) in [(SE_BACKUP_NAME, "backup"), (SE_RESTORE_NAME, "restore")] {
        if let Err(error) = elevation::enable_privilege(privilege) {
            machine.say(&format!(
                "The {name} privilege cannot be switched on ({error}): registry keys that \
                 only the system may write will be refused."
            ));
        }
    }
}

/// Says why something did not begin, and returns what that is.
fn refuse(out: &mut dyn Write, outcome: Outcome, reason: String) -> Outcome {
    print(out, [reason]);
    outcome
}

/// Makes sure of the setup's directory and that no other setup is at work.
/// Until the file that is returned is closed, none can begin.
fn enter(paths: &Paths) -> Result<File, (Outcome, String)> {
    // Before anything is created, and before anything that is there
    // already is read or written.
    explained(
        "Making the administrators the owner of what the setup creates",
        mapping::own_as_administrators(),
    )
    .map_err(|reason| (Outcome::Failed, reason))?;
    paths
        .secure()
        .map_err(|reason| (Outcome::PlaceRefused, reason))?;
    mapping::open_private(&paths.lock)
        .and_then(|file| lock::take(file, lock::TRIES, retry::pause(lock::PAUSE)))
        .map_err(|error| {
            let path = paths.lock.display();
            (
                Outcome::Failed,
                format!("{path} cannot be locked: {error}. Nothing was changed."),
            )
        })?
        .ok_or_else(|| (Outcome::AlreadyWorking, text::ALREADY_WORKING.to_owned()))
}

/// Installs or removes the effect.
fn change(command: &Command, out: &mut dyn Write) -> Outcome {
    let paths = match Paths::new() {
        Ok(paths) => paths,
        Err(error) => return refuse(out, Outcome::Failed, format!("Paths: {error}")),
    };
    // Held until the work is done.
    let _lock = match enter(&paths) {
        Ok(lock) => lock,
        Err((outcome, reason)) => return refuse(out, outcome, reason),
    };
    let backup = paths.backup.clone();
    let Command::Install {
        endpoint,
        allow_unsigned,
        mode,
        slot,
        verify,
        replace,
        downgrade,
        library,
    } = command
    else {
        let mut machine = Machine::new(out, paths, Err(String::new()));
        machine.record("uninstall");
        enable_privileges(&mut machine);
        return install::uninstall(&mut machine, &backup);
    };
    if let Err(error) = endpoints::initialize_com() {
        return refuse(out, Outcome::Failed, format!("COM: {error}"));
    }
    let mut machine = Machine::new(out, paths, library_at_hand(library.as_deref()));
    machine.record(&match endpoint {
        Some(endpoint) => format!("install on {endpoint}"),
        None => "install where it is".to_owned(),
    });
    enable_privileges(&mut machine);
    let request = Request {
        microphone: endpoint.as_deref(),
        allow_unsigned: *allow_unsigned,
        mode: *mode,
        slot: *slot,
        verify: *verify,
        replace: *replace,
        downgrade: *downgrade,
    };
    install::install(&mut machine, &backup, &request)
}

/// Starts the audio services. Not while another setup is at work, which has
/// stopped them for a reason; but a directory that is not in order is no
/// reason to leave the machine without sound.
fn start_sound(out: &mut dyn Write) -> Outcome {
    let paths = match Paths::new() {
        Ok(paths) => paths,
        Err(error) => return refuse(out, Outcome::Failed, format!("Paths: {error}")),
    };
    let nothing = Err(String::new());
    match enter(&paths) {
        Ok(_lock) => {
            let mut machine = Machine::new(out, paths, nothing);
            machine.record("start-audio");
            install::start_sound(&mut machine)
        }
        Err((Outcome::AlreadyWorking, reason)) => refuse(out, Outcome::AlreadyWorking, reason),
        Err(_) => install::start_sound(&mut Machine::without_log(out, paths, nothing)),
    }
}

/// Starts the program anew with administrator rights and passes on what
/// it came to.
fn elevate(command: &Command, out: &mut dyn Write) -> Outcome {
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => {
            return refuse(
                out,
                Outcome::Failed,
                format!("This program's path: {error}"),
            );
        }
    };
    let arguments = args::for_elevated_self(std::env::args().skip(1));
    print(
        out,
        [
            "This needs administrator rights; Windows asks for them now. The work goes on in \
          a window of its own."
                .to_owned(),
        ],
    );
    let backup = || Paths::new().and_then(|paths| Journal::load(&paths.backup));
    let before = backup();
    match elevation::run_elevated(&program, &args::command_line(&arguments)) {
        Ok(code) => {
            // Only passed on as a code, which does not say what is reached.
            let outcome = exit_code::outcome(code, Reach::NotEvery);
            let now = backup();
            let unfinished = Installation::of(&now) == Installation::Unfinished;
            let none_left =
                matches!(command, Command::Install { .. }) && journal::none_left(&before, &now);
            let older_kept = matches!(&now, Ok(Some(journal)) if journal.backup.keeps_older());
            let lines = text::in_the_first_terminal(outcome, unfinished, older_kept, none_left);
            print(out, lines);
            outcome
        }
        Err(error) if error.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) => refuse(
            out,
            Outcome::Declined,
            "Administrator rights were not granted. Nothing was changed.".to_owned(),
        ),
        Err(error) => refuse(
            out,
            Outcome::Failed,
            format!("Asking for administrator rights failed: {error}"),
        ),
    }
}

/// Carries out a command that needs administrator rights, or has it carried
/// out.
fn with_rights(invocation: &Invocation, out: &mut dyn Write) -> Outcome {
    if elevation::is_elevated() {
        match &invocation.command {
            Command::StartAudio => start_sound(out),
            command => change(command, out),
        }
    } else if invocation.relaunched {
        refuse(
            out,
            Outcome::Declined,
            "Windows did not grant administrator rights. Nothing was changed.".to_owned(),
        )
    } else {
        elevate(&invocation.command, out)
    }
}

/// Carries out a command and returns the exit code.
pub fn run(invocation: &Invocation, out: &mut dyn Write) -> u8 {
    let looked = match &invocation.command {
        Command::Help => Ok(true),
        Command::List => list(out),
        Command::Status => status(out),
        Command::SelfTest => run_self_test(out),
        Command::Mode { mode, config } => set_mode(out, *mode, config.as_deref()),
        Command::Install { .. } | Command::Uninstall | Command::StartAudio => {
            // Not in the program that only waits for the one with the
            // rights: there is nothing to protect in that one.
            if (invocation.relaunched || elevation::is_elevated())
                && let Err(error) = services::guard_console()
            {
                print(
                    out,
                    [format!(
                        "Closing this window cannot be noticed ({error}): leave it open until \
                         the setup says what came of it, and close it with Enter."
                    )],
                );
            }
            let code = exit_code::exit_code(with_rights(invocation, out));
            services::done(code);
            if invocation.relaunched {
                // The window closes with the program.
                print(out, [text::PRESS_ENTER.to_owned()]);
                let _ = out.flush();
                let _ = io::stdin().read_line(&mut String::new());
            }
            return code;
        }
    };
    match looked {
        Ok(true) => exit_code::DONE,
        Ok(false) => exit_code::FAILED,
        Err(reason) => {
            print(out, [reason]);
            exit_code::FAILED
        }
    }
}
