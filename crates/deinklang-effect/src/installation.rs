//! What is installed, from the backup the setup keeps
//! ([`deinklang_apo_setup::journal`]). Every user who is logged on may read
//! that file, and only the setup writes it: one that somebody else can have
//! put there is not believed ([`Place`]).
//!
//! It names a slot only while an installation is whole, so one without a slot
//! is being changed or was left behind. The two are told apart by whether
//! anything has moved lately: the backup itself, or the beat of a setup at work
//! ([`deinklang_apo_setup::progress`]). No lock and no process is asked for
//! that.

use std::io;
use std::time::{Duration, SystemTime};

use deinklang_apo_setup::journal::{self, Backup, Journal};
use deinklang_apo_setup::place::Place;
use deinklang_apo_setup::plan::Slot;
use deinklang_apo_setup::progress::Seen;
use deinklang_apo_setup::replace::{self, PROGRAM};
use deinklang_apo_setup::selftest::Reaches;
use deinklang_apo_setup::shared_block::Installation as Kind;
use deinklang_engine::InputDevice;
use deinklang_service::attach::{Reach, Stage};
use deinklang_service::proto::Unread;
use deinklang_windows::identity::block_version;

/// How long a setup may be silent and still count as working. Also how long
/// after the beginning nothing is concluded from its silence.
pub const SETUP_PATIENCE: Duration = Duration::from_secs(5);

/// An installation that is whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Whole {
    /// The microphone, as the audio API names it.
    pub endpoint: String,
    /// What it was called when the effect was attached to it.
    pub name: String,
    /// None if it is a slot this version does not know.
    pub slot: Option<Slot>,
    /// The build of the effect, as the setup spells it. The first
    /// installations did not say.
    pub build: Option<String>,
    /// The version of the shared block it works with.
    pub block: Option<u32>,
    /// For which kinds of stream it was seen to run, if that was tested.
    pub reaches: Option<Reaches>,
    /// Whether a newer version of this program has made it
    /// ([`replace::newer_than`]).
    pub newer: bool,
}

impl Whole {
    fn of(backup: &Backup, slot: &str) -> Self {
        Self {
            endpoint: backup.endpoint.clone(),
            name: backup.endpoint_name.clone(),
            slot: Slot::from_name(slot),
            build: backup.build.clone(),
            block: block_version(backup.block_file()),
            reaches: backup.reaches,
            newer: replace::newer_than(backup, PROGRAM).is_some(),
        }
    }

    /// Whether every program gets the processed voice, as far as that was
    /// tested.
    pub fn reach(&self) -> Reach {
        self.reaches
            .map_or(Reach::NotEvery, |reaches| reaches.reach())
    }
}

/// What the backup says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installation {
    /// Nothing is installed.
    Nothing,
    Whole(Whole),
    /// A setup is at work, or it is too early to say that none is.
    Changing,
    /// An installation or a removal that did not get to its end.
    Unfinished {
        /// Whether the installation that was to be replaced is kept, so that
        /// the setup can bring it back.
        older_kept: bool,
        /// Whether a newer version of this program was at it: the setup of this
        /// one leaves alone what it finds then.
        newer: bool,
    },
    /// The backup is damaged, was written by a newer version, cannot be opened,
    /// or need not be the setup's.
    Unreadable(Unread),
}

/// What tells one state of a file from another without opening it.
type Stamp = (Option<SystemTime>, u64);

/// None if there is no backup. Fails if it need not be the setup's, or cannot be
/// looked at.
fn stamp(place: &Place) -> io::Result<Option<Stamp>> {
    let file = place.backup_metadata()?;
    Ok(file.map(|file| (file.modified().ok(), file.len())))
}

/// Whether Windows itself has refused to open something, which it also does for
/// a moment while a file is being removed or replaced. When [`Place`] refuses
/// something, it has seen that this is not the setup's.
fn refused_by_the_system(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied && journal::is_the_system_s(error)
}

/// What the backup said.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    kind: Kind,
    /// The microphone, by the name it had then.
    microphone: Option<InputDevice>,
    /// What it says of an installation that is whole.
    whole: Option<Whole>,
    older_kept: bool,
    newer: bool,
    /// Why it cannot be read, if it cannot.
    unread: Unread,
}

/// Follows the backup. To be asked every half a second or so.
pub struct Records {
    place: Place,
    /// What the backup looked like the last time.
    stamp: Option<Stamp>,
    /// Whether what was read is certain to belong to that.
    settled: bool,
    /// The last word of a setup on how far it is. Not the date of its file:
    /// Windows may bring that up to date only when the setup closes it.
    seen: Option<Seen>,
    /// When that was last seen to go on from what it was before. The first
    /// word that is found says nothing: it may have been left behind.
    beat_at: Option<Duration>,
    /// Since when Windows has refused every look at the backup.
    refused_since: Option<Duration>,
    /// When either of the two last changed, or this began.
    moved_at: Option<Duration>,
    /// What the backup said, once it could be read.
    known: Option<Known>,
    changes: u32,
}

impl Records {
    /// `place` is the directory below `%ProgramData%`.
    pub fn new(place: Place) -> Self {
        Self {
            place,
            stamp: None,
            settled: false,
            seen: None,
            beat_at: None,
            refused_since: None,
            moved_at: None,
            known: None,
            changes: 0,
        }
    }

    /// What is installed, at `now` on any steady clock.
    pub fn look(&mut self, now: Duration) -> Installation {
        self.look_with(now, Place::load_backup)
    }

    /// Goes up whenever the backup has changed, also if it says the same
    /// again: then something was installed anew, and whatever was open on the
    /// installation before belongs to files that may be gone.
    pub fn changes(&self) -> u32 {
        self.changes
    }

    fn look_with(
        &mut self,
        now: Duration,
        load: impl Fn(&Place) -> io::Result<Option<Journal>>,
    ) -> Installation {
        let backup = match stamp(&self.place) {
            Ok(stamp) => std::mem::replace(&mut self.stamp, stamp) != stamp,
            // That says nothing of a change, and the reading says why.
            Err(_) => {
                self.settled = false;
                false
            }
        };
        // No news is no change: the file may be gone, or be read in the middle
        // of a write.
        let seen = self.place.read_progress().or(self.seen);
        let beats = seen != self.seen;
        if beats && self.seen.is_some() {
            self.beat_at = Some(now);
        }
        self.seen = seen;
        if self.moved_at.is_none() || backup || beats {
            self.moved_at = Some(now);
        }
        if backup || !self.settled {
            // Once more the next time: the file may have been replaced between
            // the look at it and the reading, or twice within one step of the
            // clock that files are dated by.
            self.settled = !backup;
            let loaded = load(&self.place);
            self.read(now, backup, loaded);
        }
        let quiet = now.saturating_sub(self.moved_at.unwrap_or(now)) >= SETUP_PATIENCE;
        let Some(known) = &self.known else {
            // Another program keeps it closed and nothing is known from
            // before: that may be over in a moment, or never.
            return if quiet {
                Installation::Unreadable(Unread::InUse)
            } else {
                Installation::Changing
            };
        };
        match (known.kind, &known.whole) {
            (Kind::Whole, Some(whole)) => Installation::Whole(whole.clone()),
            // What the setup keeps the file for then is no installation.
            (Kind::Nothing | Kind::FormatsKept, _) => Installation::Nothing,
            (Kind::Unfinished, _) if !quiet => Installation::Changing,
            (Kind::Unfinished, _) => Installation::Unfinished {
                older_kept: known.older_kept,
                newer: known.newer,
            },
            _ => Installation::Unreadable(known.unread),
        }
    }

    /// How far the setup is that is at work at `now`, whoever began it and
    /// whatever it does, if one is seen to be. To be asked after
    /// [`Self::look`].
    pub fn at_work(&self, now: Duration) -> Option<Stage> {
        let beat_at = self.beat_at?;
        let seen = self
            .seen
            .filter(|_| now.saturating_sub(beat_at) < SETUP_PATIENCE)?;
        Some(seen.stage)
    }

    /// The microphone the backup names, whether the installation is whole or
    /// not, by the name it had when the effect was attached to it. To be asked
    /// after [`Self::look`].
    pub fn microphone(&self) -> Option<InputDevice> {
        self.known.as_ref()?.microphone.clone()
    }

    /// Whether Windows refuses the backup, and has not done so for so long that it
    /// has to be taken for an answer.
    fn may_be_over_in_a_moment(&mut self, now: Duration, error: Option<&io::Error>) -> bool {
        if !error.is_some_and(refused_by_the_system) {
            self.refused_since = None;
            return false;
        }
        now.saturating_sub(*self.refused_since.get_or_insert(now)) < SETUP_PATIENCE
    }

    fn read(&mut self, now: Duration, changed: bool, loaded: io::Result<Option<Journal>>) {
        // One that was read is damaged or newer until it changes. Whatever kept
        // it, or the copy of a damaged one, from being read can end without a
        // trace in its date.
        if let Err(error) = &loaded
            && !matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::Unsupported
            )
        {
            self.settled = false;
        }
        let kind = Kind::of(&loaded);
        let refused = self.may_be_over_in_a_moment(now, loaded.as_ref().err());
        if refused || kind == Kind::InUse {
            // What was known holds until it can be read again.
            self.changes = self.changes.wrapping_add(u32::from(changed));
            return;
        }
        let unread = match &loaded {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => Unread::Newer,
            // As the look at whose it is says it ([`Place`]).
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Unread::Foreign,
            _ => Unread::Damaged,
        };
        let backup = loaded.ok().flatten().map(|journal| journal.backup);
        let known = Some(Known {
            kind,
            microphone: backup.as_ref().map(|backup| InputDevice {
                id: backup.endpoint.clone(),
                name: backup.endpoint_name.clone(),
            }),
            whole: backup.as_ref().and_then(|backup| {
                let slot = backup.slot.as_deref()?;
                Some(Whole::of(backup, slot))
            }),
            older_kept: backup.as_ref().is_some_and(Backup::keeps_older),
            newer: backup
                .as_ref()
                .is_some_and(|backup| replace::newer_than(backup, PROGRAM).is_some()),
            unread,
        });
        if changed || self.known != known {
            self.changes = self.changes.wrapping_add(1);
        }
        self.known = known;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;
    use std::fs::File;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    use deinklang_apo_setup::journal::{BACKUP_FILE, PROGRESS_FILE, Previous};
    use deinklang_apo_setup::progress::{self, Progress};
    use deinklang_apo_setup::selftest::Reached;
    use deinklang_windows::block::VERSION;
    use deinklang_windows::identity::BLOCK_FILE;
    use deinklang_windows::trust::{self, Found, Owner};

    use super::*;
    use crate::scripted::ENDPOINT;

    /// With no earlier installation that the setup could bring back.
    const LEFT_BEHIND: Installation = Installation::Unfinished {
        older_kept: false,
        newer: false,
    };

    /// A directory in which everything counts as the setup's, whoever runs
    /// the tests.
    pub(crate) fn anybody_s(directory: PathBuf) -> Place {
        Place::new(directory, |path, _| Ok(path.exists()))
    }

    /// The setup's directory, for one test.
    pub(crate) struct Directory(pub(crate) PathBuf);

    impl Directory {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!(
                "deinklang-effect-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub(crate) fn place(&self) -> Place {
            anybody_s(self.0.clone())
        }

        /// The same, with an eye on whose things are: those with a
        /// [`mark`] are somebody else's.
        fn watched(&self) -> Place {
            Place::new(self.0.clone(), |path, _| match mark(path).exists() {
                true => Err(io::ErrorKind::PermissionDenied.into()),
                false => Ok(path.exists()),
            })
        }

        fn backup(&self) -> PathBuf {
            self.0.join(BACKUP_FILE)
        }

        /// The backup of an installation, whole or not.
        pub(crate) fn install(&self, slot: Option<&str>) -> Journal {
            let mut journal = Journal::create(&self.backup(), ENDPOINT, "Scarlett", None).unwrap();
            journal.backup.slot = slot.map(str::to_owned);
            journal.backup.build = Some("00000000000000ab".to_owned());
            journal.backup.reaches = Some(EVERY);
            journal.save().unwrap();
            journal
        }

        /// Saves the backup as a setup does that comes later: with a later
        /// date. A test is quick enough to write twice within one step of the
        /// clock that files are dated by, and at the same length nothing would
        /// tell the two apart. The product reads once more half a second after
        /// a change for that, which is over by the time such a setup comes.
        pub(crate) fn save_later(&self, journal: &mut Journal) {
            let before = std::fs::metadata(self.backup()).unwrap();
            let later = before.modified().unwrap() + Duration::from_secs(1);
            journal.save().unwrap();
            let file = File::options().write(true).open(self.backup()).unwrap();
            file.set_modified(later).unwrap();
        }

        fn progress(&self) -> PathBuf {
            self.0.join(PROGRESS_FILE)
        }

        /// A setup at work, as it says so itself, whose beat goes up only
        /// when a test wants it to.
        pub(crate) fn setup(&self) -> Progress {
            Progress::begin(&self.progress(), Duration::from_secs(3600)).unwrap()
        }

        /// Gives its file this date, whatever was written since.
        fn date(&self, seconds: u64) {
            let file = File::options().write(true).open(self.progress()).unwrap();
            let date = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
            file.set_modified(date).unwrap();
        }
    }

    /// The file whose being there says that somebody else made this one.
    fn mark(path: &Path) -> PathBuf {
        path.with_extension("foreign")
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(mark(&self.0));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const EVERY: Reaches = Reaches {
        default: Reached::Ran,
        communications: Reached::Ran,
        raw: Reached::Ran,
        communications_raw: Reached::Ran,
    };

    fn at(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    #[test]
    fn without_a_backup_nothing_is_installed() {
        let directory = Directory::new();
        let mut records = Records::new(directory.place());
        assert_eq!(records.look(at(0.0)), Installation::Nothing);
        assert_eq!(records.look(at(100.0)), Installation::Nothing);
        // A copy alone means nothing.
        std::fs::write(directory.0.join("backup.toml.old"), "x").unwrap();
        assert_eq!(records.look(at(101.0)), Installation::Nothing);
        // Nor is there a directory before the first installation.
        let mut records = Records::new(anybody_s(directory.0.join("missing")));
        assert_eq!(records.look(at(0.0)), Installation::Nothing);
    }

    #[test]
    fn an_installation_that_is_whole_says_what_it_is() {
        let directory = Directory::new();
        let mut journal = directory.install(Some("efx"));
        let mut records = Records::new(directory.place());
        let whole = Whole {
            endpoint: ENDPOINT.to_owned(),
            name: "Scarlett".to_owned(),
            slot: Some(Slot::Endpoint),
            build: Some("00000000000000ab".to_owned()),
            block: Some(VERSION),
            reaches: Some(EVERY),
            newer: false,
        };
        assert_eq!(whole.reach(), Reach::Every);
        assert_eq!(records.look(at(0.0)), Installation::Whole(whole.clone()));

        // One of the first ones, and a slot of a later version.
        journal.backup.slot = Some("xfx".to_owned());
        journal.backup.build = None;
        journal.backup.block = None;
        journal.backup.reaches = None;
        journal.save().unwrap();
        let whole = Whole {
            slot: None,
            build: None,
            block: Some(1),
            reaches: None,
            ..whole
        };
        assert_eq!(whole.reach(), Reach::NotEvery, "nobody has tested it");
        records.look(at(1.0));
        assert_eq!(records.look(at(2.0)), Installation::Whole(whole));
    }

    /// An installation that is being replaced.
    fn older() -> Previous {
        Previous {
            endpoint: ENDPOINT.to_owned(),
            endpoint_name: "Scarlett".to_owned(),
            slot: "efx".to_owned(),
            library: None,
            build: None,
            program: None,
            block: BLOCK_FILE.to_owned(),
            mode: None,
            unsigned: false,
            reaches: None,
        }
    }

    #[test]
    fn a_replacement_at_work_is_not_said_to_be_left_half_done() {
        let directory = Directory::new();
        let mut journal = directory.install(None);
        journal.backup.previous = Some(older());
        journal.save().unwrap();
        let mut records = Records::new(directory.place());
        records.look(at(0.0));
        // The backup stays as it is while one way after the other is tested,
        // and while the older one is put back.
        let setup = directory.setup();
        for second in 1..=30 {
            setup.stage(match second {
                1..=20 => Stage::Testing,
                _ => Stage::PuttingBack,
            });
            let now = at(f64::from(second));
            assert_eq!(records.look(now), Installation::Changing, "{second}");
        }
        // Ended in the middle, it leaves its file behind.
        let left = std::fs::read(directory.progress()).unwrap();
        drop(setup);
        std::fs::write(directory.progress(), left).unwrap();
        assert_eq!(records.look(at(34.9)), Installation::Changing);
        let kept = Installation::Unfinished {
            older_kept: true,
            newer: false,
        };
        assert_eq!(records.look(at(35.0)), kept);
        // The next one brings the older one back.
        journal.backup.previous = None;
        journal.backup.slot = Some("efx".to_owned());
        journal.save().unwrap();
        assert!(matches!(records.look(at(36.0)), Installation::Whole(_)));
    }

    #[test]
    fn a_replacement_that_did_not_finish_says_that_the_older_one_is_kept() {
        let directory = Directory::new();
        let mut journal = directory.install(None);
        journal.backup.previous = Some(older());
        journal.save().unwrap();
        let mut records = Records::new(directory.place());
        assert_eq!(records.look(at(0.0)), Installation::Changing);
        let kept = Installation::Unfinished {
            older_kept: true,
            newer: false,
        };
        assert_eq!(records.look(at(5.0)), kept);
        // It could not be brought back, and is gone.
        journal.backup.previous = None;
        journal.save().unwrap();
        assert_eq!(records.look(at(6.0)), Installation::Changing);
        let gone = Installation::Unfinished {
            older_kept: false,
            newer: false,
        };
        assert_eq!(records.look(at(11.0)), gone);
    }

    #[test]
    fn a_backup_that_is_only_kept_for_the_formats_is_no_installation() {
        let directory = Directory::new();
        let mut journal = directory.install(None);
        journal.keep_for_formats(&[]);
        let mut records = Records::new(directory.place());
        for seconds in [0.0, 1.0, 100.0] {
            assert_eq!(records.look(at(seconds)), Installation::Nothing);
        }
        // A setup that begins with it is one at work.
        let endpoint = journal.backup.endpoint.clone();
        journal.renew(&endpoint, "Microphone", None).unwrap();
        assert_eq!(records.look(at(101.0)), Installation::Changing);
    }

    #[test]
    fn an_installation_that_is_not_whole_is_being_changed_while_the_setup_moves() {
        let directory = Directory::new();
        let mut journal = directory.install(None);
        let mut records = Records::new(directory.place());
        // It may have been left behind long ago, but that is not known yet.
        assert_eq!(records.look(at(10.0)), Installation::Changing);
        assert_eq!(records.look(at(14.9)), Installation::Changing);
        assert_eq!(records.look(at(15.0)), LEFT_BEHIND);
        // The setup begins to beat, and stops. Windows leaves the file's date
        // as it is while the setup has it open.
        let setup = directory.setup();
        for second in 1..=20 {
            // One stage may take that long, as putting an older one back does.
            setup.stage(Stage::PuttingBack);
            let said = progress::read(&directory.progress()).unwrap();
            assert_eq!(said.stage, Stage::PuttingBack);
            directory.date(1000);
            let now = at(20.0 + second as f64);
            assert_eq!(records.look(now), Installation::Changing, "{second}");
        }
        assert_eq!(records.look(at(44.9)), Installation::Changing);
        assert_eq!(records.look(at(45.0)), LEFT_BEHIND);
        // It takes its file away: that is no sign of life. Nor is one that
        // was left behind, whatever its date, or one that makes no sense.
        let left = std::fs::read(directory.progress()).unwrap();
        drop(setup);
        assert!(!directory.progress().exists());
        assert_eq!(records.look(at(46.0)), LEFT_BEHIND);
        for text in [&left[..], b"beat = 1", &left[..]] {
            std::fs::write(directory.progress(), text).unwrap();
            assert_eq!(records.look(at(47.0)), LEFT_BEHIND);
        }
        directory.date(2000);
        assert_eq!(records.look(at(48.0)), LEFT_BEHIND);
        // One from before there was a beat notes its changes.
        journal.backup.previous = None::<Previous>;
        journal.backup.endpoint_name.push_str(" (2nd)");
        journal.save().unwrap();
        assert_eq!(records.look(at(50.0)), Installation::Changing);
        assert_eq!(records.look(at(55.0)), LEFT_BEHIND);
        journal.backup.slot = Some("lfx".to_owned());
        journal.save().unwrap();
        assert!(matches!(records.look(at(56.0)), Installation::Whole(_)));
    }

    #[test]
    fn the_beat_of_a_setup_at_work_is_seen_before_it_is_given_up() {
        // One may be missed, because the file was read in the middle of a
        // write.
        assert!(progress::BEAT * 3 <= SETUP_PATIENCE);
        let directory = Directory::new();
        directory.install(None);
        let mut records = Records::new(directory.place());
        records.look(at(0.0));
        assert_eq!(records.look(at(5.0)), LEFT_BEHIND);
        let _setup = Progress::begin(&directory.progress(), Duration::from_millis(1)).unwrap();
        assert_eq!(records.look(at(10.0)), Installation::Changing);
        let begun = std::time::Instant::now();
        // By itself, with no stage to tell.
        while records.look(at(15.0)) != Installation::Changing {
            assert!(begun.elapsed() < Duration::from_secs(60), "no beat");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_window_opened_while_a_setup_works_shows_how_far_it_is() {
        let directory = Directory::new();
        let mut journal = directory.install(None);
        let setup = directory.setup();
        setup.stage(Stage::Trying { n: 2, of: 4 });
        let mut records = Records::new(directory.place());
        assert_eq!(records.look(at(0.0)), Installation::Changing);
        assert_eq!(records.at_work(at(0.0)), None, "it may be left over");
        setup.stage(Stage::Testing);
        records.look(at(0.5));
        assert_eq!(records.at_work(at(0.5)), Some(Stage::Testing));
        // Nothing new for a while, and then it is over.
        records.look(at(5.4));
        assert_eq!(records.at_work(at(5.4)), Some(Stage::Testing));
        records.look(at(5.5));
        assert_eq!(records.at_work(at(5.5)), None);
        // Whatever is installed: one that starts the sound changes nothing.
        journal.backup.slot = Some("efx".to_owned());
        journal.save().unwrap();
        setup.stage(Stage::Preparing);
        assert!(matches!(records.look(at(9.0)), Installation::Whole(_)));
        assert_eq!(records.at_work(at(9.0)), Some(Stage::Preparing));
    }

    #[test]
    fn a_file_left_behind_by_a_setup_is_no_setup_at_work() {
        let directory = Directory::new();
        directory.install(None);
        let setup = directory.setup();
        let left = std::fs::read(directory.progress()).unwrap();
        drop(setup);
        std::fs::write(directory.progress(), &left).unwrap();
        let mut records = Records::new(directory.place());
        for now in [0.0, 1.0, 4.9] {
            assert_eq!(records.look(at(now)), Installation::Changing);
            assert_eq!(records.at_work(at(now)), None);
        }
        assert_eq!(records.look(at(5.0)), LEFT_BEHIND);
        // The next one begins its file anew, which is empty for a moment.
        std::fs::write(directory.progress(), "").unwrap();
        records.look(at(6.0));
        assert_eq!(records.at_work(at(6.0)), None);
        let setup = directory.setup();
        setup.stage(Stage::Testing);
        records.look(at(7.0));
        assert_eq!(records.at_work(at(7.0)), Some(Stage::Testing));
    }

    #[test]
    fn what_a_newer_setup_left_unfinished_is_called_newer() {
        let of = |ours: Option<&str>, before: Option<&str>, slot: Option<&str>| {
            let directory = Directory::new();
            let mut journal = directory.install(slot);
            journal.backup.program = ours.map(str::to_owned);
            journal.backup.previous = before.map(|before| Previous {
                program: Some(before.to_owned()),
                ..older()
            });
            journal.save().unwrap();
            let mut records = Records::new(directory.place());
            records.look(at(0.0));
            match records.look(at(5.0)) {
                Installation::Unfinished { newer, .. } => newer,
                Installation::Whole(whole) => whole.newer,
                other => panic!("{other:?}"),
            }
        };
        assert!(!of(None, None, None));
        assert!(!of(Some(PROGRAM), Some(PROGRAM), None));
        assert!(of(Some("999.0.0"), None, None));
        assert!(of(Some(PROGRAM), Some("999.0.0"), None));
        assert!(of(Some("999.0.0"), None, Some("efx")));
        assert!(!of(Some(PROGRAM), None, Some("efx")));
    }

    #[test]
    fn a_backup_nobody_can_read_is_said_to_be_that() {
        for (text, why) in [
            ("", Unread::Damaged),
            ("slot = 1", Unread::Damaged),
            ("version = 1\nclosed = true\n", Unread::Damaged),
            ("version = 2", Unread::Newer),
        ] {
            let directory = Directory::new();
            std::fs::write(directory.backup(), text).unwrap();
            let mut records = Records::new(directory.place());
            assert_eq!(
                records.look(at(0.0)),
                Installation::Unreadable(why),
                "at once: {text:?}"
            );
            assert_eq!(records.look(at(9.0)), Installation::Unreadable(why));
        }
        // Every account can make the directory before the setup does, and put
        // anything there.
        let directory = Directory::new();
        directory.install(Some("efx"));
        for file in [BACKUP_FILE, "backup.toml.old"] {
            let path = directory.0.join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            let other = text.replace("{6b4e9d1c", r"..\\{6b4e9d1c").replace('}', "");
            std::fs::write(&path, other).unwrap();
        }
        let mut records = Records::new(directory.place());
        assert_eq!(
            records.look(at(0.0)),
            Installation::Unreadable(Unread::Damaged)
        );
    }

    #[test]
    fn what_somebody_else_can_have_put_there_is_no_installation() {
        let directory = Directory::new();
        directory.install(Some("efx"));
        let copy = directory.0.join("backup.toml.old");
        for foreign in [&directory.0, &directory.backup(), &copy] {
            std::fs::write(mark(foreign), "").unwrap();
            let mut records = Records::new(directory.watched());
            for now in [0.0, 0.5, 9.0] {
                let what = records.look(at(now));
                assert_eq!(
                    what,
                    Installation::Unreadable(Unread::Foreign),
                    "{}",
                    foreign.display()
                );
            }
            // An administrator has put that right.
            std::fs::remove_file(mark(foreign)).unwrap();
            assert!(matches!(records.look(at(10.0)), Installation::Whole(_)));
        }
    }

    #[test]
    fn a_microphone_that_is_only_partly_set_up_is_known_as_well() {
        let directory = Directory::new();
        let mut records = Records::new(directory.place());
        let mut look = |now| {
            records.look(at(now));
            records.microphone()
        };
        assert_eq!(look(0.0), None);
        let mut journal = directory.install(None);
        let scarlett = Some(InputDevice {
            id: ENDPOINT.to_owned(),
            name: "Scarlett".to_owned(),
        });
        assert_eq!(look(9.0), scarlett);
        journal.backup.slot = Some("efx".to_owned());
        journal.save().unwrap();
        assert_eq!(look(10.0), scarlett);
    }

    #[test]
    fn a_beat_that_somebody_else_can_have_written_is_no_setup_at_work() {
        let directory = Directory::new();
        directory.install(None);
        for foreign in [None, Some(&directory.0), Some(&directory.progress())] {
            let setup = directory.setup();
            let mut records = Records::new(directory.watched());
            records.look(at(0.0));
            records.look(at(1.0));
            if let Some(foreign) = foreign {
                std::fs::write(mark(foreign), "").unwrap();
            }
            for second in 2..=7 {
                setup.stage(Stage::Testing);
                records.look(at(f64::from(second)));
            }
            let works = records.look(at(7.0)) == Installation::Changing;
            assert_eq!(works, foreign.is_none(), "{foreign:?}");
            if let Some(foreign) = foreign {
                std::fs::remove_file(mark(foreign)).unwrap();
            }
        }
    }

    #[test]
    fn a_damaged_backup_is_answered_with_its_copy_as_the_setup_does() {
        let directory = Directory::new();
        directory.install(Some("sfx"));
        std::fs::write(directory.backup(), "").unwrap();
        let mut records = Records::new(directory.place());
        assert!(matches!(
            records.look(at(0.0)),
            Installation::Whole(whole) if whole.slot == Some(Slot::Stream)
        ));
    }

    /// Puts something at `path` that the system lets nobody open, which a look
    /// at it does not see.
    fn put_closed(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut closed = File::options();
            closed.write(true).create_new(true).mode(0o0);
            closed.open(path).unwrap();
        }
        // Windows refuses to open a directory as a file with the same error as
        // a file whose access list shuts somebody out.
        #[cfg(windows)]
        std::fs::create_dir(path).unwrap();
        let refused = File::open(path).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_copy_that_cannot_be_read_at_first_is_tried_again() {
        let directory = Directory::new();
        directory.install(Some("sfx"));
        std::fs::write(directory.backup(), "").unwrap();
        let copy = directory.0.join("backup.toml.old");
        let aside = directory.0.join("aside");
        std::fs::rename(&copy, &aside).unwrap();
        put_closed(&copy);
        let mut records = Records::new(directory.place());
        // As with the backup itself, it may be over in a moment.
        for now in [0.0, 0.5, 4.5] {
            assert_eq!(records.look(at(now)), Installation::Changing);
        }
        for now in [5.0, 9.0] {
            let what = records.look(at(now));
            assert_eq!(what, Installation::Unreadable(Unread::Foreign));
        }
        std::fs::rename(&copy, directory.0.join("closed")).unwrap();
        std::fs::rename(&aside, &copy).unwrap();
        assert!(matches!(records.look(at(9.5)), Installation::Whole(_)));
    }

    #[test]
    fn a_directory_in_place_of_a_file_is_not_the_setup_s_whoever_made_it() {
        // The judgement of the real look, on things that all belong to the
        // administrators.
        let place = |directory: &Directory| {
            Place::new(directory.0.clone(), |path, expected| {
                let found = Found {
                    directory: path.is_dir(),
                    reparse_point: false,
                    owner: Owner::Administrators,
                };
                if !path.exists() {
                    return Ok(false);
                }
                trust::judge(expected, &found)
                    .map(|()| true)
                    .map_err(|refusal| io::Error::new(io::ErrorKind::PermissionDenied, refusal))
            })
        };
        for file in [BACKUP_FILE, "backup.toml.old"] {
            let directory = Directory::new();
            directory.install(Some("sfx"));
            let path = directory.0.join(file);
            let aside = directory.0.join("aside");
            std::fs::rename(&path, &aside).unwrap();
            std::fs::create_dir(&path).unwrap();
            let mut records = Records::new(place(&directory));
            for now in [0.0, 0.5, 9.0] {
                let what = records.look(at(now));
                assert_eq!(what, Installation::Unreadable(Unread::Foreign), "{file}");
            }
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&aside, &path).unwrap();
            assert!(matches!(records.look(at(9.5)), Installation::Whole(_)));
        }
    }

    #[test]
    fn a_backup_that_somebody_has_open_leaves_what_was_known() {
        let in_use = |_: &Place| Err(io::ErrorKind::ResourceBusy.into());
        let directory = Directory::new();
        let mut journal = directory.install(Some("efx"));
        // Not even to be looked at.
        let mut records = Records::new(anybody_s(directory.0.join("missing")));
        for (now, expected) in [
            (0.0, Installation::Changing),
            (5.0, Installation::Unreadable(Unread::InUse)),
        ] {
            assert_eq!(records.look_with(at(now), in_use), expected);
        }
        // Never read so far.
        let mut records = Records::new(directory.place());
        assert_eq!(
            records.look_with(at(0.0), in_use),
            Installation::Changing,
            "it may be over in a moment"
        );
        assert_eq!(
            records.look_with(at(5.0), in_use),
            Installation::Unreadable(Unread::InUse),
            "or never"
        );
        let whole = records.look(at(6.0));
        assert!(matches!(whole, Installation::Whole(_)));
        let changes = records.changes();
        // Changed, and not to be read at the moment.
        journal.backup.endpoint_name.push('!');
        journal.save().unwrap();
        assert_eq!(records.look_with(at(7.0), in_use), whole);
        assert_ne!(records.changes(), changes, "that is known already");
        assert_eq!(records.look_with(at(70.0), in_use), whole);
        assert!(matches!(
            records.look(at(71.0)),
            Installation::Whole(now) if now.name == "Scarlett!"
        ));
    }

    /// What Windows says itself, by its own number.
    fn access_denied() -> io::Error {
        let error = io::Error::from_raw_os_error(if cfg!(windows) { 5 } else { 13 });
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        error
    }

    #[test]
    fn a_file_that_is_just_being_replaced_is_nobody_else_s() {
        thread_local! {
            static REFUSED: Cell<bool> = const { Cell::new(false) };
        }
        let directory = Directory::new();
        directory.install(Some("efx"));
        let place = Place::new(directory.0.clone(), |path, _| match REFUSED.get() {
            true => Err(access_denied()),
            false => Ok(path.exists()),
        });
        let mut records = Records::new(place.clone());
        let whole = records.look(at(0.0));
        assert!(matches!(whole, Installation::Whole(_)));
        let changes = records.changes();
        // One refusal, and a few on end.
        for (from, until) in [(1.0, 1.0), (10.0, 14.5)] {
            REFUSED.set(true);
            assert_eq!(records.look(at(from)), whole);
            assert_eq!(records.look(at(until)), whole);
            REFUSED.set(false);
            assert_eq!(records.look(at(until + 0.5)), whole);
            assert_eq!(records.changes(), changes, "nothing was installed anew");
        }
        // If it stays like that, it is no moment.
        REFUSED.set(true);
        assert_eq!(records.look(at(20.0)), whole);
        let foreign = Installation::Unreadable(Unread::Foreign);
        assert_eq!(records.look(at(25.0)), foreign);
        assert_eq!(records.look(at(25.5)), foreign);
        REFUSED.set(false);
        assert_eq!(records.look(at(26.0)), whole);
        // Nothing was known from before.
        REFUSED.set(true);
        let mut records = Records::new(place);
        assert_eq!(records.look(at(0.0)), Installation::Changing);
        assert_eq!(records.look(at(5.0)), foreign);
    }

    #[test]
    fn a_backup_that_could_not_be_read_is_tried_again_and_a_damaged_one_is_not() {
        let directory = Directory::new();
        directory.install(Some("efx"));
        for (error, why, again) in [
            (io::ErrorKind::PermissionDenied, Unread::Foreign, true),
            (io::ErrorKind::Other, Unread::Damaged, true),
            (io::ErrorKind::InvalidData, Unread::Damaged, false),
            (io::ErrorKind::Unsupported, Unread::Newer, false),
        ] {
            let mut records = Records::new(directory.place());
            for now in [0.0, 0.5, 1.0] {
                let state = records.look_with(at(now), |_| Err(error.into()));
                assert_eq!(state, Installation::Unreadable(why), "{error:?}");
            }
            assert_eq!(records.changes(), 1, "nothing new was found out");
            // The access list was put right: the file's date stays.
            let whole = matches!(records.look(at(1.5)), Installation::Whole(_));
            assert_eq!(whole, again, "{error:?}");
        }
    }

    #[test]
    fn every_change_of_the_backup_counts_and_nothing_else_opens_it() {
        let directory = Directory::new();
        let mut journal = directory.install(Some("efx"));
        let mut records = Records::new(directory.place());
        let opened = Cell::new(0);
        let load = |place: &Place| {
            opened.set(opened.get() + 1);
            place.load_backup()
        };
        let first = records.look_with(at(0.0), load);
        assert_eq!((records.changes(), opened.get()), (1, 1));
        let setup = directory.setup();
        for second in 1..10 {
            setup.stage(Stage::Testing);
            assert_eq!(records.look_with(at(second as f64), load), first);
        }
        assert_eq!((records.changes(), opened.get()), (1, 2));

        // The very same again: installed anew, though it does not show.
        directory.save_later(&mut journal);
        assert_eq!(records.look_with(at(10.0), load), first);
        assert_eq!((records.changes(), opened.get()), (2, 3));

        // Replaced right after it was looked at, with the same date and
        // length: what is read next time counts.
        let other = |_: &Place| {
            let mut other = Journal::load(&directory.backup()).unwrap().unwrap();
            other.backup.slot = Some("mfx".to_owned());
            Ok(Some(other))
        };
        assert!(matches!(
            records.look_with(at(11.0), other),
            Installation::Whole(whole) if whole.slot == Some(Slot::Mode)
        ));
        assert_eq!(records.changes(), 3);
    }
}
