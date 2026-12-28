//! Linux, and every system that has no file of its own here: a program is
//! started at a prompt or by a desktop that keeps what it says, and the
//! window toolkit's own choices are right.

use deinklang_text::Texts;

use super::Dialog;

/// What is printed appears where the program was started.
pub fn console() {}

/// The error output is read, by the user or by the journal.
pub fn dialog() -> Option<Dialog> {
    None
}

pub fn prepare(_options: &mut eframe::NativeOptions, _texts: Texts) {}

pub fn opened(_context: &eframe::CreationContext<'_>) {}

pub fn version() -> String {
    std::env::consts::OS.to_owned()
}
