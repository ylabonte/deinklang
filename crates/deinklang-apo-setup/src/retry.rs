//! Trying again. On Windows a file that somebody has open can often not be
//! replaced or removed, and a moment later it can.

use std::io;
use std::time::Duration;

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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn what_is_missing_is_not_waited_for() {
        assert_eq!(tried(1, io::ErrorKind::NotFound), (false, 1, 0));
    }
}
