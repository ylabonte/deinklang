//! Linux, and every system that has no file of its own here: a program is
//! started at a prompt or by a desktop that keeps what it says, and the
//! window toolkit's own choices are right.

use std::path::PathBuf;
use std::sync::Arc;

use deinklang_engine::{Error, InputDevice, Names};
use deinklang_service::attach::Attacher;
use deinklang_service::audio::System;
use deinklang_service::host::Fault;
use deinklang_text::Texts;
use eframe::egui::IconData;

use super::{Dialog, ShowFolder, ShowPlace};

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

/// Nobody says. A desktop that locks the screen may stop asking for pictures.
pub fn locked() -> bool {
    false
}

/// Looking a path up puts nothing in front of it.
pub fn plain(path: PathBuf) -> PathBuf {
    path
}

/// What the program says is read where it was started, and it keeps no log
/// in a folder of its own.
pub fn folders() -> Option<ShowFolder> {
    None
}

/// Nothing about a microphone is put right outside of the program.
pub fn guide() -> Option<ShowPlace> {
    None
}

/// The virtual microphone is there with the program, and nothing has to be put
/// on any other.
pub fn attacher(_context: &eframe::CreationContext<'_>) -> Option<Box<dyn Attacher>> {
    None
}

pub fn version() -> String {
    std::env::consts::OS.to_owned()
}

/// The virtual microphone has a name that only one program can hold, and the
/// sound system says so to the next.
pub fn claim() -> Result<(), Fault> {
    Ok(())
}

pub fn audio(names: Names, _claim: ()) -> System {
    System::new(names)
}

pub fn inputs() -> Result<Vec<InputDevice>, Error> {
    deinklang_engine::inputs()
}

pub const SET_UP_ELSEWHERE: bool = false;
