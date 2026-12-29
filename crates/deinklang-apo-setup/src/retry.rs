//! Trying again. On Windows a file that somebody has open can often not be
//! replaced or removed, and a moment later it can. And giving up on what does
//! not come back.

use std::io;
use std::sync::mpsc;
use std::time::Duration;

/// Whether a file operation failed because another program has the file
/// open or locked: `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION`,
/// which Rust has no kind of error for on every version. The numbers mean
/// something else elsewhere.
pub fn in_use(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::ResourceBusy
        || cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33))
}

/// Waiting for `time`, to be done between two tries.
pub fn pause(time: Duration) -> impl FnMut() {
    move || std::thread::sleep(time)
}

/// Tries a file operation up to `tries` times and calls `wait` in between.
/// Something that is not there will not be there a moment later either.
pub fn patiently<T>(
    tries: u32,
    mut wait: impl FnMut(),
    mut operation: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut left = tries;
    loop {
        left = left.saturating_sub(1);
        match operation() {
            Err(error) if error.kind() != io::ErrorKind::NotFound && left > 0 => {
                wait();
            }
            result => return result,
        }
    }
}

/// What `work` comes to, or none if that takes longer than `limit`. Then it
/// is left behind on a thread of its own, which ends with the program.
pub fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || done.send(work()));
    result.recv_timeout(limit).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_does_not_come_back_is_not_waited_for() {
        assert_eq!(within(Duration::from_secs(60), || 1), Some(1));
        let (_never, answer) = mpsc::channel::<()>();
        let hangs = move || answer.recv();
        assert_eq!(within(Duration::from_millis(1), hangs), None);
    }

    /// Fails with `kind` the first `failures` times; returns what came of
    /// it, how often it was tried, and how often it was waited.
    fn tried(failures: u32, kind: io::ErrorKind) -> (bool, u32, u32) {
        let (mut count, mut waits) = (0, 0);
        let operation = || {
            count += 1;
            if count > failures {
                Ok(())
            } else {
                Err(io::Error::from(kind))
            }
        };
        let result = patiently(3, || waits += 1, operation);
        (result.is_ok(), count, waits)
    }

    #[test]
    fn what_is_in_use_is_tried_again_but_not_for_ever() {
        let busy = io::ErrorKind::PermissionDenied;
        assert_eq!(tried(0, busy), (true, 1, 0));
        assert_eq!(tried(2, busy), (true, 3, 2));
        assert_eq!(tried(3, busy), (false, 3, 2));
        let in_use = || Err::<(), _>(io::Error::from(busy));
        assert!(patiently(2, pause(Duration::ZERO), in_use).is_err());
    }

    #[test]
    fn a_file_somebody_has_open_is_told_from_one_that_is_refused() {
        assert!(in_use(&io::ErrorKind::ResourceBusy.into()));
        assert!(!in_use(&io::ErrorKind::PermissionDenied.into()));
        for violation in [32, 33] {
            let error = io::Error::from_raw_os_error(violation);
            assert_eq!(in_use(&error), cfg!(windows), "{error}");
        }
    }

    #[test]
    fn what_is_missing_is_not_waited_for() {
        assert_eq!(tried(1, io::ErrorKind::NotFound), (false, 1, 0));
    }
}
