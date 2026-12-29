//! A file for what a program says that has no error output anybody reads.
//!
//! On Linux the window and the service complain on the error output, which
//! a terminal shows or the journal keeps. A program with a window has none
//! on Windows. There both keep a logbook, and what they have to say goes
//! into it, with what a report about a problem needs: version, system,
//! graphics adapter, warnings of the libraries, and where the program
//! crashed. Whether there is one depends on whether the platform names a
//! place for it ([`deinklang_service::paths::state_dir`]); nothing else
//! here does.
//!
//! What only the logbook gets is for reports and in English. What is said
//! elsewhere as well is in the user's language, as it is there.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How much one run writes at most, in bytes: a library that warns about
/// every frame would fill the disk in an evening.
const ROOM: usize = 1 << 20;

/// What stands at the end of a logbook that is full.
const FULL: &str = "The log is full; nothing more is written.";

/// What others may do with the file of a logbook that is open
/// (`FILE_SHARE_READ` and `FILE_SHARE_WRITE`).
#[cfg(windows)]
const READ: u32 = 1;
#[cfg(windows)]
const WRITE: u32 = 2;

/// The logbook of this process, if it keeps one.
static KEPT: OnceLock<Logbook> = OnceLock::new();

pub struct Logbook {
    path: PathBuf,
    page: Mutex<Page>,
}

struct Page {
    file: File,
    /// How many bytes may still be written.
    room: usize,
}

impl Logbook {
    /// Opens `NAME.log` in `directory`. The one of the run before stays as
    /// `NAME.old.log`: whoever starts the program again after a crash has
    /// not lost what it said.
    fn open(directory: &Path, name: &str, room: usize) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let path = directory.join(format!("{name}.log"));
        // If there was none, or it cannot be moved, this run goes on in
        // the file that is there.
        let _ = std::fs::rename(&path, directory.join(format!("{name}.old.log")));
        let mut options = OpenOptions::new();
        // Windows lets a file be moved from under a program that writes to
        // it, unless that says otherwise: a program that is started twice
        // would take the first one's logbook away, and then its place.
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, READ | WRITE);
        let file = options.create(true).append(true).open(&path)?;
        let page = Mutex::new(Page { file, room });
        Ok(Self { path, page })
    }

    /// Writes `text`, with the time in front of each line.
    fn write(&self, text: &str) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let time = time(now.unwrap_or_default());
        // A thread that crashed while it wrote has left at most half a line.
        let mut page = self.page.lock().unwrap_or_else(PoisonError::into_inner);
        for line in text.lines() {
            if page.room == 0 {
                return;
            }
            let line = format!("{time} {line}\n");
            let line = if line.len() <= page.room {
                page.room -= line.len();
                line
            } else {
                page.room = 0;
                format!("{time} {FULL}\n")
            };
            // Each line at once: a crash can come right after it. If the
            // disk is full there is nowhere left to say so.
            let _ = page.file.write_all(line.as_bytes());
        }
    }
}

/// The time as `2026-12-28 05:33:20Z`, from what has passed since 1970: in
/// world time, which needs no question to the system.
fn time(since: Duration) -> String {
    let seconds = since.as_secs();
    let (days, seconds) = (seconds / 86_400, seconds % 86_400);
    // Counted in years that begin with March, so that the day a leap year
    // has more is the last one, and from the year 0, in which the pattern
    // of 400 years begins.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = era * 400 + year + next;
    let (hour, minute, second) = (seconds / 3_600, seconds / 60 % 60, seconds % 60);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}Z")
}

/// Begins the logbook `name` of this process in `directory`, if there is
/// one, with `facts` about the start. From here on it gets what the
/// libraries warn about, and where the program crashed if it does.
///
/// A logbook that cannot be opened is done without: the program is of use
/// without it, and there is nowhere to say so.
pub fn keep(directory: Option<PathBuf>, name: &str, facts: &str) {
    let book = directory.and_then(|directory| Logbook::open(&directory, name, ROOM).ok());
    if book.is_none_or(|book| KEPT.set(book).is_err()) {
        return;
    }
    note(facts);
    // Nothing else in the program takes the warnings, so nothing refuses.
    let _ = log::set_logger(&Warnings);
    log::set_max_level(log::LevelFilter::Warn);
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |crash| {
        note(&crash.to_string());
        usual(crash);
    }));
}

/// Writes `text` into the logbook, if this process keeps one.
pub fn note(text: &str) {
    if let Some(book) = KEPT.get() {
        book.write(text);
    }
}

/// The file of the logbook, if this process keeps one.
pub fn file() -> Option<&'static Path> {
    KEPT.get().map(|book| book.path.as_path())
}

/// What complaints are written with: into the logbook if this process
/// keeps one, else to the error output.
pub fn pen() -> Box<dyn Write> {
    match KEPT.get() {
        Some(book) => Box::new(Pen {
            book,
            line: Vec::new(),
        }),
        None => Box::new(io::stderr()),
    }
}

/// Writes whole lines into a logbook, however they arrive.
struct Pen<'a> {
    book: &'a Logbook,
    line: Vec<u8>,
}

impl Write for Pen<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.line.extend(bytes);
        if let Some(end) = self.line.iter().rposition(|&byte| byte == b'\n') {
            let rest = self.line.split_off(end + 1);
            let lines = std::mem::replace(&mut self.line, rest);
            self.book.write(&String::from_utf8_lossy(&lines));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Takes what the libraries warn about.
struct Warnings;

impl log::Log for Warnings {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            note(&warning(record));
        }
    }

    fn flush(&self) {}
}

/// A warning of a library in one line, with which library it is from.
fn warning(record: &log::Record<'_>) -> String {
    let level = record.level().as_str().to_lowercase();
    let words = record.args().to_string().replace('\n', " ");
    format!("{level} from {}: {words}", record.target())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use deinklang_engine::identity::ID;
    use deinklang_service::audio::Scripted;
    use deinklang_service::config::Config;
    use deinklang_service::proto::AudioState;
    use deinklang_text::{Language, Message, Texts};

    use super::*;
    use crate::app::furnished;
    use crate::line::local;
    use crate::native::Logs;

    /// A directory of its own for one test, removed at the end.
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Self {
            let name = format!("{ID}-logbook-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }

        /// The lines of a file without the time in front of each.
        fn lines(&self, name: &str) -> Vec<String> {
            let text = std::fs::read_to_string(self.0.join(name)).unwrap();
            text.lines()
                .map(|line| {
                    let (time, rest) = line.split_at("2026-12-28 05:33:20Z ".len());
                    assert!(time.starts_with("20") && time.ends_with("Z "), "{line}");
                    rest.to_owned()
                })
                .collect()
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_time_is_that_of_the_calendar() {
        for (seconds, expected) in [
            (0, "1970-01-01 00:00:00Z"),
            (951_782_399, "2000-02-28 23:59:59Z"),
            (951_782_400, "2000-02-29 00:00:00Z"),
            (951_868_800, "2000-03-01 00:00:00Z"),
            (1_798_435_200, "2026-12-28 05:20:00Z"),
            (1_798_761_599, "2026-12-31 23:59:59Z"),
            (1_798_761_600, "2027-01-01 00:00:00Z"),
            (4_107_542_400, "2100-03-01 00:00:00Z"),
        ] {
            assert_eq!(time(Duration::from_secs(seconds)), expected);
        }
    }

    #[test]
    fn the_logbook_of_the_run_before_is_kept_and_no_older_one() {
        let sandbox = Sandbox::new("before");
        for run in ["first", "second", "third"] {
            let book = Logbook::open(&sandbox.0, "window", ROOM).unwrap();
            assert_eq!(book.path, sandbox.0.join("window.log"));
            book.write(run);
        }
        assert_eq!(sandbox.lines("window.log"), ["third"]);
        assert_eq!(sandbox.lines("window.old.log"), ["second"]);
        assert_eq!(std::fs::read_dir(&sandbox.0).unwrap().count(), 2);
        // Where no directory can be made there is no logbook.
        let file = sandbox.0.join("window.log");
        assert!(Logbook::open(&file, "window", ROOM).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_program_that_is_started_twice_leaves_the_first_its_logbook() {
        let sandbox = Sandbox::new("twice");
        let first = Logbook::open(&sandbox.0, "window", ROOM).unwrap();
        first.write("one");
        let second = Logbook::open(&sandbox.0, "window", ROOM).unwrap();
        second.write("two");
        first.write("three");
        assert_eq!(sandbox.lines("window.log"), ["one", "two", "three"]);
    }

    #[test]
    fn a_logbook_that_is_full_says_so_once_and_grows_no_further() {
        let sandbox = Sandbox::new("full");
        let book = Logbook::open(&sandbox.0, "window", 100).unwrap();
        for _ in 0..50 {
            book.write("the same warning\nin every frame");
        }
        let lines = sandbox.lines("window.log");
        assert_eq!(lines, ["the same warning", "in every frame", FULL]);
    }

    #[test]
    fn what_is_written_in_pieces_arrives_in_lines() {
        let sandbox = Sandbox::new("pieces");
        let book = Logbook::open(&sandbox.0, "window", ROOM).unwrap();
        let mut pen = Pen {
            book: &book,
            line: Vec::new(),
        };
        let (program, problem) = ("deinklang", "zu spät");
        writeln!(pen, "{program}: {problem}").unwrap();
        write!(pen, "one\ntwo\nthr").unwrap();
        pen.flush().unwrap();
        assert_eq!(
            sandbox.lines("window.log"),
            ["deinklang: zu spät", "one", "two"]
        );
        writeln!(pen, "ee").unwrap();
        assert_eq!(sandbox.lines("window.log")[3..], ["three"]);
    }

    #[test]
    fn a_warning_names_the_library_and_takes_one_line() {
        let record = log::Record::builder()
            .level(log::Level::Error)
            .target("wgpu_hal::dx12")
            .args(format_args!("device lost\nreason 7"))
            .build();
        assert_eq!(
            warning(&record),
            "error from wgpu_hal::dx12: device lost reason 7"
        );
        let level = |level| log::Metadata::builder().level(level).build();
        use log::Log as _;
        assert!(Warnings.enabled(&level(log::Level::Warn)));
        assert!(!Warnings.enabled(&level(log::Level::Info)));
    }

    /// Names the directory of the logbook to the process that keeps it.
    const DIRECTORY_VARIABLE: &str = "DEINKLANG_TEST_LOGBOOK";
    const CRASH: &str = "this crash is part of a test";

    /// What a process keeps is for all of its threads, and here those are
    /// other tests: they open windows and crash on purpose as well. So the
    /// process that keeps a logbook is another one, with nothing else in
    /// it, and every line is known.
    #[test]
    fn a_process_that_keeps_a_logbook_writes_its_warnings_and_crashes_there() {
        let sandbox = Sandbox::new("kept");
        let keeper = "logbook::tests::the_process_that_keeps_a_logbook";
        let ended = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", keeper, "--nocapture"])
            .env(DIRECTORY_VARIABLE, &sandbox.0)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&ended.stderr);
        assert!(ended.status.success(), "{errors}");
        // A name that no test has any more is no failure over there.
        let ran = String::from_utf8_lossy(&ended.stdout);
        assert!(ran.contains("1 passed"), "{keeper} did not run: {ran}");

        let mut lines = sandbox.lines("window.log");
        let place = lines.remove(4);
        assert!(place.starts_with("panicked at "), "{place}");
        assert!(place.contains("logbook.rs:"), "{place}");
        let lost = Texts::new(Language::En).say(Message::NotHandedOver);
        let expected = [
            "Deinklang 1",
            "on a system",
            "a complaint",
            "warn from a_library: careful",
            CRASH,
            "Graphics: unknown",
            &format!("{ID}: {lost}"),
        ];
        assert_eq!(lines, expected);

        // Without a logbook complaints go to the error output, and whoever
        // reads that still finds the crash there.
        assert!(errors.contains("an early complaint\n"), "{errors}");
        assert!(errors.contains(CRASH), "{errors}");
        assert!(!errors.contains("a complaint"), "{errors}");
        assert!(!errors.contains("nobody hears this"), "{errors}");
    }

    /// Does nothing as a test of its own; started by the test above, it is
    /// the one that touches what the process keeps.
    #[test]
    fn the_process_that_keeps_a_logbook() {
        let Some(directory) = std::env::var_os(DIRECTORY_VARIABLE).map(PathBuf::from) else {
            return;
        };
        assert_eq!(file(), None);
        note("nobody hears this");
        keep(None, "window", "no place");
        assert_eq!(file(), None);
        writeln!(pen(), "an early complaint").unwrap();

        keep(
            Some(directory.clone()),
            "window",
            "Deinklang 1\non a system",
        );
        assert_eq!(file(), Some(directory.join("window.log").as_path()));
        writeln!(pen(), "a complaint").unwrap();
        log::warn!(target: "a_library", "careful");
        log::info!(target: "a_library", "nothing of note");
        // A library may also hand it over without having asked.
        let unasked = log::Record::builder()
            .level(log::Level::Info)
            .args(format_args!("nothing of note"))
            .build();
        log::logger().log(&unasked);
        let crash = std::thread::spawn(|| panic!("{CRASH}"));
        assert!(crash.join().is_err());

        // The window says there what draws it, and what is lost as it goes.
        let context = eframe::egui::Context::default();
        let context = eframe::CreationContext::_new_kittest(context);
        let audio = Scripted::new(AudioState::Running);
        let config = Config::default();
        let line = local(|_| audio, &config, None, &[]);
        let furnished = furnished(&context, |_| Box::new(line));
        let mut window = furnished.window(config, None, None, Vec::new());
        // The settings lead to the folder where the system can show it.
        let folder = window.logs.as_ref().map(Logs::folder);
        assert_eq!(folder, cfg!(windows).then_some(directory.as_path()));
        window.left_behind = true;
        eframe::App::on_exit(&mut window);
        log::logger().flush();
        // There is one for each process.
        keep(Some(directory), "service", "another");
    }
}
