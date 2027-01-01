//! The setup's directory, for whoever only reads what the setup keeps there:
//! the window's process, without administrator rights ([`crate::helper`], and
//! the audio side of the service in `deinklang-effect`).
//!
//! Before the setup has run for the first time, every user of the machine can
//! create that directory and put anything into it. So nothing in there is
//! believed until the directory and the file itself were seen to be what
//! `deinklang_windows::trust` accepts. The directory matters as much as the
//! file: in one of theirs, others can exchange a file between the look at it
//! and the reading. In the setup's own, whose access list the setup has set,
//! nobody but an administrator can.
//!
//! What was not there at that look is not opened either, and counts as not
//! there. Otherwise somebody could move a directory of theirs to that place
//! right after the look.
//!
//! One thing this does not see: the judgement goes by the owner and not by the
//! access list. A directory that belongs to the administrators but that others
//! may write to, as an installer can leave one in a user's own folders, would be
//! accepted, with a file of the same kind in it, until the setup has run once and
//! has set its own list.
//!
//! What was read is hostile input all the same, and is taken apart as such by
//! [`Journal`] and [`progress`].

use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};

use deinklang_windows::trust::Expected;

use crate::journal::{self, BACKUP_FILE, Journal, PROGRESS_FILE};
use crate::progress::{self, Seen};

/// Looks whether what is at a path can have been put there by the setup, and
/// is what is expected there. Nothing there is fine: the answer is whether there
/// is something. The real one is `mapping::verify` in `deinklang-windows`; a
/// test, whose files belong to whoever runs it, brings its own.
pub type Check = fn(&Path, Expected) -> io::Result<bool>;

/// Where the setup keeps its files, and how to tell that they are its own.
#[derive(Clone, Debug)]
pub struct Place {
    directory: PathBuf,
    check: Check,
}

impl Place {
    pub fn new(directory: PathBuf, check: Check) -> Self {
        Self { directory, check }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn backup(&self) -> PathBuf {
        self.directory.join(BACKUP_FILE)
    }

    /// Whether `file` is there, in this directory. Fails, saying what is wrong,
    /// unless both are the setup's. What is not there now must not be opened
    /// afterwards.
    pub fn holds(&self, file: &Path) -> io::Result<bool> {
        Ok((self.check)(&self.directory, Expected::Directory)?
            && (self.check)(file, Expected::File)?)
    }

    /// When the backup was written and how long it is, if there is one, without
    /// reading it. Neither is asked before the directory and the file were seen
    /// to be the setup's: the question follows a path into a directory, and in
    /// somebody else's that can lead anywhere.
    pub fn backup_metadata(&self) -> io::Result<Option<Metadata>> {
        let backup = self.backup();
        if !self.holds(&backup)? {
            return Ok(None);
        }
        match std::fs::symlink_metadata(&backup) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            metadata => metadata.map(Some),
        }
    }

    /// What [`Journal::load`] says of the backup, if it is the setup's.
    pub fn load_backup(&self) -> io::Result<Option<Journal>> {
        let backup = self.backup();
        let [file, copy, _never_read] = journal::files(&backup);
        if !self.holds(&file)? {
            return Ok(None);
        }
        // It is read as well if the file itself is damaged.
        let copied = self.holds(&copy)?;
        match Journal::load(&backup)? {
            // Read from a copy that has turned up since: the next look tells
            // whose it is.
            Some(journal) if journal.recovered && !copied => {
                Err(io::ErrorKind::ResourceBusy.into())
            }
            loaded => Ok(loaded),
        }
    }

    /// How far a setup is, as far as that can be known: what is not the
    /// setup's is no news.
    pub fn read_progress(&self) -> Option<Seen> {
        let progress = self.directory.join(PROGRESS_FILE);
        self.holds(&progress)
            .ok()?
            .then(|| progress::read(&progress))?
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::journal::tests::Scratch;
    use crate::progress::Progress;

    fn accepted(path: &Path, _: Expected) -> io::Result<bool> {
        Ok(path.exists())
    }

    fn refusal() -> io::Result<bool> {
        Err(io::ErrorKind::PermissionDenied.into())
    }

    fn directory_refused(_: &Path, expected: Expected) -> io::Result<bool> {
        assert_eq!(expected, Expected::Directory, "that comes first");
        refusal()
    }

    #[test]
    fn nothing_is_asked_about_a_backup_that_need_not_be_the_setup_s() {
        let scratch = Scratch::new();
        let of = |check| Place::new(scratch.0.clone(), check).backup_metadata();
        assert!(of(accepted).unwrap().is_none());
        std::fs::write(scratch.0.join(BACKUP_FILE), "three").unwrap();
        assert_eq!(of(accepted).unwrap().unwrap().len(), 5);
        for check in [directory_refused as Check, files_refused] {
            let refused = of(check).err().unwrap();
            assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        }
        // What has turned up since the look is not there.
        assert!(of(|_, _| Ok(false)).unwrap().is_none());
    }

    fn copy_refused(path: &Path, _: Expected) -> io::Result<bool> {
        match path.extension() {
            Some(end) if end == "old" => refusal(),
            _ => accepted(path, Expected::File),
        }
    }

    fn files_refused(path: &Path, expected: Expected) -> io::Result<bool> {
        match expected {
            Expected::Directory => accepted(path, expected),
            Expected::File => refusal(),
        }
    }

    #[test]
    fn nothing_is_read_unless_directory_and_file_are_the_setup_s() {
        let scratch = Scratch::new();
        let place = |check| Place::new(scratch.0.clone(), check);
        let endpoint = "{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}";
        let backup = place(accepted).backup();
        Journal::create(&backup, endpoint, "Scarlett", None).unwrap();
        let file = scratch.0.join(PROGRESS_FILE);
        let _setup = Progress::begin(&file, Duration::from_secs(3600)).unwrap();

        assert_eq!(place(accepted).directory(), scratch.0);
        assert!(place(accepted).load_backup().unwrap().is_some());
        assert!(place(accepted).read_progress().is_some());
        for check in [directory_refused, files_refused] {
            let refused = place(check).load_backup().err().unwrap();
            assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(place(check).read_progress(), None);
        }
        // The copy is what a damaged backup is read from, whoever put it
        // there. How far the setup is has none.
        assert!(place(copy_refused).load_backup().is_err());
        assert!(place(copy_refused).read_progress().is_some());
    }

    #[test]
    fn a_directory_that_is_not_there_yet_has_nothing_in_it() {
        let scratch = Scratch::new();
        let place = Place::new(scratch.0.join("missing"), accepted);
        assert!(place.load_backup().unwrap().is_none());
        assert_eq!(place.read_progress(), None);
    }

    /// What somebody has ready to be moved to `path`.
    fn prepared(path: &Path) -> std::path::PathBuf {
        path.with_extension("prepared")
    }

    /// Looks as the real one does. As soon as it has found nothing at a path,
    /// somebody moves there what they have prepared.
    fn too_late(path: &Path, _: Expected) -> io::Result<bool> {
        let there = path.exists();
        if !there && prepared(path).exists() {
            std::fs::rename(prepared(path), path).unwrap();
        }
        Ok(there)
    }

    #[test]
    fn what_turns_up_after_the_look_is_not_read() {
        let endpoint = "{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}";
        let file = |directory: &Path, name: &str| directory.join(name);
        let forge = |directory: &Path| {
            std::fs::create_dir_all(directory).unwrap();
            let backup = file(directory, BACKUP_FILE);
            Journal::create(&backup, endpoint, "Scarlett", None).unwrap();
            let progress = file(directory, PROGRESS_FILE);
            let setup = Progress::begin(&progress, Duration::from_secs(3600)).unwrap();
            let text = std::fs::read(&progress).unwrap();
            drop(setup);
            std::fs::write(progress, text).unwrap();
        };
        type Read = fn(&Place) -> bool;
        let reads: [(&str, Read); 2] = [
            (BACKUP_FILE, |place| place.load_backup().unwrap().is_some()),
            (PROGRESS_FILE, |place| place.read_progress().is_some()),
        ];
        for (name, read) in reads {
            // The whole directory.
            let scratch = Scratch::new();
            let directory = scratch.0.join("Deinklang");
            forge(&prepared(&directory));
            let place = Place::new(directory.clone(), too_late);
            assert!(!read(&place), "{name}");
            assert!(file(&directory, name).exists(), "it came too late");
            // By the next look it is there, and can be judged.
            assert!(read(&place), "{name}");

            // One file.
            let scratch = Scratch::new();
            forge(&scratch.0);
            let path = file(&scratch.0, name);
            std::fs::rename(&path, prepared(&path)).unwrap();
            let place = Place::new(scratch.0.clone(), too_late);
            assert!(!read(&place) && path.exists(), "{name}");
        }

        // The copy, of which nobody needs to look unless the file is damaged.
        let scratch = Scratch::new();
        forge(&scratch.0);
        let place = Place::new(scratch.0.clone(), too_late);
        let [backup, copy, _] = journal::files(&place.backup());
        std::fs::write(backup, "").unwrap();
        std::fs::rename(&copy, prepared(&copy)).unwrap();
        let refused = place.load_backup().err().unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::ResourceBusy);
        assert!(place.load_backup().unwrap().unwrap().recovered);
    }
}
