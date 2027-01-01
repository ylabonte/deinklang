//! What the program asks of the operating system it runs on, apart from
//! what the service has a layer of its own for
//! ([`deinklang_service::host`]).
//!
//! Each platform that does something in its own way has a file here that
//! answers the same questions; every other one shares `other.rs`:
//!
//! * `console()`: makes what a command prints appear at the prompt it was
//!   typed at.
//! * `dialog()`: how to tell the user that the program failed, if nobody
//!   can read its error output.
//! * `prepare(options, texts, icon)`: what the window is to be opened with.
//!   `icon` draws the one for systems that ask the window for it.
//! * `opened(context)`: what is left to do once the window is there.
//! * `locked()`: whether the user has locked the screen, so that nobody sees
//!   the window, if the system says so.
//! * `plain(path)`: a path that was looked up, the way users write it.
//! * `folders()`: how to show a folder to the user, if this program has any
//!   to show there.
//! * `guide()`: how to show the user a place outside of this program where
//!   something about a microphone is put right, if there is any.
//! * `attacher(context)`: what sets a microphone up, where that is a step of
//!   its own. None as well if the system does not say what it needs for that.
//! * `version()`: the system and its version, for a report.
//! * `claim()`: what a program has to hold that does the processing itself,
//!   with no service, because only one of a user's may.
//! * `audio(names, claim)`: the audio side of this system, which other
//!   programs are to list under `names` where they see it at all.
//! * `inputs()`: the microphones that can be used.
//! * `SET_UP_ELSEWHERE`: whether it is a setup that chooses the microphone,
//!   and not this program.
//!
//! The rest of the program asks here and does not know which system it is
//! on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use deinklang_service::attach::Attacher;
use eframe::{egui, wgpu};

use crate::logbook;

#[cfg(any(windows, test))]
mod graphics;
#[cfg(any(windows, test))]
mod messages;
#[cfg(any(windows, test))]
mod paths;
#[cfg(any(windows, test))]
mod placement;

#[cfg(not(windows))]
#[path = "other.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

pub use platform::{
    SET_UP_ELSEWHERE, audio, claim, console, dialog, inputs, locked, plain, prepare, version,
};

/// Shows a text to the user in a window of the system's and returns when
/// they have put it away.
pub type Dialog = fn(&str);

/// Shows a folder to the user in the system's file manager. Does not wait
/// for that. What keeps it from happening goes into the log, and
/// [`NotShown`] is called.
pub type ShowFolder = fn(&Path, NotShown);

/// Told that the system did not show a folder, from whatever thread.
pub type NotShown = Arc<dyn Fn() + Send + Sync>;

/// The folder with the logs, and what shows it.
pub struct Logs {
    folder: PathBuf,
    show: ShowFolder,
    /// Whether the system did not show it when it was last asked to, and
    /// the user has not put the word about it away.
    not_shown: Arc<AtomicBool>,
}

impl Logs {
    pub fn new(folder: PathBuf, show: ShowFolder) -> Self {
        Self {
            folder,
            show,
            not_shown: Arc::default(),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Has the system show the folder. If it does not, the window of `ctx`
    /// is drawn anew, to say so: the user has clicked, and would otherwise
    /// see nothing happen.
    pub fn open(&self, ctx: &egui::Context) {
        self.put_away();
        let (not_shown, ctx) = (self.not_shown.clone(), ctx.clone());
        let tell = move || {
            not_shown.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        };
        (self.show)(&self.folder, Arc::new(tell));
    }

    /// Whether there is something to say about it.
    pub fn not_shown(&self) -> bool {
        self.not_shown.load(Ordering::Relaxed)
    }

    /// The user has read it, or tries once more.
    pub fn put_away(&self) {
        self.not_shown.store(false, Ordering::Relaxed);
    }
}

/// A place outside of this program where the user can put something right, or
/// find out more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The folder with the log of the setup.
    SetupFolder(PathBuf),
    /// The system's settings: of its sound, and of which programs may use the
    /// microphone.
    SoundSettings,
    PrivacySettings,
}

/// Shows such a place to the user, in the way of [`ShowFolder`].
pub type ShowPlace = fn(&Place, NotShown);

/// What shows them, and what became of that.
pub struct Guide {
    show: ShowPlace,
    /// The place that was not shown when it was last asked for, until the user
    /// has put the word about it away.
    not_shown: Arc<Mutex<Option<Place>>>,
}

impl Guide {
    pub fn new(show: ShowPlace) -> Self {
        Self {
            show,
            not_shown: Arc::default(),
        }
    }

    /// Has the system show `place`. If it does not, the window of `ctx` is
    /// drawn anew, to say so.
    pub fn show(&self, place: Place, ctx: &egui::Context) {
        self.put_away();
        let (not_shown, ctx, asked) = (self.not_shown.clone(), ctx.clone(), place.clone());
        let tell = move || {
            *not_shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(asked.clone());
            ctx.request_repaint();
        };
        (self.show)(&place, Arc::new(tell));
    }

    /// What there is something to say about.
    pub fn not_shown(&self) -> Option<Place> {
        let not_shown = self.not_shown.lock();
        not_shown.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The user has read it, or tries once more.
    pub fn put_away(&self) {
        *self
            .not_shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// What shows such places here, if the system has any.
pub fn guide() -> Option<Guide> {
    platform::guide().map(Guide::new)
}

/// What sets a microphone up for the window of `context`, if that is a step of
/// its own here.
pub fn attacher(context: &eframe::CreationContext<'_>) -> Option<Box<dyn Attacher>> {
    platform::attacher(context)
}

/// Where the logs of this program are, if it keeps any.
pub fn logs() -> Option<Logs> {
    logs_beside(logbook::file(), platform::folders())
}

fn logs_beside(file: Option<&Path>, show: Option<ShowFolder>) -> Option<Logs> {
    let folder = file?.parent()?.to_owned();
    show.map(|show| Logs::new(folder, show))
}

/// What Windows calls the adapter that draws on the processor. Through
/// OpenGL it shows up as well, and there does not say what it is.
const BY_THE_PROCESSOR: &str = "Microsoft Basic Render";

/// Whether an adapter is no hardware, but the processor.
fn is_the_processor(adapter: &wgpu::AdapterInfo) -> bool {
    adapter.device_type == wgpu::DeviceType::Cpu || adapter.name.contains(BY_THE_PROCESSOR)
}

/// What draws the window, if that is known.
fn adapter(context: &eframe::CreationContext<'_>) -> Option<wgpu::AdapterInfo> {
    let state = context.wgpu_render_state.as_ref();
    state.map(|state| state.adapter.get_info())
}

/// Whether the window is drawn by the processor, for which a frame is a lot
/// of work.
pub fn drawn_by_the_processor(context: &eframe::CreationContext<'_>) -> bool {
    adapter(context).as_ref().is_some_and(is_the_processor)
}

/// Takes note of the window that was opened.
pub fn opened(context: &eframe::CreationContext<'_>) {
    let drawn = adapter(context).as_ref().map(drawn_by);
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
        assert!(!drawn_by_the_processor(&context));
    }

    #[test]
    fn a_computer_without_a_graphics_card_draws_on_its_processor() {
        use wgpu::{Backend, DeviceType};
        for (name, backend, device_type, is_it) in [
            ("GeForce", Backend::Dx12, DeviceType::DiscreteGpu, false),
            ("GeForce", Backend::Gl, DeviceType::Other, false),
            ("llvmpipe", Backend::Vulkan, DeviceType::Cpu, true),
            (
                "Microsoft Basic Render Driver",
                Backend::Dx12,
                DeviceType::Cpu,
                true,
            ),
            (
                "D3D12 (Microsoft Basic Render Driver)",
                Backend::Gl,
                DeviceType::Other,
                true,
            ),
        ] {
            let adapter = graphics::tests::adapter(name, backend, device_type);
            assert_eq!(is_the_processor(&adapter), is_it, "{name}");
        }
    }

    #[test]
    fn the_logs_are_offered_where_there_are_any_and_something_to_show_them_with() {
        let file = Path::new("logs").join("window.log");
        let show: ShowFolder = |_, not_shown| not_shown();
        let logs = logs_beside(Some(&file), Some(show)).unwrap();
        assert_eq!(logs.folder(), Path::new("logs"));
        // With that and nothing else.
        logs.open(&egui::Context::default());
        assert!(logs.not_shown());
        assert!(logs_beside(None, Some(show)).is_none());
        assert!(logs_beside(Some(&file), None).is_none());
        assert_eq!(platform::folders().is_some(), cfg!(windows));
    }

    #[test]
    fn a_window_at_rest_is_drawn_anew_to_say_that_a_folder_was_not_shown() {
        use std::sync::Mutex;
        static LATER: Mutex<Option<NotShown>> = Mutex::new(None);
        let ctx = egui::Context::default();
        let asked = Arc::new(AtomicBool::new(false));
        let heard = asked.clone();
        ctx.set_request_repaint_callback(move |_| heard.store(true, Ordering::Relaxed));
        let logs = Logs::new("logs".into(), |_, not_shown| {
            *LATER.lock().unwrap() = Some(not_shown);
        });
        logs.open(&ctx);
        assert!(!logs.not_shown() && !asked.load(Ordering::Relaxed));
        // The system takes its time to say no.
        let not_shown = LATER.lock().unwrap().take().unwrap();
        std::thread::spawn(move || not_shown()).join().unwrap();
        assert!(logs.not_shown() && asked.load(Ordering::Relaxed));
        // Asked once more, nothing is known yet.
        logs.open(&ctx);
        assert!(!logs.not_shown());
    }

    #[test]
    fn a_place_that_the_system_does_not_show_is_remembered_until_the_next_try() {
        let guide = Guide::new(|place, not_shown| {
            if *place != Place::PrivacySettings {
                not_shown();
            }
        });
        for place in [Place::SetupFolder("setup".into()), Place::SoundSettings] {
            let ctx = egui::Context::default();
            let asked = Arc::new(AtomicBool::new(false));
            let heard = asked.clone();
            ctx.set_request_repaint_callback(move |_| heard.store(true, Ordering::Relaxed));
            guide.show(place.clone(), &ctx);
            assert_eq!(guide.not_shown(), Some(place));
            assert!(asked.load(Ordering::Relaxed), "it is not drawn anew");
        }
        let ctx = egui::Context::default();
        guide.show(Place::PrivacySettings, &ctx);
        assert_eq!(guide.not_shown(), None);
        guide.show(Place::SoundSettings, &ctx);
        guide.put_away();
        assert_eq!(guide.not_shown(), None);
    }

    #[test]
    fn a_microphone_is_set_up_from_the_window_only_where_that_is_a_step_of_its_own() {
        // There is no window behind this one that Windows could ask in front of.
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        assert!(attacher(&context).is_none());
        assert_eq!(guide().is_some(), cfg!(windows));
    }

    #[test]
    fn the_system_has_a_name() {
        assert!(!version().is_empty());
    }
}
