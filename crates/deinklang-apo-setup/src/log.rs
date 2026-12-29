//! `setup.log`: everything a setup has done and said, for whoever wants to know
//! afterwards. Of one that works for the window nothing else is left but its
//! exit code.
//!
//! The directory it lies in has to be checked first, and another setup may be
//! writing it. What there is to record before that waits until the file may be
//! opened.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

pub struct Log {
    file: Option<File>,
    /// The time, as it stands before a line.
    now: fn() -> String,
    waiting: Vec<String>,
}

impl Log {
    pub fn new(now: fn() -> String) -> Self {
        Self {
            file: None,
            now,
            waiting: Vec::new(),
        }
    }

    /// From here on lines go to the file at `path`, those that waited first.
    pub fn open(&mut self, path: &Path) -> io::Result<()> {
        self.file = Some(File::options().create(true).append(true).open(path)?);
        self.write();
        Ok(())
    }

    pub fn record(&mut self, line: &str) {
        self.waiting.push(format!("{}  {line}", (self.now)()));
        self.write();
    }

    fn write(&mut self) {
        let Some(file) = &mut self.file else {
            return;
        };
        for line in self.waiting.drain(..) {
            // A log that cannot be written must not stop the work it records.
            let _ = writeln!(file, "{line}");
        }
    }

    /// Puts what it has been told on the disk.
    pub fn keep(&self) {
        if let Some(file) = &self.file {
            // As for writing it: nothing depends on it.
            let _ = file.sync_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::Scratch;

    #[test]
    fn what_is_said_before_the_log_may_be_opened_is_in_it_all_the_same() {
        let scratch = Scratch::new();
        let path = scratch.0.join("setup.log");
        std::fs::write(&path, "of an earlier setup\n").unwrap();
        let mut log = Log::new(|| "12:00".to_owned());
        log.record("logging off cannot be noticed");
        log.keep();
        // A place that cannot be written loses nothing either.
        assert!(log.open(&scratch.0).is_err());
        log.open(&path).unwrap();
        // At once: a setup that gives up may have nothing more to say.
        let waited = "of an earlier setup\n12:00  logging off cannot be noticed\n";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), waited);
        log.record("install");
        log.keep();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{waited}12:00  install\n")
        );
    }
}
