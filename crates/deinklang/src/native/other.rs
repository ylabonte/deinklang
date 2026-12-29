//! Linux, and every system that has no file of its own here: a program is
//! started at a prompt or by a desktop that keeps what it says, and the
//! window toolkit's own choices are right.

use std::path::PathBuf;
use std::sync::Arc;

use deinklang_text::Texts;
use eframe::egui::IconData;

use super::{Dialog, ShowFolder};

/// What is printed appears where the program was started.
pub fn console() {}

/// The error output is read, by the user or by the journal.
pub fn dialog() -> Option<Dialog> {
    None
}

/// The window brings its icon along.
pub fn prepare(options: &mut eframe::NativeOptions, _texts: Texts, icon: fn() -> IconData) {
    options.viewport.icon = Some(Arc::new(icon()));
}

pub fn opened(_context: &eframe::CreationContext<'_>) {}

/// Looking a path up puts nothing in front of it.
pub fn plain(path: PathBuf) -> PathBuf {
    path
}

/// What the program says is read where it was started, and it keeps no log
/// in a folder of its own.
pub fn folders() -> Option<ShowFolder> {
    None
}

pub fn version() -> String {
    std::env::consts::OS.to_owned()
}
