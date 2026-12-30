//! The real Windows behind [`crate::helper`], for the window's process.

use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use deinklang_service::attach::{Attacher, Attaching, Job, Reach, on_a_thread};
use deinklang_windows::mapping;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};

use super::Paths;
use super::elevation::{self, Process, Shown};
use super::services::ServiceManager;
use crate::args;
use crate::helper::{self, Starter};
use crate::journal::{self, Journal};
use crate::progress::{self, Seen};
use crate::services::Sound;

/// The file of the setup, which lies next to the window's.
const PROGRAM: &str = "deinklang-apo-setup.exe";

/// How long to wait between two looks at the setup.
const PAUSE: Duration = Duration::from_millis(250);

/// The setup, as the window has it work.
pub struct Setup {
    program: PathBuf,
    owner: isize,
    note: fn(&str),
}

impl Setup {
    /// The setup at `program`. `owner` is the window (an `HWND`) in front of
    /// which Windows is to ask for administrator rights, or 0 for none. What
    /// the outcome does not tell goes to `note`, for a log.
    pub fn new(program: PathBuf, owner: isize, note: fn(&str)) -> Self {
        Self {
            program,
            owner,
            note,
        }
    }

    /// The one next to the program that is running.
    pub fn beside_this_program(owner: isize, note: fn(&str)) -> io::Result<Self> {
        let program = std::env::current_exe()?.with_file_name(PROGRAM);
        Ok(Self::new(program, owner, note))
    }
}

impl Attacher for Setup {
    fn begin(&self, job: Job) -> Box<dyn Attaching> {
        let (program, owner, note) = (self.program.clone(), self.owner, self.note);
        on_a_thread(move |tell| {
            let mut starter = Windows {
                program,
                owner,
                note,
                paths: Paths::new()
                    .map_err(|error| note(&format!("Windows does not name its folders: {error}")))
                    .ok(),
                process: None,
            };
            helper::run(&mut starter, &job, tell)
        })
    }
}

struct Windows {
    program: PathBuf,
    owner: isize,
    note: fn(&str),
    /// None if Windows does not say where the setup keeps its files.
    paths: Option<Paths>,
    process: Option<Process>,
}

/// What `read` finds, if all the `files` it may go by are the setup's. Before
/// the setup has run for the first time, any user can have put something
/// there, and it need not even be a file. In a directory of theirs they can
/// also exchange it between the look and the reading: what is read is
/// therefore only ever shown.
fn trusted<T>(files: &[PathBuf], read: impl FnOnce() -> Option<T>) -> Option<T> {
    files
        .iter()
        .try_for_each(|file| mapping::verify_file(file))
        .ok()?;
    read()
}

impl Starter for Windows {
    fn start(&mut self, arguments: &[String]) -> io::Result<u32> {
        // What Windows does before it asks may need this (Learn,
        // "ShellExecuteExW").
        // SAFETY: the thread is ours, and nothing on it has asked for another
        // kind before. It is given back below if it was granted.
        let ready =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let shown = Shown::Hidden(HWND(self.owner as *mut c_void));
        let arguments = args::command_line(arguments);
        let started = elevation::start_elevated(&self.program, &arguments, &shown);
        if ready.is_ok() {
            // SAFETY: the counterpart of the call above, on the same thread.
            unsafe { CoUninitialize() };
        }
        Ok(self.process.insert(started?).number())
    }

    fn wait(&mut self) -> io::Result<Option<u32>> {
        let process = self.process.as_ref();
        let process = process.ok_or_else(|| io::Error::other("nothing was started"))?;
        process.wait(PAUSE.as_millis() as u32)
    }

    fn progress(&mut self) -> Option<Seen> {
        let path = &self.paths.as_ref()?.progress;
        trusted(std::slice::from_ref(path), || progress::read(path))
    }

    fn in_the_way(&mut self) -> Option<String> {
        self.paths.as_ref()?.look().err()
    }

    fn reach(&mut self) -> Reach {
        let read = |paths: &Paths| {
            let path = &paths.backup;
            trusted(&journal::files(path), || Journal::load(path).ok()?)?
                .backup
                .reaches
        };
        let reaches = self.paths.as_ref().and_then(read);
        reaches.map_or(Reach::NotEvery, |reaches| reaches.reach())
    }

    fn sound(&mut self) -> io::Result<Sound> {
        ServiceManager::connect()?.sound()
    }

    fn pause(&mut self) {
        std::thread::sleep(PAUSE);
    }

    fn note(&mut self, line: &str) {
        (self.note)(line);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use deinklang_service::attach::{Outcome, State};

    use super::*;

    #[test]
    fn a_setup_that_is_not_there_is_a_part_that_is_missing() {
        // Windows looks for the file before it asks anybody anything.
        let missing = std::env::temp_dir().join("deinklang-no-such-setup.exe");
        let mut job = Setup::new(missing, 0, |_| {}).begin(Job::StartSound);
        let begun = Instant::now();
        let outcome = loop {
            match job.state() {
                State::Over(outcome) => break outcome,
                State::Working(_) => std::thread::sleep(Duration::from_millis(10)),
            }
            assert!(begun.elapsed() < Duration::from_secs(60));
        };
        // A machine without sound says that instead: a server for the tests
        // may be one.
        let expected = [Outcome::PartMissing, Outcome::SoundNotStarted];
        assert!(expected.contains(&outcome), "{outcome:?}");
    }

    #[test]
    fn what_the_setup_cannot_have_written_is_not_read() {
        // Whoever it belongs to, a directory is no file.
        let directory = std::env::temp_dir();
        let nothing = directory.join("deinklang-no-such-backup.toml");
        assert_eq!(
            trusted(std::slice::from_ref(&nothing), || Some(())),
            Some(())
        );
        // Nor if only the copy is somebody else's.
        assert_eq!(trusted(&[nothing, directory], || Some(())), None);
    }
}
