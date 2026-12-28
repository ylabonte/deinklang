//! Trying again. On Windows a file that somebody has open can often not be
//! replaced or removed, and a moment later it can.

use std::io;
use std::time::Duration;

/// Tries a file operation up to `tries` times, `pause` apart. Something
/// that is not there will not be there a moment later either.
pub fn patiently<T>(
    tries: u32,
    pause: Duration,
    mut operation: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut left = tries;
    loop {
        left = left.saturating_sub(1);
        match operation() {
            Err(error) if error.kind() != io::ErrorKind::NotFound && left > 0 => {
                std::thread::sleep(pause);
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails with `kind` the first `failures` times; returns what came of
    /// it and how often it was tried.
    fn tried(failures: u32, kind: io::ErrorKind) -> (bool, u32) {
        let mut count = 0;
        let result = patiently(3, Duration::ZERO, || {
            count += 1;
            if count > failures {
                Ok(())
            } else {
                Err(io::Error::from(kind))
            }
        });
        (result.is_ok(), count)
    }

    #[test]
    fn what_is_in_use_is_tried_again_but_not_for_ever() {
        let busy = io::ErrorKind::PermissionDenied;
        assert_eq!(tried(0, busy), (true, 1));
        assert_eq!(tried(2, busy), (true, 3));
        assert_eq!(tried(3, busy), (false, 3));
    }

    #[test]
    fn what_is_missing_is_not_waited_for() {
        assert_eq!(tried(1, io::ErrorKind::NotFound), (false, 1));
    }
}
