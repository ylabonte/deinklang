//! The effect's library: the one this program carries, and the files it
//! becomes where it is installed.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use deinklang_windows::identity::{is_library_name, library_name};

use crate::fnv::fnv1a;
use crate::registry::same_name;
use crate::retry::{patiently, pause};

include!(concat!(env!("OUT_DIR"), "/library.rs"));

/// How often and how long to wait for the audio engine, which lets go of
/// the library a moment after its services stopped: five seconds.
const TRIES: u32 = 20;
const PAUSE: Duration = Duration::from_millis(250);

/// A library to install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Library {
    bytes: Cow<'static, [u8]>,
    pub build: u64,
}

impl Library {
    /// The one this program carries, if it was built with one.
    pub fn embedded() -> Option<Self> {
        let (bytes, build) = (Cow::Borrowed(BYTES?), BUILD?);
        Some(Self { bytes, build })
    }

    /// One from a file, for trying a library without building the setup
    /// around it.
    pub fn read(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path)?;
        Ok(Self {
            build: fnv1a(&bytes),
            bytes: Cow::Owned(bytes),
        })
    }

    /// Writes the library into `directory`, which is created if need be,
    /// under the name of its build. A file that is there already is used if
    /// it is the same byte for byte; one that was cut off is written again.
    pub fn store(&self, directory: &Path) -> io::Result<PathBuf> {
        std::fs::create_dir_all(directory)?;
        let path = directory.join(library_name(self.build));
        if std::fs::read(&path).is_ok_and(|there| there == *self.bytes) {
            return Ok(path);
        }
        patiently(TRIES, pause(PAUSE), || {
            let mut file = File::create(&path)?;
            file.write_all(&self.bytes)?;
            // It is registered next, and must not be half there after a
            // power failure.
            file.sync_all()
        })?;
        Ok(path)
    }
}

/// Removes the installed libraries of every build from `directory`, but for
/// the one at the path `keep`, and the directory if nothing else is in it.
pub fn remove_all(directory: &Path, keep: Option<&str>) -> io::Result<()> {
    let kept = keep.and_then(|path| Path::new(path).file_name()?.to_str());
    remove_files(directory, is_library_name, kept)?;
    // Refused if something else is in it, which then keeps it.
    let _ = std::fs::remove_dir(directory);
    Ok(())
}

/// The files in `directory` with a name that is `ours`; none if there is no
/// such directory.
pub fn files(directory: &Path, ours: fn(&str) -> bool) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let paths = entries.map(|entry| entry.map(|entry| entry.path()));
    let named = |path: &PathBuf| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(ours)
    };
    paths
        .filter(|path| path.as_ref().map_or(true, named))
        .collect()
}

/// Removes the files in `directory` with a name that is `ours`, but for the
/// one named `keep`. Goes on past one that cannot be removed, and names it.
pub fn remove_files(
    directory: &Path,
    ours: fn(&str) -> bool,
    keep: Option<&str>,
) -> io::Result<()> {
    remove_files_with(directory, ours, keep, pause(PAUSE))
}

fn remove_files_with(
    directory: &Path,
    ours: fn(&str) -> bool,
    keep: Option<&str>,
    mut wait: impl FnMut(),
) -> io::Result<()> {
    let mut result = Ok(());
    for path in files(directory, ours)? {
        let name = path.file_name().and_then(|name| name.to_str());
        if keep
            .zip(name)
            .is_some_and(|(keep, name)| same_name(keep, name))
        {
            continue;
        }
        match patiently(TRIES, &mut wait, || std::fs::remove_file(&path)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                result = Err(io::Error::new(
                    error.kind(),
                    format!("{}: {error}", path.display()),
                ));
            }
            _ => {}
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::Scratch;
    use deinklang_windows::identity::DLL_NAME;

    #[test]
    fn a_build_is_named_by_the_published_hash() {
        // From the test vectors of the algorithm's authors.
        assert_eq!(fnv1a(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_F739_67E8);
    }

    #[test]
    fn the_build_the_program_knows_is_that_of_the_library_it_carries() {
        // Both are missing in an ordinary build.
        assert_eq!(BYTES.map(fnv1a), BUILD);
        assert_eq!(Library::embedded().map(|library| library.build), BUILD);
    }

    #[test]
    fn two_builds_lie_side_by_side_and_go_together() {
        let scratch = Scratch::new();
        let directory = scratch.0.join("Deinklang");
        let mut stored = Vec::new();
        for text in ["one", "two"] {
            let source = scratch.0.join(text);
            std::fs::write(&source, text).unwrap();
            let library = Library::read(&source).unwrap();
            let path = library.store(&directory).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert_eq!(
                path.file_name().unwrap().to_str().unwrap(),
                library_name(fnv1a(text.as_bytes()))
            );

            // Once more: taken as it is. Cut off: written anew.
            assert_eq!(library.store(&directory).unwrap(), path);
            std::fs::write(&path, "o").unwrap();
            assert_eq!(library.store(&directory).unwrap(), path);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            stored.push(path);
        }
        assert_ne!(stored[0], stored[1]);

        // The first installations had no build in the name.
        std::fs::write(directory.join(DLL_NAME), "old").unwrap();
        // Whatever else is there is somebody else's, a library too.
        for other in ["notes.txt", "other.dll", "deinklang_apo-old.dll"] {
            std::fs::write(directory.join(other), "somebody's").unwrap();
        }
        // The one in use stays, wherever its path says it is.
        let kept = stored[1].to_str().unwrap();
        remove_all(&directory, Some(kept)).unwrap();
        assert_eq!(files(&directory, is_library_name).unwrap(), stored[1..]);
        remove_all(&directory, None).unwrap();
        let mut left: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["deinklang_apo-old.dll", "notes.txt", "other.dll"]);

        for other in left {
            std::fs::remove_file(directory.join(other)).unwrap();
        }
        remove_all(&directory, None).unwrap();
        assert!(!directory.exists());
        // Nothing there is nothing to do.
        remove_all(&directory, None).unwrap();
    }

    #[test]
    fn a_library_that_cannot_be_removed_is_named_and_the_others_go() {
        let scratch = Scratch::new();
        // A directory in place of a file is one that removing a file fails on.
        let stuck = scratch.0.join(library_name(1));
        std::fs::create_dir(&stuck).unwrap();
        let free = scratch.0.join(library_name(2));
        std::fs::write(&free, "x").unwrap();
        let error = remove_files_with(&scratch.0, is_library_name, None, || {}).unwrap_err();
        assert!(error.to_string().contains(&library_name(1)), "{error}");
        assert!(!free.exists());
    }

    #[test]
    fn a_library_that_is_not_there_is_an_error() {
        let scratch = Scratch::new();
        let missing = Library::read(&scratch.0.join("nothing.dll"));
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
