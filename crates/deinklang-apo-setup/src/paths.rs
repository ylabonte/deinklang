//! The files the setup keeps, for the setup itself, and the look at whose they
//! are that comes before anything else.
//!
//! Before the setup has run for the first time, every user of the machine can
//! create its directory and put anything into it. A command that read such files
//! without a look would say that Deinklang is installed because somebody says so
//! there. So a path to them is to be had in one way only: [`Unseen`] is all there
//! is at first, and [`Paths`] is what the look makes of it. A new command cannot
//! forget it.
//!
//! What the look goes by is handed in: with administrator rights it also puts
//! right who may write there (`crate::win`). For whoever reads without them,
//! [`crate::place`] looks once more, right before it reads.

use std::io;
use std::path::{Path, PathBuf};

use deinklang_windows::identity::is_block_name;

use crate::{journal, library};

/// The setup's directory before anybody has looked whose it is.
pub struct Unseen(Paths);

/// The files of the setup.
#[derive(Clone)]
pub struct Paths {
    directory: PathBuf,
    pub backup: PathBuf,
    pub log: PathBuf,
    /// Held while a setup changes the machine ([`crate::lock`]).
    pub lock: PathBuf,
    /// Says how far it is ([`crate::progress`]).
    pub progress: PathBuf,
}

/// Fails, saying what is wrong, if what is at a path is not the setup's. Nothing
/// there is fine.
pub type Verify = fn(&Path) -> io::Result<()>;

impl Unseen {
    pub fn new(directory: PathBuf) -> Self {
        Self(Paths {
            backup: directory.join(journal::BACKUP_FILE),
            log: directory.join("setup.log"),
            lock: directory.join("setup.lock"),
            progress: directory.join(journal::PROGRESS_FILE),
            directory,
        })
    }

    /// The paths, if the directory and everything of the setup's in it pass. The
    /// error is for the user, and the same whatever they wanted to do.
    pub fn examine(&self, directory: Verify, file: Verify) -> Result<Paths, String> {
        let Self(paths) = self;
        let examined = directory(&paths.directory).and_then(|()| {
            [&paths.log, &paths.lock, &paths.progress]
                .into_iter()
                .chain(&journal::files(&paths.backup))
                .chain(&library::files(&paths.directory, is_block_name)?)
                .try_for_each(|path| file(path))
        });
        examined.map_err(|error| {
            format!(
                "{} cannot be used: {error}. Nothing was changed. If something is there that \
                 the setup did not put there, have a look at what it is, remove it, and run \
                 this again.",
                paths.directory.display()
            )
        })?;
        Ok(paths.clone())
    }

    /// The paths all the same, for a job that needs none of the files and is not
    /// to be kept from its work by them. Nothing may be read or written there.
    pub fn without_a_look(self) -> Paths {
        self.0
    }
}

impl Paths {
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The shared block in the file of this name. The processing object in
    /// the audio engine finds it by that process's environment
    /// (`mapping::block_path`).
    pub fn block(&self, file: &str) -> PathBuf {
        self.directory.join(file)
    }
}

#[cfg(test)]
mod tests {
    use deinklang_windows::identity::BLOCK_FILE;

    use super::*;
    use crate::journal::tests::Scratch;

    fn refused(path: &Path) -> io::Result<()> {
        Err(io::Error::other(format!("{} is theirs", path.display())))
    }

    /// Stands for the look at an owner: somebody has marked what is theirs.
    fn theirs(path: &Path) -> io::Result<()> {
        match std::fs::read(path) {
            Ok(text) if text == b"theirs" => refused(path),
            _ => Ok(()),
        }
    }

    #[test]
    fn no_path_is_had_while_the_directory_or_any_file_in_it_is_somebody_else_s() {
        let scratch = Scratch::new();
        let there = Unseen::new(scratch.0.clone());
        let paths = there.examine(|_| Ok(()), theirs).unwrap();
        assert_eq!(paths.directory(), scratch.0);

        let reason = there.examine(refused, |_| Ok(())).err().unwrap();
        let begins = format!("{0} cannot be used: {0} is theirs.", scratch.0.display());
        assert!(reason.starts_with(&begins), "{reason}");
        assert!(reason.contains("Nothing was changed."), "{reason}");

        let [backup, copy, newer] = journal::files(&paths.backup);
        let block = paths.block(BLOCK_FILE);
        for file in [
            backup,
            copy,
            newer,
            paths.log,
            paths.lock,
            paths.progress,
            block,
        ] {
            std::fs::write(&file, "theirs").unwrap();
            let reason = there.examine(|_| Ok(()), theirs).err();
            let named = format!("{} is theirs", file.display());
            assert!(reason.is_some_and(|it| it.contains(&named)), "{file:?}");
            std::fs::remove_file(&file).unwrap();
        }
        // What the setup does not use is none of its business.
        std::fs::write(scratch.0.join("notes.txt"), "theirs").unwrap();
        there.examine(|_| Ok(()), theirs).unwrap();
    }

    #[test]
    fn somebody_else_s_directory_does_not_keep_the_sound_from_being_started() {
        let scratch = Scratch::new();
        let there = Unseen::new(scratch.0.clone());
        assert!(there.examine(refused, refused).is_err());
        assert_eq!(there.without_a_look().directory(), scratch.0);
    }
}
