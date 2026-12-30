//! How far the setup is, for whoever cannot see its window: the file
//! `progress.toml` next to the backup, which every user may read and only
//! administrators may write.
//!
//! ```toml
//! process = 4711      # the setup that writes this
//! beat = 12           # goes up at least once a second while it works
//! stage = "trying"
//! n = 2               # with this stage only: the second of four ways
//! of = 4
//! ```
//!
//! The stage is `putting-back` from where the job goes back, or begins to
//! remove, until it is done: while everything it changed is taken back, and
//! while the older effect is put back and tested again. The other stages do not
//! mean that the microphone is untouched. An update takes the older effect off
//! while it is still `preparing` (`testing`, if it tested that one first), as
//! an installation does with what an unfinished one left. And what a way that
//! failed has changed is undone while it is still `testing`, before the next.
//!
//! The file goes when the work is done. One that is there and does not change
//! was left by a setup that was ended, so what tells is the beat. (Not the
//! time of the file: Windows may bring that up to date only when the file is
//! closed.) Two go by it, both with [`read`]: whoever started the setup
//! ([`crate::helper`]), and the audio side of the service, which tells an
//! installation that is being changed from one that was left behind
//! (`installation.rs` in `deinklang-effect`).
//!
//! It is always the same length, so that a single write puts the new text in
//! the place of the whole old one. Whoever reads takes anything that is not
//! understood for no news at all, which is why the format has no number.

use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use deinklang_service::attach::Stage;
use serde::{Deserialize, Serialize};

/// How often the beat goes up without anything else to tell.
pub const BEAT: Duration = Duration::from_secs(1);

/// How long the file is. The longest text takes less than half of it.
const LENGTH: usize = 256;

/// More ways than any platform has. A larger number was not written by the
/// setup.
const MOST: u32 = 99;

#[derive(Serialize, Deserialize)]
struct Written {
    process: u32,
    beat: u32,
    stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    n: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<u32>,
}

/// What the file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub process: u32,
    pub beat: u32,
    pub stage: Stage,
}

impl Seen {
    fn text(&self) -> String {
        let (stage, way) = match self.stage {
            // Asking is over once the setup runs, so it never says that.
            Stage::Asking | Stage::Preparing => ("preparing", None),
            Stage::Trying { n, of } => ("trying", Some((n, of))),
            Stage::Testing => ("testing", None),
            Stage::PuttingBack => ("putting-back", None),
        };
        let written = Written {
            process: self.process,
            beat: self.beat,
            stage: stage.to_owned(),
            n: way.map(|(n, _)| n),
            of: way.map(|(_, of)| of),
        };
        let text = toml::to_string(&written).expect("numbers and a word are TOML");
        format!("{text:<LENGTH$}")
    }

    fn parse(text: &str) -> Option<Self> {
        let written: Written = toml::from_str(text).ok()?;
        let stage = match (written.stage.as_str(), written.n, written.of) {
            ("preparing", ..) => Stage::Preparing,
            ("trying", Some(n), Some(of)) if (1..=of).contains(&n) && of <= MOST => {
                Stage::Trying { n, of }
            }
            ("testing", ..) => Stage::Testing,
            ("putting-back", ..) => Stage::PuttingBack,
            _ => return None,
        };
        Some(Self {
            process: written.process,
            beat: written.beat,
            stage,
        })
    }
}

/// What the file at `path` says; none if there is none, or if it is not one
/// the setup has written. Whose file it is has to be looked at before
/// (`mapping::verify_file` in `deinklang-windows`) where that matters.
pub fn read(path: &Path) -> Option<Seen> {
    let mut text = String::new();
    // One byte more shows that it is longer than it can be.
    let mut start = File::open(path).ok()?.take(LENGTH as u64 + 1);
    start.read_to_string(&mut text).ok()?;
    (text.len() <= LENGTH).then(|| Seen::parse(&text))?
}

struct Sheet {
    file: File,
    now: Seen,
}

impl Sheet {
    fn write(&mut self) -> io::Result<()> {
        self.now.beat = self.now.beat.wrapping_add(1);
        self.file.rewind()?;
        self.file.write_all(self.now.text().as_bytes())
    }
}

/// Keeps the file up to date while the setup works, and removes it when
/// dropped.
pub struct Progress {
    path: PathBuf,
    sheet: Arc<Mutex<Sheet>>,
    /// Dropped to end the thread.
    working: Option<Sender<()>>,
    beating: Option<JoinHandle<()>>,
}

fn open(sheet: &Mutex<Sheet>) -> MutexGuard<'_, Sheet> {
    // Whatever went wrong on the other thread, the next write is whole.
    sheet.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Progress {
    /// Begins the file at `path`, for this process. From here on nothing
    /// depends on it: what cannot be written later is left out.
    pub fn begin(path: &Path, beat: Duration) -> io::Result<Self> {
        let mut sheet = Sheet {
            file: File::create(path)?,
            now: Seen {
                process: std::process::id(),
                beat: 0,
                stage: Stage::Preparing,
            },
        };
        sheet.write()?;
        let sheet = Arc::new(Mutex::new(sheet));
        let (working, ended) = channel();
        let shared = sheet.clone();
        let beating = std::thread::Builder::new().spawn(move || {
            while ended.recv_timeout(beat) == Err(RecvTimeoutError::Timeout) {
                let _ = open(&shared).write();
            }
        })?;
        Ok(Self {
            path: path.to_owned(),
            sheet,
            working: Some(working),
            beating: Some(beating),
        })
    }

    pub fn stage(&self, stage: Stage) {
        let mut sheet = open(&self.sheet);
        sheet.now.stage = stage;
        let _ = sheet.write();
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.working = None;
        if let Some(beating) = self.beating.take() {
            let _ = beating.join();
        }
        // If it stays, it does not change any more, which says the same.
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::Scratch;
    use std::time::Instant;

    const NEVER: Duration = Duration::from_secs(3600);

    #[test]
    fn whoever_reads_sees_every_stage_of_this_very_setup() {
        let scratch = Scratch::new();
        let path = scratch.0.join("progress.toml");
        // What a setup that was ended has left, longer than any of ours.
        std::fs::write(&path, "x".repeat(3 * LENGTH)).unwrap();
        let progress = Progress::begin(&path, NEVER).unwrap();
        let begun = read(&path).unwrap();
        assert_eq!(begun.process, std::process::id());
        assert_eq!(begun.stage, Stage::Preparing);
        let mut before = begun.beat;
        for stage in [
            Stage::Trying { n: 1, of: 4 },
            Stage::Testing,
            Stage::Trying { n: 99, of: 99 },
            Stage::PuttingBack,
            Stage::Preparing,
        ] {
            progress.stage(stage);
            let seen = read(&path).unwrap();
            assert_eq!(seen.stage, stage);
            assert_ne!(seen.beat, before, "{stage:?}");
            before = seen.beat;
        }
        drop(progress);
        assert!(!path.exists(), "nothing says that the setup still works");
    }

    #[test]
    fn the_beat_goes_on_while_a_stage_takes_its_time() {
        let scratch = Scratch::new();
        let path = scratch.0.join("progress.toml");
        let progress = Progress::begin(&path, Duration::from_millis(1)).unwrap();
        progress.stage(Stage::Testing);
        let first = read(&path).unwrap();
        let begun = Instant::now();
        // It may be read in the middle of a write, and says nothing then.
        while read(&path).is_none_or(|seen| seen.beat == first.beat) {
            assert!(begun.elapsed() < Duration::from_secs(60), "no beat");
            std::thread::yield_now();
        }
        drop(progress);
        assert!(!path.exists());
    }

    #[test]
    fn the_longest_text_fits_and_every_text_is_as_long() {
        let far = Seen {
            process: u32::MAX,
            beat: u32::MAX,
            stage: Stage::Trying {
                n: u32::MAX,
                of: u32::MAX,
            },
        };
        assert_eq!(far.text().len(), LENGTH);
        assert!(far.text().trim_end().len() <= LENGTH / 2);
        let asking = Seen {
            stage: Stage::Asking,
            ..far
        };
        assert_eq!(asking.text().len(), LENGTH);
        let read = Seen::parse(&asking.text()).unwrap();
        assert_eq!(read.stage, Stage::Preparing);
    }

    #[test]
    fn what_the_setup_did_not_write_is_no_news() {
        let scratch = Scratch::new();
        let path = scratch.0.join("progress.toml");
        assert_eq!(read(&path), None, "nothing there");
        let good = "process = 1\nbeat = 2\nstage = \"testing\"\n";
        std::fs::write(&path, good).unwrap();
        assert!(read(&path).is_some());
        let trying = |n: i64, of: i64| {
            format!("process = 1\nbeat = 2\nstage = \"trying\"\nn = {n}\nof = {of}\n")
        };
        assert!(Seen::parse(&trying(4, 4)).is_some());
        for wrong in [
            String::new(),
            "process = 1\nbeat = 2\n".to_owned(),
            good.replace("testing", "cooking"),
            good.replace("testing", "trying"),
            good.replace("process = 1", "process = -1"),
            trying(0, 4),
            trying(5, 4),
            trying(1, 100),
            trying(1, -1),
            // Good, but longer than it can be.
            format!("{good}{}", " ".repeat(LENGTH)),
            format!("{good}{}", "#".repeat(1 << 20)),
        ] {
            std::fs::write(&path, &wrong).unwrap();
            assert_eq!(read(&path), None, "{}", &wrong[..wrong.len().min(80)]);
        }
        std::fs::write(&path, [good.as_bytes(), b"# \xFF"].concat()).unwrap();
        assert_eq!(read(&path), None, "no text");
    }

    #[test]
    fn a_place_that_cannot_be_written_is_said_and_no_reason_to_panic() {
        let scratch = Scratch::new();
        assert!(Progress::begin(&scratch.0, NEVER).is_err());
    }
}
