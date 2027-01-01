//! The real Windows behind [`crate::helper`], for the window's process.

use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use deinklang_service::attach::{Attacher, Attaching, Job, Reach, Sight, Warning, on_a_thread};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DISABLED_BY_POLICY, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION, ERROR_SYSTEM_INTEGRITY_REPUTATION_DANGEROUS_EXT,
    ERROR_SYSTEM_INTEGRITY_REPUTATION_EXPLICIT_DENY_FILE,
    ERROR_SYSTEM_INTEGRITY_REPUTATION_MALICIOUS, ERROR_SYSTEM_INTEGRITY_REPUTATION_OFFLINE,
    ERROR_SYSTEM_INTEGRITY_REPUTATION_PUA, ERROR_SYSTEM_INTEGRITY_REPUTATION_UNATTAINABLE,
    ERROR_SYSTEM_INTEGRITY_REPUTATION_UNFRIENDLY_FILE, ERROR_VIRUS_DELETED, ERROR_VIRUS_INFECTED,
    HWND, WIN32_ERROR,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};

use super::elevation::{self, Process, Shown};
use super::foreground;
use super::registry::WindowsRegistry;
use crate::args;
use crate::helper::{self, Brought, Starter, windows_codes};
use crate::paths::Unseen;
use crate::place::Place;
use crate::progress::Seen;
use crate::services::Sound;
use crate::shared_block::Installation;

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
                place: super::place()
                    .map_err(|error| note(&format!("Windows does not name its folders: {error}")))
                    .ok(),
                process: None,
            };
            helper::run(&mut starter, &job, tell)
        })
    }

    fn warning(&self) -> Option<Warning> {
        helper::warning(&self.program, &WindowsRegistry::machine())
    }

    fn folder(&self) -> Option<PathBuf> {
        super::directory().ok()
    }
}

/// The numbers that [`crate::helper`] knows by heart are Windows' own.
const _: () = {
    const fn same(ours: i32, theirs: WIN32_ERROR) {
        assert!(ours as u32 == theirs.0);
    }
    same(windows_codes::ERROR_FILE_NOT_FOUND, ERROR_FILE_NOT_FOUND);
    same(windows_codes::ERROR_PATH_NOT_FOUND, ERROR_PATH_NOT_FOUND);
    same(windows_codes::ERROR_CANCELLED, ERROR_CANCELLED);
    let blocked = [
        ERROR_VIRUS_INFECTED,
        ERROR_VIRUS_DELETED,
        ERROR_ACCESS_DISABLED_BY_POLICY,
        ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION,
        ERROR_SYSTEM_INTEGRITY_REPUTATION_MALICIOUS,
        ERROR_SYSTEM_INTEGRITY_REPUTATION_PUA,
        ERROR_SYSTEM_INTEGRITY_REPUTATION_DANGEROUS_EXT,
        ERROR_SYSTEM_INTEGRITY_REPUTATION_OFFLINE,
        ERROR_SYSTEM_INTEGRITY_REPUTATION_UNFRIENDLY_FILE,
        ERROR_SYSTEM_INTEGRITY_REPUTATION_UNATTAINABLE,
        ERROR_SYSTEM_INTEGRITY_REPUTATION_EXPLICIT_DENY_FILE,
    ];
    let mut at = 0;
    while at < windows_codes::BLOCKED.len() {
        same(windows_codes::BLOCKED[at], blocked[at]);
        at += 1;
    }
};

struct Windows {
    program: PathBuf,
    owner: isize,
    note: fn(&str),
    /// None if Windows does not say where the setup keeps its files.
    place: Option<Place>,
    process: Option<Process>,
}

impl Windows {
    fn window(&self) -> HWND {
        HWND(self.owner as *mut c_void)
    }
}

impl Starter for Windows {
    fn start(&mut self, arguments: &[String]) -> io::Result<u32> {
        // What Windows does before it asks may need this (Learn,
        // "ShellExecuteExW").
        // SAFETY: the thread is ours, and nothing on it has asked for another
        // kind before. It is given back below if it was granted.
        let ready =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let shown = Shown::Hidden(self.window());
        let arguments = args::command_line(arguments);
        let started = elevation::start_elevated(&self.program, &arguments, &shown);
        if ready.is_ok() {
            // SAFETY: the counterpart of the call above, on the same thread.
            unsafe { CoUninitialize() };
        }
        Ok(self.process.insert(started?).number())
    }

    fn sight(&mut self) -> Option<Sight> {
        foreground::sight(self.window())
    }

    fn come_to_front(&mut self) -> Brought {
        foreground::bring(self.window())
    }

    fn ask_for_attention(&mut self) {
        foreground::flash(self.window());
    }

    fn wait(&mut self) -> io::Result<Option<u32>> {
        let process = self.process.as_ref();
        let process = process.ok_or_else(|| io::Error::other("nothing was started"))?;
        process.wait(PAUSE.as_millis() as u32)
    }

    fn progress(&mut self) -> Option<Seen> {
        self.place.as_ref()?.read_progress()
    }

    fn in_the_way(&mut self) -> Option<String> {
        let place = self.place.as_ref()?;
        let there = Unseen::new(place.directory().to_owned());
        super::look(&there).err()
    }

    fn reach(&mut self) -> Reach {
        let read = |place: &Place| place.load_backup().ok()??.backup.reaches;
        let reaches = self.place.as_ref().and_then(read);
        reaches.map_or(Reach::NotEvery, |reaches| reaches.reach())
    }

    fn record_is_kept(&mut self) -> bool {
        let of = |place: &Place| Installation::of(&place.load_backup());
        self.place.as_ref().map(of) == Some(Installation::FormatsKept)
    }

    fn sound(&mut self) -> io::Result<Sound> {
        super::sound()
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
        let setup = Setup::new(missing, 0, |_| {});
        assert_eq!(setup.warning(), Some(Warning::PartMissing));
        let mut job = setup.begin(Job::StartSound);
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
}
