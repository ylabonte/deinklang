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

/// Locks the file, trying `tries` times, `pause` apart. The lock lasts as
/// long as the file that is returned; none if somebody else holds it.
pub fn take(file: File, tries: u32, pause: Duration) -> io::Result<Option<File>> {
    for attempt in 1..=tries {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if attempt < tries => std::thread::sleep(pause),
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
        let first = take(open(), 1, Duration::ZERO).unwrap();
        assert!(first.is_some());
        assert!(take(open(), 3, Duration::ZERO).unwrap().is_none());
        // Nothing has to be cleaned up behind the first one.
        drop(first);
        assert!(take(open(), 1, Duration::ZERO).unwrap().is_some());
    }
}
