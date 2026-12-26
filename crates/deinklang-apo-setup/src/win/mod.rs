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

use deinklang_windows::identity::{BLOCK_FILE, DIRECTORY, DLL_NAME};
use deinklang_windows::{Control, Mode, mapping};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::Security::{SE_BACKUP_NAME, SE_RESTORE_NAME};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

use self::registry::WindowsRegistry;
use self::services::ServiceManager;
use crate::args::{self, Command, Invocation};
use crate::endpoint;
use crate::install::{self, Request, System};
use crate::journal::Journal;
use crate::registry::{Registry, Value};
use crate::report::{self, BlockReport, Snapshot};
use crate::selftest::{self, ModeResult, StreamMode, Verdict};
use crate::services::AudioServices;
use crate::{chain_settings, text};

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
    block: PathBuf,
}

impl Paths {
    fn new() -> io::Result<Self> {
        let directory = known_folder(&FOLDERID_ProgramData)?.join(DIRECTORY);
        Ok(Self {
            backup: directory.join("backup.toml"),
            log: directory.join("setup.log"),
            // Where the processing object in the audio engine looks, which
            // goes by that process's environment (`mapping::block_path`).
            block: directory.join(BLOCK_FILE),
            directory,
        })
    }

    /// Makes sure that the directory and what the setup keeps in it are
    /// the setup's own (`deinklang_windows::trust`), before a program with
    /// administrator rights writes there or follows what it finds.
    fn secure(&self) -> Result<(), String> {
        let secured = mapping::secure_directory(&self.directory).and_then(|()| {
            [&self.backup, &self.log, &self.block]
                .into_iter()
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
fn library_path() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?
        .join(DIRECTORY)
        .join(DLL_NAME))
}

/// Tries a file operation for a few seconds: the audio engine lets go of
/// the library a moment after its services stopped.
fn patiently<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut tries = 0;
    loop {
        match operation() {
            Err(error) if error.kind() != io::ErrorKind::NotFound && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            result => return result,
        }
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
}

impl<'a> Machine<'a> {
    fn new(out: &'a mut dyn Write, paths: Paths) -> Self {
        let log = File::options().create(true).append(true).open(&paths.log);
        let mut machine = Self {
            out,
            log: log.as_ref().ok().and_then(|file| file.try_clone().ok()),
            registry: WindowsRegistry::machine(),
            services: AudioServices::default(),
            paths,
        };
        if let Err(error) = log {
            let path = machine.paths.log.display().to_string();
            machine.say(&format!("No log is written: {path}: {error}"));
        }
        machine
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

    fn install_library(&mut self) -> io::Result<String> {
        let copied = (|| {
            let program = std::env::current_exe()?;
            let source = program.with_file_name(DLL_NAME);
            if !source.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{DLL_NAME} is not next to this program"),
                ));
            }
            let destination = library_path()?;
            if let Some(directory) = destination.parent() {
                std::fs::create_dir_all(directory)?;
            }
            patiently(|| std::fs::copy(&source, &destination))?;
            Ok(destination)
        })();
        let what = match &copied {
            Ok(destination) => format!("files: copied the library to {}", destination.display()),
            Err(_) => "files: copy the library".to_owned(),
        };
        self.step(&what, copied.as_ref().map(|_| ()).map_err(clone_error))?;
        copied.map(|destination| destination.display().to_string())
    }

    fn remove_library(&mut self) -> io::Result<()> {
        let removed = library_path().and_then(|library| {
            match patiently(|| std::fs::remove_file(&library)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            // Goes only if nothing else is in it.
            if let Some(directory) = library.parent() {
                let _ = std::fs::remove_dir(directory);
            }
            Ok(())
        });
        self.step("files: removed the library", removed)
    }

    fn prepare_block(&mut self, mode: Mode) -> io::Result<()> {
        let prepared = (|| {
            let settings = chain_settings(None).map_err(io::Error::other)?;
            let block = mapping::open_or_create(&self.paths.block, &Control { mode, settings })?;
            // One that was there keeps its settings and gets the mode.
            let settings = block
                .read_control()
                .map_or(settings, |(_, control)| control.settings);
            block.write_control(&Control { mode, settings });
            Ok(())
        })();
        let what = format!(
            "files: shared block {} in {} mode",
            self.paths.block.display(),
            mode.name()
        );
        self.step(&what, prepared)
    }

    fn remove_block(&mut self) -> io::Result<()> {
        let removed = match std::fs::remove_file(&self.paths.block) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        self.step("files: removed the shared block", removed)
    }

    fn self_test(&mut self, endpoint: &str) -> Vec<ModeResult> {
        self.record("self-test");
        self_test(endpoint, &self.paths.block)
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

fn self_test(endpoint: &str, block: &Path) -> Vec<ModeResult> {
    match mapping::open(block) {
        Ok(block) => streams::test(endpoint, block),
        Err(error) => StreamMode::ALL
            .into_iter()
            .map(|mode| ModeResult {
                mode,
                verdict: Verdict::Unavailable(format!(
                    "the shared block cannot be opened: {error}"
                )),
            })
            .collect(),
    }
}

fn print(out: &mut dyn Write, lines: impl IntoIterator<Item = String>) {
    for line in lines {
        // Nothing to do about a console that is gone.
        let _ = writeln!(out, "{line}");
    }
}

/// What a command came to: whether it did what it was asked, or why it
/// could not begin.
type Outcome = Result<bool, String>;

fn explained<T>(what: &str, result: io::Result<T>) -> Result<T, String> {
    result.map_err(|error| format!("{what}: {error}"))
}

fn list(out: &mut dyn Write) -> Outcome {
    explained("COM", endpoints::initialize_com())?;
    let endpoints = explained("Listing the microphones", endpoints::capture())?;
    let lines = report::list(&WindowsRegistry::machine(), &endpoints);
    print(out, explained("Reading the registry", lines)?);
    Ok(true)
}

fn status(out: &mut dyn Write) -> Outcome {
    let paths = explained("Paths", Paths::new())?;
    let journal = Journal::load(&paths.backup);
    let block = mapping::open(&paths.block)
        .map(|block| {
            let earlier = block.status();
            std::thread::sleep(Duration::from_millis(300));
            BlockReport {
                control: block.read_control().map(|(_, control)| control),
                earlier,
                now: block.status(),
                levels: block.take_levels(),
            }
        })
        .map_err(|error| format!("cannot be opened: {error}"));
    let snapshot = Snapshot {
        backup: match &journal {
            Ok(journal) => Ok(journal.as_ref().map(|journal| &journal.backup)),
            Err(error) => Err(error.to_string()),
        },
        library_present: library_path().is_ok_and(|library| library.is_file()),
        block,
    };
    let lines = report::status(&WindowsRegistry::machine(), &snapshot);
    print(out, explained("Reading the registry", lines)?);
    Ok(true)
}

fn set_mode(out: &mut dyn Write, mode: Mode, config: Option<&Path>) -> Outcome {
    let paths = explained("Paths", Paths::new())?;
    let block = mapping::open(&paths.block).map_err(|error| {
        format!("The shared block cannot be opened ({error}). Is the effect installed?")
    })?;
    let settings = match (config, block.read_control()) {
        // Without a file the chain keeps the settings it has.
        (None, Some((_, control))) => control.settings,
        _ => chain_settings(config)?,
    };
    block.write_control(&Control { mode, settings });
    print(out, [text::after_install(mode).to_owned()]);
    Ok(true)
}

fn run_self_test(out: &mut dyn Write) -> Outcome {
    let paths = explained("Paths", Paths::new())?;
    let journal = explained("The backup", Journal::load(&paths.backup))?
        .ok_or("The effect is not installed (there is no backup).")?;
    explained("COM", endpoints::initialize_com())?;
    let results = self_test(&journal.backup.endpoint, &paths.block);
    print(out, selftest::table(&results));
    let note =
        report::enhancements_note(&WindowsRegistry::machine(), journal.backup.endpoint_guid());
    print(
        out,
        explained("Reading the registry", note)?.map(str::to_owned),
    );
    Ok(selftest::loaded(&results))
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

fn change(invocation: &Invocation, out: &mut dyn Write) -> Outcome {
    let paths = explained("Paths", Paths::new())?;
    // Before anything is created, and before anything that is there
    // already is read or written.
    explained(
        "Making the administrators the owner of what the setup creates",
        mapping::own_as_administrators(),
    )?;
    paths.secure()?;
    if let Err(error) = services::guard_console() {
        print(
            out,
            [format!(
                "Closing this window while the setup runs cannot be noticed ({error}): leave \
                 it open until the setup says what came of it."
            )],
        );
    }
    let outcome = change_guarded(invocation, out, paths);
    services::release_console();
    outcome
}

/// The part of [`change`] during which the console window is watched.
fn change_guarded(invocation: &Invocation, out: &mut dyn Write, paths: Paths) -> Outcome {
    let backup = paths.backup.clone();
    match &invocation.command {
        Command::Install {
            endpoint,
            allow_unsigned,
            mode,
            slot,
            verify,
        } => {
            explained("COM", endpoints::initialize_com())?;
            let endpoints = explained("Listing the microphones", endpoints::capture())?;
            let endpoint = endpoint::select(&endpoints, endpoint)?;
            let mut machine = Machine::new(out, paths);
            machine.record(&format!("install on {} {}", endpoint.name, endpoint.id));
            enable_privileges(&mut machine);
            let request = Request {
                endpoint,
                allow_unsigned: *allow_unsigned,
                mode: *mode,
                slot: *slot,
                verify: *verify,
            };
            Ok(install::install(&mut machine, &backup, &request))
        }
        _ => {
            let mut machine = Machine::new(out, paths);
            machine.record("uninstall");
            enable_privileges(&mut machine);
            Ok(install::uninstall(&mut machine, &backup))
        }
    }
}

/// Starts the program anew with administrator rights and passes on what
/// it came to.
fn elevate(out: &mut dyn Write) -> Outcome {
    let program = explained("This program's path", std::env::current_exe())?;
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    arguments.push(args::RELAUNCHED.to_owned());
    print(
        out,
        [
            "This needs administrator rights; Windows asks for them now. The work goes on in \
          a window of its own."
                .to_owned(),
        ],
    );
    match elevation::run_elevated(&program, &args::command_line(&arguments)) {
        Ok(code) => Ok(code == 0),
        Err(error) if error.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) => {
            Err("Administrator rights were not granted. Nothing was changed.".to_owned())
        }
        Err(error) => Err(format!("Asking for administrator rights failed: {error}")),
    }
}

/// Carries out a command; returns whether it did what it was asked.
pub fn run(invocation: &Invocation, out: &mut dyn Write) -> bool {
    let outcome = match &invocation.command {
        Command::Help => Ok(true),
        Command::List => list(out),
        Command::Status => status(out),
        Command::SelfTest => run_self_test(out),
        Command::Mode { mode, config } => set_mode(out, *mode, config.as_deref()),
        Command::Install { .. } | Command::Uninstall => {
            if elevation::is_elevated() {
                change(invocation, out)
            } else if invocation.relaunched {
                Err("Windows did not grant administrator rights. Nothing was changed.".to_owned())
            } else {
                elevate(out)
            }
        }
    };
    let done = outcome.unwrap_or_else(|reason| {
        print(out, [reason]);
        false
    });
    if invocation.relaunched {
        // The window closes with the program.
        print(out, ["Press Enter to close this window.".to_owned()]);
        let _ = out.flush();
        let _ = io::stdin().read_line(&mut String::new());
    }
    done
}
