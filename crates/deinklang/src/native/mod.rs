//! What the program asks of the operating system it runs on, apart from
//! what the service has a layer of its own for
//! ([`deinklang_service::host`]).
//!
//! Each platform that does something in its own way has a file here that
//! answers the same six questions; every other one shares `other.rs`:
//!
//! * `console()`: makes what a command prints appear at the prompt it was
//!   typed at.
//! * `dialog()`: how to tell the user that the program failed, if nobody
//!   can read its error output.
//! * `prepare(options, texts, icon)`: what the window is to be opened with.
//!   `icon` draws the one for systems that ask the window for it.
//! * `opened(context)`: what is left to do once the window is there.
//! * `plain(path)`: a path that was looked up, the way users write it.
//! * `version()`: the system and its version, for a report.
//!
//! The rest of the program asks here and does not know which system it is
//! on.

use deinklang_engine::{Error, InputDevice, Names};
use deinklang_service::audio::System;
use eframe::wgpu;

use crate::logbook;

#[cfg(any(windows, test))]
mod graphics;
#[cfg(any(windows, test))]
mod paths;

#[cfg(not(windows))]
#[path = "other.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

pub use platform::{console, dialog, plain, prepare, version};

/// Shows a text to the user in a window of the system's and returns when
/// they have put it away.
pub type Dialog = fn(&str);

/// The audio side of this system, which other programs are to list under
/// `names`.
pub fn audio(names: Names) -> System {
    System::new(names)
}

/// The microphones that are plugged in.
pub fn inputs() -> Result<Vec<InputDevice>, Error> {
    deinklang_engine::inputs()
}

/// Takes note of the window that was opened.
pub fn opened(context: &eframe::CreationContext<'_>) {
    let state = context.wgpu_render_state.as_ref();
    let drawn = state.map(|state| drawn_by(&state.adapter.get_info()));
    logbook::note(drawn.as_deref().unwrap_or("Graphics: unknown"));
    platform::opened(context);
}

/// What draws the window, for a report.
fn drawn_by(adapter: &wgpu::AdapterInfo) -> String {
    let wgpu::AdapterInfo {
        name,
        backend,
        device_type,
        driver,
        driver_info,
        ..
    } = adapter;
    let driver = format!("{driver} {driver_info}");
    let driver = match driver.trim() {
        "" => "unknown",
        driver => driver,
    };
    format!("Graphics: {name} ({device_type:?}) through {backend:?}, driver {driver}")
}

#[cfg(test)]
mod tests {
    use deinklang_text::Language;

    use super::*;
    use crate::icon;

    #[test]
    fn a_report_names_the_adapter_and_what_it_is_driven_through() {
        let mut adapter = graphics::tests::adapter(
            "GeForce",
            wgpu::Backend::Dx12,
            wgpu::DeviceType::DiscreteGpu,
        );
        assert_eq!(
            drawn_by(&adapter),
            "Graphics: GeForce (DiscreteGpu) through Dx12, driver unknown"
        );
        adapter.driver_info = "32.0.15".into();
        assert!(drawn_by(&adapter).ends_with("through Dx12, driver 32.0.15"));
    }

    #[test]
    fn a_window_that_is_not_drawn_by_any_adapter_opens_all_the_same() {
        let mut options = eframe::NativeOptions::default();
        options.viewport.title = Some("a window".into());
        let texts = deinklang_text::Texts::new(Language::En);
        prepare(&mut options, texts, icon::of_the_window);
        assert_eq!(options.viewport.title.as_deref(), Some("a window"));
        // Windows takes the icon from the program file.
        let icon = options.viewport.icon.unwrap();
        assert_eq!(icon.is_empty(), cfg!(windows));
        let context = eframe::CreationContext::_new_kittest(eframe::egui::Context::default());
        opened(&context);
    }

    #[test]
    fn the_system_has_a_name() {
        assert!(!version().is_empty());
    }
}
