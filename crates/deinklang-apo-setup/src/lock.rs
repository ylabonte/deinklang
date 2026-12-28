//! One setup at a time. Two of them would stop and start the audio services
//! under each other's hands and overwrite each other's backup.
//!
//! The lock is on a file that only administrators can open
//! (`deinklang_windows::mapping::open_private`). Windows takes it back when
//! the program ends, however it ends, so it never outlives one that was
//! killed.

use std::fs::{File, TryLockError};
use std::io;
use std::time::Duration;

/// How often and how long to wait for a setup that is about to end: five
/// seconds.
pub const TRIES: u32 = 20;
pub const PAUSE: Duration = Duration::from_millis(250);

/// Locks the file, trying `tries` times and calling `wait` in between. The
/// lock lasts as long as the file that is returned; none if somebody else
/// holds it.
pub fn take(file: File, tries: u32, mut wait: impl FnMut()) -> io::Result<Option<File>> {
    for attempt in 1..=tries {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if attempt < tries => wait(),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::Scratch;

    #[test]
    fn a_second_setup_waits_its_turn_and_gives_up() {
        let scratch = Scratch::new();
        let path = scratch.0.join("setup.lock");
        let open = || {
            File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
                .unwrap()
        };
        let mut waits = 0;
        let mut wait = || waits += 1;
        let mut first = take(open(), 3, &mut wait).unwrap();
        assert!(first.is_some());
        assert!(take(open(), 3, &mut wait).unwrap().is_none());
        assert_eq!(waits, 2, "only for the second");
        // The first one ends while the second waits. Nothing has to be
        // cleaned up behind it.
        assert!(take(open(), 2, || first = None).unwrap().is_some());
    }
}
