//! The setup's directory, for whoever only reads what the setup keeps there:
//! the window's process, without administrator rights ([`crate::helper`], and
//! the audio side of the service in `deinklang-effect`).
//!
//! Before the setup has run for the first time, every user of the machine can
//! create that directory and put anything into it. So nothing in there is
//! believed until the directory and the file itself were seen to be what
//! `deinklang_windows::trust` accepts. The directory matters as much as the
//! file: in one of theirs, others can exchange a file between the look at it
//! and the reading. In the setup's own, nobody but an administrator can.
//!
//! What was read is hostile input all the same, and is taken apart as such by
//! [`Journal`] and [`progress`].

use std::io;
use std::path::{Path, PathBuf};

use deinklang_windows::trust::Expected;

use crate::journal::{self, BACKUP_FILE, Journal, PROGRESS_FILE};
use crate::progress::{self, Seen};

/// Looks whether what is at a path can have been put there by the setup, and
/// is what is expected there. Nothing there is fine. The real one is
/// `mapping::verify` in `deinklang-windows`; a test, whose files belong to
/// whoever runs it, brings its own.
pub type Check = fn(&Path, Expected) -> io::Result<()>;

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

    /// Fails, saying what is wrong, unless the directory and those of the
    /// `files` in it that are there are the setup's.
    pub fn verify(&self, files: &[PathBuf]) -> io::Result<()> {
        (self.check)(&self.directory, Expected::Directory)?;
        files
            .iter()
            .try_for_each(|file| (self.check)(file, Expected::File))
    }

    /// What [`Journal::load`] says of the backup, if it is the setup's.
    pub fn load_backup(&self) -> io::Result<Option<Journal>> {
        let backup = self.backup();
        // Its copy is read as well when the file itself is damaged.
        let [file, copy, _never_read] = journal::files(&backup);
        self.verify(&[file, copy])?;
        Journal::load(&backup)
    }

    /// How far a setup is, as far as that can be known: what is not the
    /// setup's is no news.
    pub fn read_progress(&self) -> Option<Seen> {
        let progress = self.directory.join(PROGRESS_FILE);
        self.verify(std::slice::from_ref(&progress)).ok()?;
        progress::read(&progress)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::journal::tests::Scratch;
    use crate::progress::Progress;

    fn accepted(_: &Path, _: Expected) -> io::Result<()> {
        Ok(())
    }

    fn refusal() -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }

    fn directory_refused(_: &Path, expected: Expected) -> io::Result<()> {
        assert_eq!(expected, Expected::Directory, "that comes first");
        refusal()
    }

    fn copy_refused(path: &Path, _: Expected) -> io::Result<()> {
        match path.extension() {
            Some(end) if end == "old" => refusal(),
            _ => Ok(()),
        }
    }

    fn files_refused(_: &Path, expected: Expected) -> io::Result<()> {
        match expected {
            Expected::Directory => Ok(()),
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
}
