//! The real machine: everything the setup does that is not a decision.
//! This module exists on Windows only and is, unlike the rest of the
//! crate, not covered by the tests that run everywhere.
//!
//! The program uses parts of it as well, to look at what the setup has done:
//! the microphones, the registry, the streams, and the setup's [`directory`].
//! What has the setup work for it is [`crate::Setup`].

mod elevation;
pub mod endpoints;
mod foreground;
pub(crate) mod helper;
pub mod registry;
mod services;
mod session;
pub mod streams;

use std::ffi::OsString;
use std::fmt::Display;
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use deinklang_service::attach::{Outcome, Reach, Stage};
use deinklang_windows::block::BYTES;
use deinklang_windows::identity::{BLOCK_FILE, DIRECTORY, is_block_name, is_library_name};
use deinklang_windows::{Block, Control, Mode, mapping, older};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_CANCELLED};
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
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, HSTRING};

use self::elevation::Shown;
use self::endpoints::{Com, initialize_com};
use self::registry::WindowsRegistry;
use self::services::ServiceManager;
use crate::args::{self, Command, Invocation};
use crate::ending::UntilTheEnd;
use crate::endpoint::Endpoint;
use crate::install::{self, Request, System};
use crate::journal::Journal;
use crate::library::{self, Library};
use crate::log::Log;
use crate::paths::{Paths, Unseen};
use crate::place::Place;
use crate::progress::{self, Progress};
use crate::registry::{Registry, Value};
use crate::report::{self, BlockReport, Snapshot};
use crate::selftest::{self, Judgement, ModeResult, StreamFault, StreamMode};
use crate::services::{AudioServices, Sound};
use crate::shared_block::{self, Installation, NotPrepared};
use crate::{exit_code, lock, mode, names, retry, text};

/// See `crate::console_width`. One less than there is room for: after a
/// line that is full Windows' older console begins the next one by itself,
/// and the end of the line would leave an empty one.
pub(crate) fn console_width() -> Option<usize> {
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
pub(crate) fn rename_through(from: &Path, to: &Path) -> io::Result<()> {
    // The tests of this crate do without the second flag, as they do without
    // the flushes (`write_through` in `crate::journal`). tests/backup.rs has
    // the crate as the program does, and passes it.
    let flags = if cfg!(test) {
        MOVEFILE_REPLACE_EXISTING
    } else {
        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
    };
    // SAFETY: both paths are valid for the duration of the call. Within
    // one directory this is a rename. With the second flag it is to return
    // when that is on the disk (Learn, "MoveFileExW"), but the last one
    // before a power failure was seen to be lost all the same.
    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), flags) }?;
    Ok(())
}

/// See `crate::load_from_windows_only`.
pub(crate) fn load_from_windows_only() -> io::Result<()> {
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

/// Where the setup keeps its files: `%ProgramData%\Deinklang`.
pub fn directory() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramData)?.join(DIRECTORY))
}

/// The same for whoever only reads there, with the look at whose it is.
pub fn place() -> io::Result<Place> {
    Ok(Place::new(directory()?, mapping::verify))
}

/// Whether the sound of Windows runs. Every user may ask that.
pub fn sound() -> io::Result<Sound> {
    ServiceManager::connect()?.sound()
}

/// The setup's directory on this machine, before anybody has looked at it.
fn unseen() -> Result<Unseen, String> {
    explained("Paths", directory()).map(Unseen::new)
}

/// Makes sure that the directory and what the setup keeps in it are the setup's
/// own (`deinklang_windows::trust`), before a program with administrator rights
/// writes there or follows what it finds.
fn secure(there: &Unseen) -> Result<Paths, String> {
    there.examine(mapping::secure_directory, mapping::verify_file)
}

/// The same look with the rights of the window, which changes nothing. What
/// only administrators may open, as the setup's lock, is passed over.
fn look(there: &Unseen) -> Result<Paths, String> {
    there.examine(mapping::verify_directory, verify_unless_closed)
}

fn verify_unless_closed(file: &Path) -> io::Result<()> {
    mapping::verify_file(file).or_else(unless_closed)
}

fn unless_closed(error: io::Error) -> io::Result<()> {
    let closed = error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32);
    if closed { Ok(()) } else { Err(error) }
}

/// The way in for every command that reads what the setup keeps and does not
/// work on the machine: the files, once they were seen to be the setup's, and
/// what the backup says. What is refused here is what `install` refuses.
fn read(there: &Unseen) -> Result<(Paths, io::Result<Option<Journal>>), NotBegun> {
    let paths = look(there).map_err(|reason| NotBegun {
        outcome: Outcome::PlaceRefused,
        reason,
    })?;
    // It looks once more, right before it reads.
    let backup = Place::new(paths.directory().to_owned(), mapping::verify).load_backup();
    Ok((paths, backup))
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
    log: Log,
    registry: WindowsRegistry,
    services: AudioServices,
    /// Made ready together with the machine, so that no command can go without
    /// it; or why it is not, which every question about a microphone comes to.
    com: windows::core::Result<Com>,
    paths: Paths,
    /// What there is to install, or why there is nothing.
    library: Result<Library, String>,
    /// Goes, and with it the file, when the work is done.
    progress: Option<Progress>,
    /// When no further slot is to be tried; none where the user sees what is
    /// going on.
    deadline: Option<Instant>,
    /// Whether that is so.
    watched: bool,
}

impl<'a> Machine<'a> {
    /// For a setup that holds the lock, so that no other one writes the log
    /// and the progress as well.
    fn new(
        out: &'a mut dyn Write,
        mut log: Log,
        paths: Paths,
        library: Result<Library, String>,
    ) -> Self {
        let opened = log.open(&paths.log);
        let path = paths.log.display().to_string();
        let progress = Progress::begin(&paths.progress, progress::BEAT);
        let mut machine = Self::as_it_is(out, log, paths, library);
        if let Err(error) = opened {
            machine.say(&format!("No log is written: {path}: {error}"));
        }
        match progress {
            Ok(progress) => machine.progress = Some(progress),
            Err(error) => machine.record(&format!("the window sees no progress: {error}")),
        }
        machine
    }

    /// Without opening the log and without telling the progress.
    fn as_it_is(
        out: &'a mut dyn Write,
        log: Log,
        paths: Paths,
        library: Result<Library, String>,
    ) -> Self {
        Self {
            out,
            log,
            registry: WindowsRegistry::machine(),
            services: AudioServices::default(),
            com: initialize_com(),
            paths,
            library,
            progress: None,
            deadline: None,
            watched: true,
        }
    }

    /// Writes a line to the log alone.
    fn record(&mut self, line: &str) {
        self.log.record(line);
    }

    /// Records a step that changes the machine, and how it ended.
    fn step<E: Display>(&mut self, what: &str, result: Result<(), E>) -> Result<(), E> {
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
        let stopped = ServiceManager::connect()
            .and_then(|mut manager| self.services.stop(&mut manager, &services::WORK));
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

    fn audio_runs(&mut self) -> bool {
        // Asks for no right but to look: it is also asked where the right to
        // start them is what is missing.
        ServiceManager::connect()
            .and_then(|manager| manager.sound())
            .is_ok_and(|sound| sound == Sound::Runs)
    }

    fn audio_is_down(&mut self) -> bool {
        ServiceManager::connect()
            .and_then(|manager| manager.services())
            .is_ok_and(|services| services == [Some(false); 2])
    }

    fn endpoints(&mut self) -> io::Result<Vec<Endpoint>> {
        endpoints::capture(self.com.clone()?)
    }

    fn wait_for_microphone(&mut self, endpoint: &str) -> Result<(), String> {
        let there = match &self.com {
            Ok(com) => streams::wait_until_active(*com, &HSTRING::from(endpoint)),
            Err(error) => Err(streams::reason(error)),
        };
        // What the user is told does not always say why.
        if let Err(reason) = &there {
            self.record(&format!("waited for the microphone in vain: {reason}"));
        }
        there
    }

    fn try_microphone(&mut self, endpoint: &str, mode: StreamMode) -> Result<(), StreamFault> {
        // Before, too: a broken effect can keep the recording from returning
        // until it is given up.
        self.record(&format!("trying the microphone ({})", mode.label()));
        let tried = match &self.com {
            Ok(com) => streams::deliver(*com, endpoint, mode),
            Err(error) => Err(StreamFault::Unavailable(streams::reason(error))),
        };
        let came_to = match &tried {
            Ok(()) => "it opens and delivers".to_owned(),
            Err(fault) => format!("{fault:?}"),
        };
        self.record(&format!(
            "tried the microphone ({}): {came_to}",
            mode.label()
        ));
        tried
    }

    fn wait_a_moment(&mut self) {
        std::thread::sleep(install::A_MOMENT);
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
        let bytes = older::read_start(&self.paths.block(file), BYTES).ok()?;
        older::stored_control(&bytes).ok()
    }

    fn read_mode(&self, file: &str) -> Option<Mode> {
        let bytes = older::read_start(&self.paths.block(file), BYTES).ok()?;
        older::stored_mode(&bytes)
    }

    fn prepare_block(&mut self, control: &Control) -> Result<(), NotPrepared> {
        let path = self.paths.block(BLOCK_FILE);
        let prepared = mapping::open_or_create(&path, control)
            .map_err(NotPrepared::NotWritten)
            .and_then(|mapped| {
                shared_block::prepare(
                    || mapped.block().write_control(control),
                    || mapped.save(&path),
                )
            });
        let what = format!(
            "files: shared block {} in {} mode",
            path.display(),
            control.mode.name()
        );
        self.step(&what, prepared)
    }

    fn remove_blocks(&mut self, keep: Option<&str>) -> io::Result<()> {
        let removed = library::remove_files(self.paths.directory(), is_block_name, keep);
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
        let com = self.com.clone()?;
        self_test(
            com,
            endpoint,
            &self.paths.block(block),
            io::Error::to_string,
        )
    }

    fn stage(&mut self, stage: Stage) {
        self.record(&format!("stage: {stage:?}"));
        if let Some(progress) = &self.progress {
            progress.stage(stage);
        }
    }

    fn time_is_up(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn is_watched(&self) -> bool {
        self.watched
    }

    fn keep_log(&mut self) {
        self.log.keep();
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
    com: Com,
    endpoint: &str,
    block: &Path,
    why: impl Fn(&io::Error) -> String,
) -> io::Result<Vec<ModeResult>> {
    let pulse = mapping::watch(block)
        .map_err(|error| io::Error::other(format!("the shared block: {}", why(&error))))?;
    Ok(streams::test(com, endpoint, &pulse))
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

/// The time, for the log.
fn local_time() -> String {
    // SAFETY: takes no arguments and cannot fail.
    let now = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    )
}

fn print(out: &mut dyn Write, lines: impl IntoIterator<Item = String>) {
    for line in lines {
        // Nothing to do about a console that is gone.
        let _ = writeln!(out, "{line}");
    }
}

/// Why a command that only looks could not begin.
#[derive(Debug)]
struct NotBegun {
    outcome: Outcome,
    reason: String,
}

impl From<String> for NotBegun {
    fn from(reason: String) -> Self {
        Self {
            outcome: Outcome::Failed,
            reason,
        }
    }
}

/// What a command that only looks came to: whether it did what it was asked.
type Looked = Result<bool, NotBegun>;

fn explained<T>(what: &str, result: Result<T, impl Display>) -> Result<T, String> {
    result.map_err(|error| format!("{what}: {error}"))
}

fn list(out: &mut dyn Write) -> Looked {
    let com = explained("COM", initialize_com())?;
    let endpoints = explained("Listing the microphones", endpoints::capture(com))?;
    let lines = report::list(&WindowsRegistry::machine(), &endpoints);
    print(out, explained("Reading the registry", lines)?);
    Ok(true)
}

fn status(there: &Unseen, out: &mut dyn Write) -> Looked {
    let (paths, journal) = read(there)?;
    let installation = Installation::of(&journal);
    let file = shared_block::installed_file(&journal);
    let block = mapping::open(&paths.block(file))
        .map(|mapped| BlockReport::read(&mapped.block(), std::thread::sleep))
        .map_err(|error| shared_block::explained(&error, installation, file));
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

/// A shared block that is mapped, and where its file is.
pub struct OpenBlock {
    mapped: mapping::Mapped,
    path: PathBuf,
}

impl mode::Files for Paths {
    type Open = OpenBlock;

    fn open(&self, file: &str) -> io::Result<OpenBlock> {
        let path = self.block(file);
        let mapped = mapping::open(&path)?;
        Ok(OpenBlock { mapped, path })
    }

    fn mend(&self, file: &str, control: &Control) -> io::Result<OpenBlock> {
        let path = self.block(file);
        let mapped = mapping::mend(&path, control)?;
        Ok(OpenBlock { mapped, path })
    }
}

impl mode::Open for OpenBlock {
    fn block(&self) -> Block<'_> {
        self.mapped.block()
    }

    fn save(&self) -> io::Result<()> {
        self.mapped.save(&self.path)
    }

    fn let_others_write(&self) {
        std::thread::sleep(shared_block::OVERRULED_WITHIN);
    }
}

fn set_mode(there: &Unseen, out: &mut dyn Write, mode: Mode, config: Option<&Path>) -> Looked {
    let (paths, backup) = read(there)?;
    let (stayed, said) = mode::set(&paths, &backup, mode, config)?;
    print(out, said);
    Ok(stayed)
}

fn run_self_test(there: &Unseen, out: &mut dyn Write) -> Looked {
    let (paths, backup) = read(there)?;
    let installation = Installation::of(&backup);
    let file = shared_block::installed_file(&backup).to_owned();
    let journal = backup
        .map_err(|error| format!("The backup cannot be read: {}", text::reason(&error)))?
        .ok_or_else(|| "The effect is not installed (there is no backup).".to_owned())?;
    let com = explained("COM", initialize_com())?;
    let results = explained(
        "The self-test",
        self_test(
            com,
            &journal.backup.endpoint,
            &paths.block(&file),
            |error| shared_block::explained(error, installation, &file),
        ),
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
/// Until the file that is returned is closed, none can begin. A failure is in
/// the log, unless there is none yet that may be written, or the directory is
/// not the setup's own: then the window looks for itself ([`look`]).
fn enter(there: &Unseen, log: &mut Log) -> Result<(Paths, File), (Outcome, String)> {
    // Before anything is created, and before anything that is there
    // already is read or written.
    let owned = explained(
        "Making the administrators the owner of what the setup creates",
        mapping::own_as_administrators(),
    );
    if let Err(reason) = owned {
        log.record(&reason);
        // Only a log that is there: a new one would not be the
        // administrators', and refused from then on.
        if look(there).is_ok_and(|paths| paths.log.is_file())
            && let Ok(paths) = secure(there)
        {
            let _ = log.open(&paths.log);
        }
        return Err((Outcome::Failed, reason));
    }
    let paths = secure(there).map_err(|reason| (Outcome::PlaceRefused, reason))?;
    let held = mapping::open_private(&paths.lock)
        .and_then(|file| lock::take(file, lock::TRIES, retry::pause(lock::PAUSE)))
        .map_err(|error| {
            let path = paths.lock.display();
            let reason = format!("{path} cannot be locked: {error}. Nothing was changed.");
            log.record(&reason);
            let _ = log.open(&paths.log);
            (Outcome::Failed, reason)
        })?
        .ok_or_else(|| (Outcome::AlreadyWorking, text::ALREADY_WORKING.to_owned()))?;
    Ok((paths, held))
}

/// Installs or removes the effect.
fn change(invocation: &Invocation, out: &mut dyn Write, mut log: Log) -> Outcome {
    let begun = Instant::now();
    let there = match unseen() {
        Ok(there) => there,
        Err(reason) => return refuse(out, Outcome::Failed, reason),
    };
    // Held until the work is done.
    let (paths, _lock) = match enter(&there, &mut log) {
        Ok(entered) => entered,
        Err((outcome, reason)) => return refuse(out, outcome, reason),
    };
    let backup = paths.backup.clone();
    let request = Request::of(&invocation.command);
    let library = match &invocation.command {
        Command::Install { library, .. } => library_at_hand(library.as_deref()),
        _ => Err(String::new()),
    };
    let mut machine = Machine::new(out, log, paths, library);
    machine.watched = !invocation.for_window;
    machine.record(&match &request {
        Some(request) => match request.microphone {
            Some(endpoint) => format!("install on {endpoint}"),
            None => "install where it is".to_owned(),
        },
        None => "uninstall".to_owned(),
    });
    // Neither gets anywhere without it: nothing can be tested, and nothing be
    // looked at after the removal.
    if let Err(error) = machine.com.clone() {
        machine.say(&format!("COM: {error}. Nothing was changed."));
        return Outcome::Failed;
    }
    enable_privileges(&mut machine);
    let Some(request) = request else {
        return install::uninstall(&mut until_the_end(&mut machine), &backup);
    };
    machine.deadline = invocation.deadline(begun);
    install::install(&mut until_the_end(&mut machine), &backup, &request)
}

/// The machine, on which nothing is begun any more once Windows is about to
/// end the program.
fn until_the_end<'a>(machine: &'a mut Machine<'_>) -> UntilTheEnd<'a> {
    UntilTheEnd::new(machine, &services::WORK, services::wait_for_the_end)
}

/// Starts the audio services. Not while another setup is at work, which has
/// stopped them for a reason; but a directory that is not in order is no
/// reason to leave the machine without sound.
fn start_sound(out: &mut dyn Write, mut log: Log) -> Outcome {
    let there = match unseen() {
        Ok(there) => there,
        Err(reason) => return refuse(out, Outcome::Failed, reason),
    };
    let nothing = Err(String::new());
    match enter(&there, &mut log) {
        Ok((paths, _lock)) => {
            let mut machine = Machine::new(out, log, paths, nothing);
            machine.record("start-audio");
            install::start_sound(&mut machine)
        }
        Err((Outcome::AlreadyWorking, reason)) => refuse(out, Outcome::AlreadyWorking, reason),
        Err(_) => {
            // Starting the sound reads and writes none of the files.
            let paths = there.without_a_look();
            install::start_sound(&mut Machine::as_it_is(out, log, paths, nothing))
        }
    }
}

/// The microphones, for a thread that goes on to have Windows ask for
/// administrator rights. That is a matter of the shell, which wants COM set up
/// on its thread in another way than the audio API does (Learn,
/// "ShellExecuteExW"), so these are asked for on a thread of their own.
fn microphones() -> io::Result<Vec<Endpoint>> {
    let asked = std::thread::spawn(|| endpoints::capture(initialize_com()?));
    let failed = |_| Err(io::Error::other("the microphones could not be listed"));
    asked.join().unwrap_or_else(failed)
}

/// Starts the program anew with administrator rights and passes on what
/// it came to, unless it is plain already that it would be refused.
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
    let backup = || {
        let there = unseen().map_err(NotBegun::from);
        let read = there.and_then(|there| read(&there));
        read.map_or_else(|it| Err(io::Error::other(it.reason)), |(_, backup)| backup)
    };
    let before = backup();
    if let Some(request) = Request::of(command)
        && let Some((outcome, reason)) = install::in_vain(&request, &before, microphones)
    {
        return refuse(out, outcome, reason);
    }
    let arguments = args::for_elevated_self(std::env::args().skip(1));
    print(
        out,
        [
            "This needs administrator rights; Windows asks for them now. The work goes on in \
          a window of its own."
                .to_owned(),
        ],
    );
    let arguments = args::command_line(&arguments);
    let ended = elevation::start_elevated(&program, &arguments, &Shown::InItsWindow)
        .and_then(|process| process.wait(INFINITE));
    match ended {
        // There is no end to that wait but the end of the program.
        Ok(code) => {
            let code = code.unwrap_or(exit_code::FAILED.into());
            // Only passed on as a code, which does not say what is reached.
            let outcome = exit_code::outcome(code, Reach::NotEvery);
            print(
                out,
                report::in_the_first_terminal(command, outcome, &before, &backup()),
            );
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
fn with_rights(invocation: &Invocation, out: &mut dyn Write, log: Log) -> Outcome {
    if elevation::is_elevated() {
        match &invocation.command {
            Command::StartAudio => start_sound(out, log),
            _ => change(invocation, out, log),
        }
    } else if invocation.relaunched || invocation.for_window {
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
pub(crate) fn run(invocation: &Invocation, out: &mut dyn Write) -> u8 {
    let there = || unseen().map_err(NotBegun::from);
    let looked = match &invocation.command {
        Command::Help => Ok(true),
        Command::List => list(out),
        Command::Status => there().and_then(|there| status(&there, out)),
        Command::SelfTest => there().and_then(|there| run_self_test(&there, out)),
        Command::Mode { mode, config } => {
            there().and_then(|there| set_mode(&there, out, *mode, config.as_deref()))
        }
        Command::Install { .. } | Command::Uninstall | Command::StartAudio => {
            let mut log = Log::new(local_time);
            if invocation.for_window {
                log.record(text::FOR_THE_WINDOW);
            }
            let mut warn = |out: &mut dyn Write, line: String| {
                log.record(&line);
                print(out, [line]);
            };
            // Not in the program that only waits for the one with the
            // rights: there is nothing to protect in that one.
            if (invocation.relaunched || elevation::is_elevated())
                && let Err(error) = services::guard_console()
            {
                warn(
                    out,
                    text::closing_not_noticed(!invocation.for_window, &error),
                );
            }
            if invocation.for_window
                && let Err(error) = session::guard()
            {
                warn(out, format!("Logging off cannot be noticed: {error}."));
            }
            let code = exit_code::exit_code(with_rights(invocation, out, log));
            if !services::WORK.done(code) {
                services::wait_for_the_end();
            }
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
        Err(NotBegun { outcome, reason }) => exit_code::exit_code(refuse(out, outcome, reason)),
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::CO_E_NOTINITIALIZED;

    use super::*;
    use crate::journal::tests::Scratch;

    #[test]
    fn whoever_reads_the_setup_s_files_refuses_what_the_setup_refuses() {
        let scratch = Scratch::new();
        let place = scratch.0.join("Deinklang");
        let there = Unseen::new(place.clone());
        // Nothing there is in nobody's way, and looking changes nothing.
        look(&there).unwrap();
        assert!(!place.exists());
        // This is refused whoever runs the tests, and whoever owns it.
        std::fs::write(&place, "").unwrap();
        let reason = secure(&there).err().unwrap();
        assert!(reason.contains(&place.display().to_string()), "{reason}");
        assert!(reason.contains("is a file where a directory"), "{reason}");
        assert_eq!(look(&there).err(), Some(reason.clone()));

        let mut out = Vec::new();
        for looked in [
            status(&there, &mut out),
            run_self_test(&there, &mut out),
            set_mode(&there, &mut out, Mode::Chain, None),
        ] {
            let refused = looked.unwrap_err();
            assert_eq!(refused.outcome, Outcome::PlaceRefused);
            assert_eq!(refused.reason, reason);
        }
        assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));
    }

    /// Nothing else in this test program makes COM ready for good, or a machine
    /// without it would go unnoticed here: a thread shares what another one
    /// left behind.
    #[test]
    fn the_machine_every_command_works_on_can_ask_for_microphones() {
        let scratch = Scratch::new();
        let paths = Unseen::new(scratch.0.clone()).without_a_look();
        let log = paths.log.clone();
        let mut out = Vec::new();
        let mut machine = Machine::new(
            &mut out,
            Log::new(local_time),
            paths,
            Err("none".to_owned()),
        );
        // What Windows says of an audio API that is used without COM. There
        // may be no microphone, and no sound at all: that is another error.
        let without_com = CO_E_NOTINITIALIZED.0;
        if let Err(error) = machine.endpoints() {
            assert_ne!(error.raw_os_error(), Some(without_com), "{error}");
        }
        let code = format!("{without_com:#010X}");
        let nowhere = "{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}";
        let fault = machine.try_microphone(nowhere, StreamMode::Default);
        let said = format!("{:?}", fault.unwrap_err());
        assert!(!said.contains(&code), "{said}");
        // Why it is not there, which the user hears in fewer words.
        let reason = machine.wait_for_microphone(nowhere).unwrap_err();
        assert!(!reason.contains(&code), "{reason}");
        drop(machine);
        let log = std::fs::read_to_string(log).unwrap();
        assert!(log.contains(&format!("in vain: {reason}")), "{log}");
    }

    #[test]
    fn only_a_file_that_is_closed_is_passed_over() {
        // The setup's lock, for the window; and one that is in use.
        unless_closed(io::Error::from_raw_os_error(5)).unwrap();
        unless_closed(io::Error::from_raw_os_error(32)).unwrap_err();
    }
}
