//! The window: state, per-frame housekeeping and the overall layout.

use std::io::Write;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use deinklang_dsp::util::SILENCE_DB;
use deinklang_engine::identity::{ID, NAME};
use deinklang_engine::{InputDevice, MeterSnapshot, SAMPLE_RATE};
use deinklang_service::attach::offer::Remedy;
use deinklang_service::attach::{Attacher, Call, Occasion, Reach, Sight, Stage, call};
use deinklang_service::client::Notify;
use deinklang_service::link::{Line, Link, Outage};
use deinklang_service::proto::{
    self, AudioState, Delivery, Event, Everything, HandOver, Notice, ProcessorTrouble, Request,
    Trouble, Welcome,
};
use deinklang_text::{Amount, Language, Message, Preference, Texts};
use eframe::egui::{self, Align, Align2, Color32, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use eframe::egui_wgpu::WgpuError;

use crate::attach::{self, Act, Around, Press, SettingUp, View};
use crate::config::Config;
use crate::spectrum::Spectrum;
use crate::strokes::Strokes;
use crate::widgets::{self, ButtonKind, METER_FLOOR_DB};
use crate::wizard::{Phase, Wizard};
use crate::{explain, icon, logbook, menu, names, native, panels, setting_up, theme};

/// Space around and between the cards.
pub const GAP: f32 = 14.0;
const MARGIN: f32 = 16.0;
const TOP_BAR_HEIGHT: f32 = 40.0;
const METERS_WIDTH: f32 = 136.0;
const CHAIN_HEIGHT: f32 = 70.0;
const SIMPLE_CONTROLS_HEIGHT: f32 = 230.0;
const EXPERT_CONTROLS_HEIGHT: f32 = 372.0;
/// Size of the window when it opens.
pub const WINDOW_SIZE: [f32; 2] = [1120.0, 800.0];
/// The smallest the window can be made. A screen of 1920x1080 at 150 %, as
/// laptops have it, leaves about 634 below a title bar and above the
/// taskbar, and the controls of the simple view have to be complete there.
pub const MIN_WINDOW_SIZE: [f32; 2] = [1060.0, 620.0];
/// What the tone curve keeps of the height when it gets tight: the expert
/// view scrolls, so it gives way.
const MIN_TONE_HEIGHT: f32 = 130.0;

/// Space between the line next to the name and the controls to its right.
const TAGLINE_CLEARANCE: f32 = 24.0;

/// How wide the name of the microphone in the top bar is.
const INPUT_WIDTH: f32 = 310.0;

/// How wide the button on the banner is at the least.
const LEAST_REMEDY_WIDTH: f32 = 134.0;

/// How long after one frame the next one comes while meters or spectrum move.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// The same where the processor draws the window, for want of a graphics
/// adapter. In the virtual machine this was tried in, one frame took a second
/// of processor time, spread over several processors, and the voice chain and
/// whatever the user is playing need that more.
const SLOW_FRAME_INTERVAL: Duration = Duration::from_millis(500);
/// How often the window is drawn at the least while a setup works or what it did
/// is looked for: a bar moves then, and the page says how far things are. That
/// goes on for minutes.
const SETUP_INTERVAL: Duration = Duration::from_millis(250);
/// The same where the processor draws the window. The setup is measuring sound
/// meanwhile, and needs it more.
const SLOW_SETUP_INTERVAL: Duration = Duration::from_secs(1);
/// How often a window that nobody can see looks for what becomes of a setup.
const UNSEEN_SETUP_INTERVAL: Duration = Duration::from_secs(1);
/// How often the microphones are listed anew while the card to choose one from
/// is on display, in seconds: one that is plugged in appears by itself.
const LISTS_EVERY_S: f64 = 2.0;
/// How soon a window that nobody can see looks after itself again, at the
/// soonest. eframe lets a minimised one do so no more often than this.
const UNSEEN_INTERVAL: Duration = Duration::from_millis(100);
/// How many passes in a row have to go by without a frame until the
/// window is taken for one that nobody can see, although the system does
/// not say so. After a hitch there is one such pass; two in a row mean
/// that no frame was wanted for half a second.
const PASSES_WITHOUT_A_FRAME: u32 = 2;
/// The longest step of time the displays move by at once, unless the frames
/// are further apart than that. After a longer pause they go on from where
/// they were, and do not jump.
const LONGEST_STEP_S: f64 = 0.1;

/// How long the window may be looking for the service before its controls
/// are dimmed. Finding one that runs, or starting one, takes less on any
/// ordinary day, and a window that opens dimmed for a moment every time
/// would look broken.
const DIM_AFTER_S: f64 = 0.5;

/// Whether the controls are offered. They are only while there is a
/// service to take what is set with them: what cannot take effect, and
/// could not be kept either, is not offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Offer {
    Usable,
    /// Not to be used, for what should be a moment: they look as always.
    Held,
    /// Not to be used, and shown to be.
    Dimmed,
}

impl Offer {
    /// What a window offers that has been without a line for `waited`
    /// seconds, if it is without one.
    fn of(line: &Line, welcomed: bool, waited: f64) -> Self {
        match line {
            Line::Up if welcomed => Self::Usable,
            Line::Up | Line::Connecting if waited < DIM_AFTER_S => Self::Held,
            // The banner says why; no need to wait and see.
            Line::Up | Line::Connecting | Line::Down(_) => Self::Dimmed,
        }
    }
}

/// How often the window is drawn at the most, where it is not the user who
/// moves something. The window and what wakes it share one.
#[derive(Clone)]
pub struct Pace {
    interval: Duration,
    /// When the window last looked after itself.
    passed: Arc<Mutex<Option<Instant>>>,
    /// Whether a setup is at work, which needs the processor more than the
    /// displays do.
    spares: Arc<AtomicBool>,
}

impl Pace {
    /// `by_the_processor` says whether that is what draws the window.
    pub fn new(by_the_processor: bool) -> Self {
        Self {
            interval: if by_the_processor {
                SLOW_FRAME_INTERVAL
            } else {
                FRAME_INTERVAL
            },
            passed: Arc::default(),
            spares: Arc::default(),
        }
    }

    /// Tells it whether a setup is at work.
    fn spare(&self, at_work: bool) {
        self.spares.store(at_work, Ordering::Relaxed);
    }

    /// How long until the next picture of a setup at work.
    fn of_a_setup(&self) -> Duration {
        if self.interval < SETUP_INTERVAL {
            SETUP_INTERVAL
        } else {
            SLOW_SETUP_INTERVAL
        }
    }

    fn pass(&self) {
        *self.last() = Some(Instant::now());
    }

    /// How long what has arrived now waits to be shown. At the rate of the
    /// displays the service has something new again and again, which must
    /// not come on top of the frames that are due anyway.
    fn wait(&self) -> Duration {
        self.left(self.last().map(|at| at.elapsed()))
    }

    /// What is left of the interval, `since` the last frame.
    fn left(&self, since: Option<Duration>) -> Duration {
        let interval = if self.spares.load(Ordering::Relaxed) {
            self.of_a_setup()
        } else {
            self.interval
        };
        since.map_or(Duration::ZERO, |since| interval.saturating_sub(since))
    }

    fn last(&self) -> MutexGuard<'_, Option<Instant>> {
        self.passed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What there is to show while no audio arrives.
const NOTHING: MeterSnapshot = MeterSnapshot {
    input_peak_db: SILENCE_DB,
    input_rms_db: SILENCE_DB,
    output_peak_db: SILENCE_DB,
    output_rms_db: SILENCE_DB,
    gate_db: 0.0,
    compressor_db: 0.0,
    deesser_db: 0.0,
    limiter_db: 0.0,
    leveller_db: 0.0,
    voice: 0.0,
    active: false,
};

/// How close to what was measured a display has to be to have arrived there:
/// less than a pixel.
const ARRIVED_DB: f32 = 0.1;

/// One level meter with the usual ballistics: quick up, slow down, and a
/// line that remembers the highest peak for a moment.
#[derive(Clone, Copy)]
pub struct Level {
    pub rms: f32,
    pub peak: f32,
    pub hold: f32,
    hold_age: f32,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            rms: SILENCE_DB,
            peak: SILENCE_DB,
            hold: SILENCE_DB,
            hold_age: 0.0,
        }
    }
}

impl Level {
    const HOLD_S: f32 = 1.2;
    const FALL_DB_PER_S: f32 = 36.0;

    /// Whether what is seen of it has arrived at these levels.
    fn shows(&self, rms_db: f32, peak_db: f32) -> bool {
        let seen = |level: f32| level.max(METER_FLOOR_DB);
        let there = |level, goal| (seen(level) - seen(goal)).abs() < ARRIVED_DB;
        there(self.rms, rms_db) && there(self.peak, peak_db) && there(self.hold, peak_db)
    }

    fn update(&mut self, rms_db: f32, peak_db: f32, dt: f32) {
        let fall = Self::FALL_DB_PER_S * dt;
        self.peak = peak_db.max(self.peak - fall);
        self.rms = if rms_db > self.rms {
            self.rms + (rms_db - self.rms) * (dt * 25.0).min(1.0)
        } else {
            rms_db.max(self.rms - fall)
        };
        if peak_db >= self.hold {
            self.hold = peak_db;
            self.hold_age = 0.0;
        } else {
            self.hold_age += dt;
            if self.hold_age > Self::HOLD_S {
                self.hold = peak_db.max(self.hold - fall);
            }
        }
    }
}

/// What the displays show right now.
#[derive(Clone, Copy, Default)]
pub struct MeterView {
    pub input: Level,
    pub output: Level,
    pub gate_db: f32,
    pub compressor_db: f32,
    pub deesser_db: f32,
    pub limiter_db: f32,
    /// What the leveller adds, in dB.
    pub leveller_db: f32,
}

impl MeterView {
    /// How fast a gain-reduction display falls back.
    const REDUCTION_FALL_DB_PER_S: f32 = 24.0;

    fn update(&mut self, snapshot: &MeterSnapshot, dt: f32) {
        self.input
            .update(snapshot.input_rms_db, snapshot.input_peak_db, dt);
        self.output
            .update(snapshot.output_rms_db, snapshot.output_peak_db, dt);
        let fall = Self::REDUCTION_FALL_DB_PER_S * dt;
        for (shown, new) in [
            (&mut self.gate_db, snapshot.gate_db),
            (&mut self.compressor_db, snapshot.compressor_db),
            (&mut self.deesser_db, snapshot.deesser_db),
            (&mut self.limiter_db, snapshot.limiter_db),
            (&mut self.leveller_db, snapshot.leveller_db),
        ] {
            *shown = new.max(*shown - fall);
        }
    }

    /// Whether everything that is seen has arrived at `goal`: then the next
    /// moment looks like this one, unless something else is measured.
    fn shows(&self, goal: &MeterSnapshot) -> bool {
        // They are on display as numbers with a tenth of a decibel.
        let there = |shown: f32, goal: f32| (shown - goal).abs() < ARRIVED_DB / 2.0;
        self.input.shows(goal.input_rms_db, goal.input_peak_db)
            && self.output.shows(goal.output_rms_db, goal.output_peak_db)
            && there(self.gate_db, goal.gate_db)
            && there(self.compressor_db, goal.compressor_db)
            && there(self.deesser_db, goal.deesser_db)
            && there(self.limiter_db, goal.limiter_db)
            && there(self.leveller_db, goal.leveller_db)
    }
}

/// The extremes of two moments that are shown as one: a window that is
/// drawn less often than the service measures loses no peak.
fn both(one: &MeterSnapshot, other: &MeterSnapshot) -> MeterSnapshot {
    MeterSnapshot {
        input_peak_db: one.input_peak_db.max(other.input_peak_db),
        input_rms_db: one.input_rms_db.max(other.input_rms_db),
        output_peak_db: one.output_peak_db.max(other.output_peak_db),
        output_rms_db: one.output_rms_db.max(other.output_rms_db),
        gate_db: one.gate_db.max(other.gate_db),
        compressor_db: one.compressor_db.max(other.compressor_db),
        deesser_db: one.deesser_db.max(other.deesser_db),
        limiter_db: one.limiter_db.max(other.limiter_db),
        leveller_db: one.leveller_db.max(other.leveller_db),
        voice: one.voice.max(other.voice),
        active: one.active || other.active,
    }
}

/// How the audio side is doing, for the status display.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Running,
    /// All is well, and no other program is recording.
    Ready,
    /// The microphone is being opened, or the service looked for.
    Connecting,
    /// No microphone has been set up yet.
    NotAttached,
    /// A setup is at work on the microphone, whoever began it.
    SettingUp(Stage),
    Failed(Trouble),
    /// There is no line to the service that does the processing.
    Offline(Outage),
}

/// What the banner says.
struct Problem {
    words: String,
    /// Of the banner: what is no fault is not said in red.
    color: Color32,
    help: Help,
}

/// What can be done about it, right there on the banner.
#[derive(Clone, Copy)]
enum Help {
    /// Try to get the line to the service back, with a button that reads
    /// like this.
    Line(Message<'static>),
    /// Open the microphone again.
    Microphone,
    /// What the table of [`attach::offer`](deinklang_service::attach::offer)
    /// has for it.
    Remedy(Remedy),
    /// Nothing but to have read it: a click puts it away.
    PutAway(Read),
    /// Nothing. It goes when what it speaks of does.
    Nothing,
}

/// Which message a click on the banner puts away: the one on display, and
/// not another that waits behind it.
#[derive(Clone, Copy)]
enum Read {
    /// That the system did not show the folder with the logs.
    Logs,
    /// That the system did not show another place the window has sent the user
    /// to.
    Place,
    /// [`App::notice`].
    Notice,
    /// [`App::left_behind`].
    LeftBehind,
}

/// What the window is waiting for while its service has not said yet
/// whether it takes what the window offers it ([`Request::HandOver`]).
struct Offering {
    /// Whether everything the window shows may be newer than what any
    /// service has written, and not only what differs from what the
    /// window last agreed on with one.
    everything: bool,
    /// What the service has reported meanwhile of passing on the
    /// original. It may be from before the offer, so it is not shown
    /// until the answer is there.
    bypass: Option<bool>,
}

impl Offering {
    const fn of(everything: bool) -> Self {
        Self {
            everything,
            bypass: None,
        }
    }
}

/// Tells the window the time: seconds on a steady clock. egui has one too,
/// but it stands still while the window cannot be seen.
type Clock = Box<dyn Fn() -> f64>;

pub struct App {
    /// The configuration as the controls show it.
    pub config: Config,
    /// The configuration this window and its service last agreed on: the
    /// one the service was given or has reported, and before there was a
    /// service, the one the window read. What differs from it in `config`
    /// is what the user has set here and nobody has been told yet.
    sent: Config,
    /// The file `sent` is from, by the name a service gives it; none if
    /// it is kept in no file.
    origin: Option<String>,
    /// How many times this line's service has been given a configuration.
    changes: u64,
    /// Whether this line's service is to be offered what the window shows
    /// or what was set in it, or was and has not answered yet.
    offering: Option<Offering>,
    link: Box<dyn Link>,
    pub clock: Clock,
    pace: Pace,
    /// Whether the user has locked the screen ([`native::locked`]).
    locked: fn() -> bool,
    /// When the window last looked after itself ([`Self::pass`]).
    passed_at: Option<f64>,
    /// How many passes there have been since the last frame was drawn,
    /// while the system did not say that the window cannot be seen.
    without_a_frame: u32,
    /// Sees to it that no press is missed where frames are slow.
    strokes: Strokes,
    /// Whether the service was told that somebody looks at the displays.
    watching: bool,
    /// How the line was doing when this frame began. Everything a frame
    /// shows goes by this, so that it shows one state and not two: the
    /// line looks after itself on another thread.
    line: Line,
    /// Whether the service has ever said how things stand.
    welcomed: bool,
    /// Whether the controls are offered in this frame, and since when
    /// there has been no line, if there is none.
    offer: Offer,
    without_line_since: Option<f64>,
    /// The microphone that was asked for when the window was started,
    /// until the service has been told.
    input: Option<String>,
    /// The number of the measurement the assistant shows. Reports of an
    /// earlier one are not for it.
    measurement: u64,
    audio: AudioState,
    /// The rate the voice is processed at, in Hz.
    pub rate: u32,
    /// The microphone that is processed in place, if one is, and whether
    /// every program gets it that way.
    processed: Option<InputDevice>,
    reach: Reach,
    /// Whether an icon in the tray stands for the program, so that it can
    /// go on without a window.
    pub tray: bool,
    /// Where the logs are, if this program keeps any.
    pub logs: Option<native::Logs>,
    /// What sets a microphone up, where that is a step of its own and can be
    /// done from here.
    pub setting_up: Option<SettingUp>,
    /// What shows the user the places where they put something right.
    pub guide: Option<native::Guide>,
    /// When the microphones were listed last for the card to choose one from.
    listed_at: Option<f64>,
    pub devices: Vec<InputDevice>,
    /// What the service has measured last. It stands until the service says
    /// something else: of what does not change it says little.
    measured: MeterSnapshot,
    pub meters: MeterView,
    pub spectrum: Spectrum,
    pub wizard: Option<Wizard>,
    /// Whether the original is passed on, as the window shows it, and as
    /// the service was last told or has reported.
    pub bypass: bool,
    bypass_sent: bool,
    /// A problem worth showing that is not about audio (saving failed).
    pub notice: Option<Notice>,
    /// Whether the service this window is on has said that it could not
    /// write the settings, and has not said since that it could. Not
    /// what the window shows, which a click puts away, but what it
    /// knows: its service may have been told more than is in its file.
    unsaved: bool,
    /// Whether something that was set here was dropped because the next
    /// service kept another file ([`Self::arrive`]), and the user has
    /// not put away the word about it yet. It is shown where no other
    /// problem is, and said once more when the window goes
    /// ([`Self::leave`]).
    pub left_behind: bool,
    /// Says everything the window shows, in the language in force.
    pub texts: Texts,
    /// The languages the system says its user wants, the most wanted
    /// first. They decide while the language setting leaves it to them.
    wanted: Vec<String>,
    /// How other programs get the processed voice, for telling the user
    /// what to pick in them.
    pub delivery: Delivery,
    /// The audio side of an instance made for looking at the interface.
    #[cfg(test)]
    scripted: Option<deinklang_service::audio::Scripted>,
    /// What the audio side of such an instance was told other programs
    /// are to call it.
    #[cfg(test)]
    pub named: Option<deinklang_engine::Names>,
}

impl App {
    /// A window on the service at the other end of `link`. Until that
    /// says how things stand, the window shows `config`, which was read
    /// from `file`, if from any. `input` is the microphone to switch to,
    /// if one was asked for, and `wanted` are the languages the system
    /// says its user wants.
    pub fn new(
        link: Box<dyn Link>,
        config: Config,
        file: Option<String>,
        input: Option<String>,
        wanted: Vec<String>,
    ) -> Self {
        let texts = Texts::new(config.language.resolve(&wanted));
        // What a service on this system calls it, if it has a microphone of
        // its own. The service says so itself as soon as there is one.
        let name = names::in_the_language_of_the_system(&wanted).microphone;
        let opened = Instant::now();
        let mut app = Self {
            sent: config.clone(),
            origin: file,
            changes: 0,
            offering: None,
            config,
            line: link.line(),
            link,
            clock: Box::new(move || opened.elapsed().as_secs_f64()),
            pace: Pace::new(false),
            locked: native::locked,
            passed_at: None,
            without_a_frame: 0,
            strokes: Strokes::default(),
            watching: false,
            welcomed: false,
            offer: Offer::Held,
            without_line_since: None,
            input,
            measurement: 0,
            audio: AudioState::Connecting,
            // Until the service says otherwise.
            rate: SAMPLE_RATE,
            processed: None,
            reach: Reach::Every,
            tray: false,
            logs: None,
            setting_up: None,
            guide: None,
            listed_at: None,
            devices: Vec::new(),
            measured: NOTHING,
            meters: MeterView::default(),
            spectrum: Spectrum::new(),
            wizard: None,
            bypass: false,
            bypass_sent: false,
            notice: None,
            unsaved: false,
            left_behind: false,
            texts,
            wanted,
            delivery: Delivery::Virtual { name },
            #[cfg(test)]
            scripted: None,
            #[cfg(test)]
            named: None,
        };
        // A service in the same process has said how things stand
        // already. Any other is heard from once it is found.
        if let Some(Event::Welcome(welcome)) = app.link.next_event() {
            app.arrive(*welcome);
        }
        app.offer = Offer::of(&app.line, app.welcomed, 0.0);
        app
    }

    /// An instance on a service of its own, in the same process, whose
    /// audio side is `scripted`, with an icon in the tray or without.
    #[cfg(test)]
    fn scripted(
        scripted: deinklang_service::audio::Scripted,
        config: Config,
        path: Option<PathBuf>,
        wanted: Vec<String>,
        tray: bool,
    ) -> Self {
        let mut named = None;
        let audio = |names: deinklang_engine::Names| {
            if let Delivery::Virtual { name } = &mut scripted.script().delivery {
                name.clone_from(&names.microphone);
            }
            named = Some(names);
            scripted.clone()
        };
        let file = path.as_ref().map(|path| path.display().to_string());
        let link = crate::line::local(audio, &config, path, &wanted);
        link.set_tray(tray);
        let mut app = Self::new(Box::new(link), config, file, None, wanted);
        app.scripted = Some(scripted);
        app.named = named;
        app
    }

    /// An instance whose audio side shows the given status and plays back
    /// what it is told to; it never touches audio or the disk. Its system
    /// does not say which language its user wants.
    #[cfg(test)]
    pub fn preview(config: Config, status: Status) -> Self {
        let state = match status {
            Status::Running => AudioState::Running,
            Status::Ready => AudioState::Ready,
            Status::Connecting => AudioState::Connecting,
            Status::NotAttached => AudioState::NotAttached,
            Status::SettingUp(stage) => AudioState::SettingUp(stage),
            Status::Failed(trouble) => AudioState::Failed(trouble),
            Status::Offline(outage) => return Self::offline(config, outage),
        };
        let scripted = deinklang_service::audio::Scripted::new(state);
        Self::scripted(scripted, config, None, Vec::new(), false)
    }

    /// Like [`Self::preview`], where the system processes `microphone`
    /// itself.
    #[cfg(test)]
    pub fn preview_in_place(
        config: Config,
        state: AudioState,
        microphone: Option<InputDevice>,
        reach: Reach,
    ) -> Self {
        let scripted = deinklang_service::audio::Scripted::new(state);
        {
            let mut script = scripted.script();
            script.delivery = Delivery::Direct;
            script.processed = microphone;
            script.reach = reach;
        }
        Self::scripted(scripted, config, None, Vec::new(), false)
    }

    /// Like [`Self::preview`] with audio running, where an icon in the tray
    /// stands for the program, and other programs get the voice by way of
    /// `delivery`.
    #[cfg(test)]
    pub fn preview_with_tray(config: Config, delivery: Delivery) -> Self {
        let scripted = deinklang_service::audio::Scripted::new(AudioState::Running);
        scripted.script().delivery = delivery;
        Self::scripted(scripted, config, None, Vec::new(), true)
    }

    /// An instance whose line to the service is down for good.
    #[cfg(test)]
    fn offline(config: Config, outage: Outage) -> Self {
        struct Down(Outage);

        impl Link for Down {
            fn send(&mut self, _request: Request) -> bool {
                false
            }
            fn advance(&mut self, _now: f64) {}
            fn next_event(&mut self) -> Option<Event> {
                None
            }
            fn close(&mut self) {}
            fn line(&self) -> Line {
                Line::Down(self.0.clone())
            }
            fn retry(&mut self) {}
        }

        let mut app = Self::new(Box::new(Down(outage)), config, None, None, Vec::new());
        // Nothing reads its script: there is nobody to play it.
        app.scripted = Some(crate::cli::testing::unheard());
        app
    }

    /// An instance on `link` that read `config` from `file` and was asked
    /// to use the microphone `input`, with a script that is `scripted`'s
    /// to look at.
    #[cfg(test)]
    pub fn on_line(
        link: Box<dyn Link>,
        config: Config,
        file: Option<String>,
        input: Option<String>,
        scripted: deinklang_service::audio::Scripted,
    ) -> Self {
        let mut app = Self::new(link, config, file, input, Vec::new());
        app.scripted = Some(scripted);
        app
    }

    /// Like [`Self::preview`] with audio running, but keeping its
    /// configuration in a file.
    #[cfg(test)]
    pub fn preview_with_file(config: Config, path: PathBuf) -> Self {
        let scripted = deinklang_service::audio::Scripted::new(AudioState::Running);
        Self::scripted(scripted, config, Some(path), Vec::new(), false)
    }

    /// Like [`Self::preview`] with audio running, on a system that says
    /// its user wants the languages `wanted`.
    #[cfg(test)]
    pub fn preview_on_system(config: Config, wanted: &[&str]) -> Self {
        let scripted = deinklang_service::audio::Scripted::new(AudioState::Running);
        let wanted = wanted.iter().map(|tag| (*tag).to_owned()).collect();
        Self::scripted(scripted, config, None, wanted, false)
    }

    /// The script of a [`Self::preview`] instance's audio side.
    #[cfg(test)]
    pub fn script(&self) -> std::sync::MutexGuard<'_, deinklang_service::audio::Script> {
        self.scripted
            .as_ref()
            .expect("an instance made by preview()")
            .script()
    }

    /// How things stood when the last frame began.
    pub fn status(&self) -> Status {
        match (&self.line, &self.audio) {
            (Line::Down(outage), _) => Status::Offline(outage.clone()),
            (Line::Connecting, _) | (Line::Up, AudioState::Connecting) => Status::Connecting,
            (Line::Up, AudioState::Running) => Status::Running,
            (Line::Up, AudioState::Ready) => Status::Ready,
            (Line::Up, AudioState::NotAttached) => Status::NotAttached,
            (Line::Up, AudioState::SettingUp(stage)) => Status::SettingUp(*stage),
            (Line::Up, AudioState::Failed(trouble)) => Status::Failed(trouble.clone()),
        }
    }

    /// Whether the window has no way to the sound of this system yet: not a
    /// fault, so it does not look like one.
    pub fn without_sound(&self) -> bool {
        self.status() == Status::Failed(Trouble::Engine(deinklang_engine::Error::Unsupported))
    }

    /// Whether there is no microphone the window could do anything with:
    /// none to measure, and none whose original could be heard. One that is
    /// processed in place can only be heard through what processes it.
    pub fn without_microphone(&self) -> bool {
        let status = self.status();
        let in_place = || {
            let faulted = Status::Failed(ProcessorTrouble::Faulted.into());
            let heard = matches!(status, Status::Ready | Status::Running) || status == faulted;
            !heard || self.setting_up.as_ref().is_some_and(SettingUp::is_at_work)
        };
        self.without_sound()
            || status == Status::NotAttached
            || (self.delivery == Delivery::Direct && in_place())
    }

    /// How the audio side is doing, as far as the window can know.
    fn audio_now(&self) -> &AudioState {
        match self.line {
            Line::Up => &self.audio,
            Line::Connecting | Line::Down(_) => &AudioState::Connecting,
        }
    }

    /// What to call the way to take the processing off the microphone, if that
    /// can be done from here now.
    pub fn removal(&self) -> Option<Message<'static>> {
        let setting_up = self.setting_up.as_ref()?;
        let offered = !setting_up.is_at_work() && setting_up.offer(self.audio_now()).removes;
        offered.then(|| setting_up.label(&Press::Remove))
    }

    /// The page of the dialog around setting up, if one is on display.
    pub fn page(&self) -> Option<View> {
        let around = Around {
            texts: self.texts,
            state: self.audio_now(),
            processed: self.processed.as_ref(),
        };
        self.setting_up.as_ref()?.view((self.clock)(), &around)
    }

    /// Does what the user has pressed on the card, on the banner, behind the
    /// gear or in the dialog around setting up.
    pub fn press(&mut self, ctx: &egui::Context, press: Press) {
        let (now, state) = ((self.clock)(), self.audio_now().clone());
        let Some(setting_up) = &mut self.setting_up else {
            return;
        };
        let act = setting_up.press(press, now, &state, self.processed.as_ref());
        // It is drawn as it is now, whatever comes of the press.
        ctx.request_repaint();
        let place = match act {
            None => None,
            // The setup needs the microphone, and stops the sound.
            Some(Act::Begun) => return self.close_calibration(),
            Some(Act::Calibrate) => {
                self.close_calibration();
                self.wizard = Some(Wizard::new());
                return;
            }
            Some(Act::OwnLog) => return self.logs.iter().for_each(|logs| logs.open(ctx)),
            Some(Act::SetupFolder) => setting_up.folder().map(native::Place::SetupFolder),
            Some(Act::SoundSettings) => Some(native::Place::SoundSettings),
            Some(Act::PrivacySettings) => Some(native::Place::PrivacySettings),
        };
        for (guide, place) in self.guide.iter().zip(place) {
            guide.show(place, ctx);
        }
    }

    /// What there is to say about a folder or a page that the system did not
    /// show when the user asked for it a moment ago.
    pub fn not_shown(&self) -> Option<String> {
        self.what_was_not_shown().map(|(words, _)| words)
    }

    fn what_was_not_shown(&self) -> Option<(String, Read)> {
        let texts = self.texts;
        if let Some(logs) = self.logs.as_ref().filter(|logs| logs.not_shown()) {
            let folder = &logs.folder().display().to_string();
            return Some((texts.say(Message::LogFolderNotShown { folder }), Read::Logs));
        }
        let words = match self.guide.as_ref()?.not_shown()? {
            native::Place::SetupFolder(folder) => {
                let folder = &folder.display().to_string();
                texts.say(Message::SetupFolderNotShown { folder })
            }
            native::Place::SoundSettings => texts.say(Message::SoundSettingsNotShown),
            native::Place::PrivacySettings => texts.say(Message::PrivacySettingsNotShown),
        };
        Some((words, Read::Place))
    }

    /// What the microphone that is processed in place is called.
    pub fn name_of_processed(&self) -> String {
        explain::processed(self.texts, self.processed.as_ref())
    }

    /// Delay the processing adds with the stages that are switched on, in
    /// milliseconds.
    pub fn latency_ms(&self) -> f32 {
        let rate = self.rate as f32;
        self.config.effective_settings().latency_samples(rate) as f32 * 1000.0 / rate
    }

    /// Asks for the microphones that are plugged in right now.
    pub fn refresh_devices(&mut self) {
        self.link.send(Request::ListInputs);
    }

    pub fn select_input(&mut self, input: Option<String>) {
        // The service opens the other microphone when it learns of it.
        self.config.input = input;
    }

    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass = bypass;
        self.send_bypass();
    }

    /// Makes what is added to `ui` from here on as usable as the line
    /// allows: without a service to take it, nothing can be set.
    pub fn withhold(&self, ui: &mut Ui) {
        match self.offer {
            Offer::Usable => {}
            Offer::Held => {
                ui.disable();
                ui.set_opacity(1.0);
            }
            Offer::Dimmed => ui.disable(),
        }
    }

    /// Starts (or restarts) the measurement the assistant is showing.
    pub fn start_calibration(&mut self) {
        if let Some(wizard) = &mut self.wizard {
            wizard.show(Phase::Silence, 0.0);
            self.measurement += 1;
            let id = self.measurement;
            self.link.send(Request::StartCalibration { id });
        }
    }

    pub fn close_calibration(&mut self) {
        if self.wizard.take().is_some() {
            let id = self.measurement;
            self.link.send(Request::EndCalibration { id });
        }
    }

    /// Takes in what the service says when a line to it has come up.
    ///
    /// Whose settings count is decided here, and by one rule: a service
    /// knows best what is in its file. The window shows what the service
    /// has, and hands it one of three things.
    ///
    /// **Everything it shows**, where that can be the newest there is
    /// and the service cannot have it. It is an offer: if somebody else
    /// tells the service anything before it arrives, the service takes of
    /// it only what nobody was told yet ([`HandOver`]). The window goes
    /// on showing what it does until the service has answered, and then
    /// shows what the service has. All of this has to hold:
    ///
    /// * It is not the first service this window meets. What a window
    ///   read from a file itself is older than what any service read.
    /// * The service keeps the file the window's settings are from
    ///   ([`ServiceInfo::keeps`]).
    /// * Nobody has told the service anything
    ///   ([`ServiceInfo::untouched`]): it has what was in the file.
    /// * The service before may have been told something that is not in
    ///   the file. It went without a word, and this line took its place
    ///   by itself and at once ([`Link::follows_a_crash`]); or it said
    ///   that it could not write the file, and never that it could; or
    ///   it kept no file; or it was to be offered everything for one of
    ///   these reasons, and its line never took the offer. An offer that
    ///   the line took is not meant, answered or not.
    ///
    /// **What nobody was told yet**, set in what the service has, in
    /// every other case on the same file. That is what was set here in
    /// the frame in which the line went down; nothing else can be, see
    /// [`Offer`]. A service that ended in order has written everything
    /// it was told, so the window knows nothing that the file does not,
    /// and the file may have changed since: somebody edited it, or
    /// another window set something on another service. The same goes
    /// for a line that the user asked for with the button, however the
    /// service before had ended: that can be any time later. This is an
    /// offer as well. Another window may have set something since the
    /// welcome, and the report of it is still on its way: the service
    /// sets in what it has only what is new here.
    ///
    /// **Nothing**, if the service keeps another file. What was set
    /// here and nobody was told was set in the settings of the file
    /// before: it is dropped, and the window says so until the user
    /// puts that away, or else when it goes ([`Self::left_behind`]).
    /// Nothing of one file reaches another, not even one control.
    ///
    /// The microphone that was asked for when the window was started is
    /// no setting of any file: it is asked of whatever service comes
    /// first.
    ///
    /// [`ServiceInfo::keeps`]: deinklang_service::proto::ServiceInfo::keeps
    /// [`ServiceInfo::untouched`]: deinklang_service::proto::ServiceInfo::untouched
    fn arrive(&mut self, welcome: Welcome) {
        let first = !self.welcomed;
        self.welcomed = true;
        let service = &welcome.service;
        let same_file = service.keeps(self.origin.as_deref());
        // Whether there can be something that is not in the file: told
        // to the service before, or in an offer that its line did not
        // take. One that the line took does not count.
        let ahead = self.link.follows_a_crash()
            || self.unsaved
            || self.origin.is_none()
            || self.everything_to_be_offered();
        let theirs = *welcome.config;
        self.offering = None;
        if !first && same_file && service.untouched && ahead {
            // Everything stays as the window shows it, and is offered by
            // the pass this is a part of. What the window knows of the
            // service before stays true until then.
            self.offering = Some(Offering::of(true));
        } else {
            if same_file {
                self.take_config(theirs);
            } else {
                self.left_behind |= self.unsent();
                self.config = theirs.clone();
                self.sent = theirs;
                self.bypass = self.bypass_sent;
            }
            self.take_bypass(welcome.status.bypass);
            self.unsaved = welcome.notice.is_some();
        }
        self.origin.clone_from(&service.config_file);
        // The service counts the changes of this line, from none.
        self.changes = 0;
        if let Some(input) = self.input.take() {
            self.config.input = Some(input);
        }
        if self.offering.is_none() && self.unsent() {
            self.offering = Some(Offering::of(false));
        }
        self.take_audio(welcome.status);
        self.notice = welcome.notice;
        self.delivery = welcome.delivery;
        // A measurement does not outlast the line it ran on, also if no
        // frame was drawn between that line and this one.
        self.wizard = None;
        // It reports the displays to nobody who has not asked for them.
        self.watching = false;
        self.link.send(Request::ListInputs);
    }

    /// Shows how the audio side is doing.
    fn take_audio(&mut self, status: proto::Status) {
        self.audio = status.audio;
        self.rate = status.rate;
        self.processed = status.processed;
        self.reach = status.reach;
        self.tray = status.tray;
    }

    /// Whether anything is set here that no service was told.
    fn unsent(&self) -> bool {
        self.config != self.sent || self.bypass != self.bypass_sent
    }

    /// Shows the configuration the service has, with what was set here
    /// and nobody was told yet set in it.
    fn take_config(&mut self, theirs: Config) {
        self.config = theirs.with_changes(&self.sent, &self.config);
        self.sent = theirs;
    }

    /// Shows whether the service passes on the original, unless it is
    /// still to be told otherwise.
    fn take_bypass(&mut self, theirs: bool) {
        if self.bypass == self.bypass_sent {
            self.bypass = theirs;
        }
        self.bypass_sent = theirs;
    }

    /// Whether the service is still to be made an offer.
    fn to_be_offered(&self) -> bool {
        self.offering.is_some() && self.changes == 0
    }

    /// Whether that is an offer of everything the window shows. One of
    /// what was set here alone says nothing about the rest: that is what
    /// some service had, and its file may be newer by now.
    fn everything_to_be_offered(&self) -> bool {
        self.to_be_offered() && self.offering.as_ref().is_some_and(|o| o.everything)
    }

    /// Hands the service what the controls have changed since it was
    /// last told, or since it said how things stand.
    ///
    /// Not before the service has said how things stand, and only what
    /// the line takes: without a line it takes nothing. There is next to
    /// nothing to hand over then, because the controls cannot be used
    /// (see [`Offer`]): at the most what was set in the frame in which
    /// the line went down. That is kept, and handed to the next service
    /// as a change to what that one has, if it keeps the same file
    /// ([`Self::arrive`]). The window writes no file itself: a file
    /// belongs to the service that keeps it.
    ///
    /// While the service has not said yet whether it takes what it was
    /// offered, a change is an offer too: the window does not know what
    /// the service has, and must not put anything else in its place.
    fn send_changes(&mut self) {
        let changed = self.config != self.sent || self.to_be_offered();
        if self.welcomed && changed {
            if self.offering.is_some() {
                self.send_offer();
            } else if self
                .link
                .send(Request::SetConfig(Box::new(self.config.clone())))
            {
                self.sent = self.config.clone();
                self.changes += 1;
            }
        }
        self.send_bypass();
    }

    fn send_offer(&mut self) {
        let shown = Everything {
            config: self.config.clone(),
            bypass: self.bypass,
        };
        let agreed = Everything {
            config: self.sent.clone(),
            bypass: self.bypass_sent,
        };
        if self
            .link
            .send(Request::HandOver(Box::new(HandOver { shown, agreed })))
        {
            if self.offering.as_ref().is_some_and(|o| o.everything) {
                // From here on it is this service that knows it.
                self.unsaved = false;
            }
            self.sent = self.config.clone();
            self.bypass_sent = self.bypass;
            self.changes += 1;
        }
    }

    fn send_bypass(&mut self) {
        let changed = self.welcomed && self.bypass != self.bypass_sent;
        if changed && self.link.send(Request::SetBypass(self.bypass)) {
            self.bypass_sent = self.bypass;
        }
    }

    /// The end of the window: what the last frame changed is handed
    /// over, and the line closed. If there is no line and something was
    /// set that no service has heard of (see [`Self::send_changes`]), it
    /// is lost with the window, and `log` is told: nothing a user has
    /// set goes without a word. The same is said of what was dropped on
    /// the way to a service on another file ([`Self::left_behind`]),
    /// unless the user has put the word about it away: the window may
    /// have had something more pressing to show in its place, or no
    /// frame at all since.
    pub fn leave(&mut self, log: &mut dyn Write) {
        self.send_changes();
        let unsent = self.unsent() || self.to_be_offered();
        if unsent || self.input.is_some() || self.left_behind {
            let problem = &self.texts.say(Message::NotHandedOver);
            let complaint = self.texts.say(Message::Complaint {
                program: ID,
                problem,
            });
            // If nobody reads it there is nothing to do about that.
            let _ = writeln!(log, "{complaint}");
        }
        self.link.close();
    }

    /// Everything that happens besides drawing: before each frame, and
    /// from time to time while the window is minimised or covered and no
    /// frame is drawn. In that case nothing of `ctx` is of now but what it
    /// says about the window itself.
    ///
    /// A request to close the window needs nothing here. The window goes
    /// after this pass, seen or not, unless it is told to stay, and
    /// [`Self::leave`] hands over what is left.
    fn tick(&mut self, ctx: &egui::Context) {
        // Windows does not call a window hidden that is behind the lock.
        let visible = if (self.locked)() {
            Some(false)
        } else {
            ctx.input(|i| i.viewport().visible())
        };
        let seen = self.can_be_seen(visible);
        self.pace.pass();
        let offered = self.offer == Offer::Usable;
        let now = (self.clock)();
        self.pass(seen, now);
        self.look_after_the_setup(ctx, seen, now);
        self.pace.spare(self.has_a_setup());
        // A list that was open when the controls stopped being offered
        // goes with them: an entry in it is a control like any other,
        // and would set what nobody takes. Only the settings can be opened
        // again before that is over, and they withhold such entries.
        if offered && self.offer != Offer::Usable {
            egui::Popup::close_all(ctx);
        }
        ctx.request_repaint_after(self.due_in(seen));
    }

    /// Goes on with what the window does about setting up a microphone, also
    /// while nobody sees it.
    fn look_after_the_setup(&mut self, ctx: &egui::Context, seen: bool, now: f64) {
        let state = self.audio_now().clone();
        let own_log = self.logs.is_some();
        let runs = self.measured.active;
        let Some(setting_up) = &mut self.setting_up else {
            return;
        };
        let news = setting_up.pass(now, &state, runs, own_log);
        let choosing = seen && state == AudioState::NotAttached;
        if news.ended {
            // Whoever does something else meanwhile finds out that it is over.
            let in_front = ctx.input(|i| i.viewport().focused) == Some(true);
            let sight = if seen && in_front {
                Sight::InFront
            } else {
                Sight::Behind
            };
            if call(Occasion::Over, sight) == Call::AskForAttention {
                let kind = egui::UserAttentionType::Informational;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(kind));
            }
        }
        if news.another {
            // There is no sound to measure, and nothing in a list that is still
            // open can be used.
            self.close_calibration();
            egui::Popup::close_all(ctx);
        }
        if !choosing {
            self.listed_at = None;
        } else if self.listed_at.is_none_or(|at| now - at >= LISTS_EVERY_S) {
            self.listed_at = Some(now);
            self.refresh_devices();
        }
    }

    /// Whether somebody can see the window, as far as can be known. The
    /// `system` may say so. Not all do, and not of every way of being
    /// hidden: a Wayland compositor says nothing at all, and only asks for
    /// no more frames. Then eframe has the window look after itself
    /// without drawing it, again and again.
    fn can_be_seen(&mut self, system: Option<bool>) -> bool {
        if system == Some(false) {
            // It will say when that is over, too: nothing to count.
            self.without_a_frame = 0;
            return false;
        }
        let seen = self.without_a_frame < PASSES_WITHOUT_A_FRAME;
        self.without_a_frame = self.without_a_frame.saturating_add(1);
        seen
    }

    /// Takes note that a frame is drawn. If the pass before it took the
    /// window for hidden, the next one comes soon, so that the displays do
    /// not stand still in a window that is back on the screen.
    fn is_drawn(&mut self, ctx: &egui::Context) {
        if self.without_a_frame > PASSES_WITHOUT_A_FRAME {
            ctx.request_repaint_after(self.pace.interval);
        }
        self.without_a_frame = 0;
    }

    /// Whether the displays are on their way to what was measured last. Once
    /// they are there, it takes another measurement to move them, however
    /// good the sound is, and whoever has one wakes the window.
    fn moving(&self) -> bool {
        !self.meters.shows(&self.measured) || self.spectrum.moves()
    }

    /// Whether a setup is at work, or its page still looks for what came of it.
    fn has_a_setup(&self) -> bool {
        self.setting_up.as_ref().is_some_and(SettingUp::moves)
    }

    /// The same, or what a repair came to is to be seen without a page.
    fn awaits_a_setup(&self) -> bool {
        self.setting_up.as_ref().is_some_and(SettingUp::is_awaited)
    }

    /// How long the window can wait until it looks after itself again, if
    /// nothing arrives. What arrives wakes it, and so does the user.
    fn due_in(&self, seen: bool) -> Duration {
        let link = self.link.due_in();
        if !seen {
            let link = link.max(UNSEEN_INTERVAL);
            return if self.awaits_a_setup() {
                link.min(UNSEEN_SETUP_INTERVAL)
            } else {
                link
            };
        }
        let goes_on = if self.has_a_setup() {
            // Instead of the displays and not beside them: a removal does not
            // stop the sound at once, and while Windows asks for the permission
            // somebody can go on talking. The service in this process would
            // have its displays drawn as well for as long as there is sound.
            // Whatever else it has to do can wait for so long.
            self.pace.of_a_setup()
        } else if self.moving() {
            return self.pace.interval;
        } else if self.awaits_a_setup() {
            link.min(self.pace.of_a_setup())
        } else if self.listed_at.is_some() {
            link.min(Duration::from_secs_f64(LISTS_EVERY_S))
        } else {
            link
        };
        // The controls of a window without a line are dimmed after a while.
        let next = match (self.offer, self.without_line_since, self.passed_at) {
            (Offer::Held, Some(since), Some(now)) => goes_on.min(Duration::from_secs_f64(
                (since + DIM_AFTER_S - now).max(0.0),
            )),
            _ => goes_on,
        };
        next.max(self.pace.interval)
    }

    /// Tells the service whether to report what the displays show: only
    /// while somebody can see them. Also with a failed microphone, when
    /// the service has little to say: from what it does say the window
    /// knows that it is not stuck. Only a system without sound for this
    /// program, where the window is on its own, will never have any.
    fn watch(&mut self, seen: bool) {
        let watch = seen && !self.without_sound();
        if self.welcomed && self.watching != watch && self.link.send(Request::Watch(watch)) {
            self.watching = watch;
        }
    }

    /// Looks after the window at `now` seconds on its clock, whether or
    /// not it can be `seen`.
    fn pass(&mut self, seen: bool, now: f64) {
        let since = self.passed_at.replace(now).map_or(0.0, |then| now - then);
        let longest = LONGEST_STEP_S.max(self.pace.interval.as_secs_f64());
        let dt = since.clamp(0.0, longest) as f32;
        // Looked at before what has arrived is taken in: a line that is
        // up has said its welcome, so a frame that shows the line as up
        // shows what that service has.
        self.line = self.link.line();
        self.link.advance(now);

        // The extremes of all measurements that are shown as one.
        let mut extremes: Option<MeterSnapshot> = None;
        while let Some(event) = self.link.next_event() {
            match event {
                Event::Welcome(welcome) => {
                    self.arrive(*welcome);
                    // A welcome is of a line that is up, also if that
                    // line came up after this frame had looked.
                    self.line = Line::Up;
                }
                Event::Config { config, answered } => {
                    // Not if it is older than a change made here, whether
                    // that change is on its way or still to be sent. What
                    // answers an offer is taken also in the second case:
                    // the window learns from it what the service has, and
                    // the change is set in that.
                    let latest = answered == self.changes;
                    if latest && !self.to_be_offered() {
                        if let Some(offering) = self.offering.take() {
                            self.take_config(*config);
                            if let Some(bypass) = offering.bypass {
                                self.take_bypass(bypass);
                            }
                        } else if self.config == self.sent {
                            self.take_config(*config);
                        }
                    }
                }
                Event::Status(status) => {
                    // A status is also reported when something else than
                    // the original has changed.
                    if let Some(offering) = &mut self.offering {
                        offering.bypass = Some(status.bypass);
                    } else {
                        self.take_bypass(status.bypass);
                    }
                    self.take_audio(status);
                }
                Event::Notice(notice) => {
                    self.unsaved = notice.is_some();
                    self.notice = notice;
                }
                Event::Inputs { devices, default } => {
                    let now = (self.clock)();
                    if let Some(setting_up) = &mut self.setting_up {
                        setting_up.take_inputs(&devices, default, now);
                    }
                    self.devices = devices;
                }
                Event::Live(live) => {
                    self.measured = live.meters.unwrap_or(NOTHING);
                    let new = self.measured;
                    extremes = Some(extremes.map_or(new, |before| both(&before, &new)));
                    self.spectrum.set_bands(live.bands.as_deref());
                }
                Event::Calibration {
                    id,
                    phase,
                    progress,
                } => {
                    if let Some(wizard) = &mut self.wizard
                        && id == self.measurement
                    {
                        wizard.show(phase, progress);
                    }
                }
            }
        }
        // After what has arrived, so that a line that has just come up is
        // not told anything before its welcome was taken in.
        self.send_changes();
        self.watch(seen);
        if self.line == Line::Up {
            self.without_line_since = None;
        } else {
            // A measurement does not outlast the line it runs on.
            self.wizard = None;
            self.without_line_since.get_or_insert(now);
        }
        let waited = self.without_line_since.map_or(0.0, |since| now - since);
        // What is dimmed stays so until it can be used again: it does not
        // light up for an attempt to get the line back.
        let dimmed = self.offer == Offer::Dimmed;
        self.offer = match Offer::of(&self.line, self.welcomed, waited) {
            Offer::Held if dimmed => Offer::Dimmed,
            offer => offer,
        };
        // Nobody measures for this window, so what was measured last does not
        // hold any more.
        if self.line != Line::Up || !self.watching || !self.audio.has_sound() {
            self.measured = NOTHING;
            self.spectrum.set_bands(None);
        }
        if seen {
            self.meters.update(&extremes.unwrap_or(self.measured), dt);
            self.spectrum.update(dt);
        } else {
            // Whoever comes back is not shown how loud it was before.
            self.meters = MeterView::default();
            self.spectrum = Spectrum::new();
        }

        // The setting may have changed, in this window or in what the
        // service reported. What is drawn from here on is in the language
        // it asks for.
        let language = self.config.language.resolve(&self.wanted);
        self.texts = self.texts.in_language(language);
    }

    /// Draws one frame into `ui`, which is expected to span the window.
    fn draw(&mut self, ui: &mut Ui) {
        let window = ui.max_rect();
        ui.painter().rect_filled(window, 0.0, theme::BACKGROUND);
        let content = window.shrink(MARGIN);

        // Behind a dialog nothing can be used. egui sees to that for the pointer
        // and the keyboard, but would still offer it to a screen reader.
        if self.wizard.is_some() || self.page().is_some() {
            ui.disable();
            ui.set_opacity(1.0);
        }

        let (top, mut rest) = split_top(content, TOP_BAR_HEIGHT);
        place(ui, top, |ui| self.top_bar(ui));

        if let Some(problem) = self.problem() {
            let (banner, below) = split_top(rest, 40.0);
            rest = below;
            place(ui, banner, |ui| self.banner(ui, &problem));
        }

        let meters = Rect::from_min_max(rest.min, pos2(rest.left() + METERS_WIDTH, rest.bottom()));
        let main = Rect::from_min_max(pos2(meters.right() + GAP, rest.top()), rest.max);
        // The displays are no controls; the one button among them sees
        // to itself.
        place(ui, meters, |ui| panels::meters(self, ui));

        // The controls would work on nothing, and say nothing about why.
        if self.status() == Status::NotAttached {
            place(ui, main, |ui| setting_up::card(self, ui));
        } else {
            self.controls(ui, main);
        }

        // One at a time: a calibration is over when a setup begins.
        if self.wizard.is_some() {
            panels::calibration(self, ui.ctx());
        } else {
            setting_up::dialog(self, ui.ctx());
        }
    }

    /// The tone curve, the chain and what turns it, in `main`.
    fn controls(&mut self, ui: &mut Ui, main: Rect) {
        let texts = self.texts;
        let controls_height = if self.config.expert {
            let others = CHAIN_HEIGHT + 2.0 * GAP + MIN_TONE_HEIGHT;
            EXPERT_CONTROLS_HEIGHT.min(main.height() - others)
        } else {
            SIMPLE_CONTROLS_HEIGHT + panels::simple_extra_height(texts)
        };
        let controls =
            Rect::from_min_max(pos2(main.left(), main.bottom() - controls_height), main.max);
        let chain = Rect::from_min_max(
            pos2(main.left(), controls.top() - GAP - CHAIN_HEIGHT),
            pos2(main.right(), controls.top() - GAP),
        );
        let plot = Rect::from_min_max(main.min, pos2(main.right(), chain.top() - GAP));
        let settings = self.config.effective_settings();
        place(ui, plot, |ui| panels::tone(self, ui, &settings));
        place(ui, chain, |ui| {
            self.withhold(ui);
            panels::chain(self, ui, &settings);
        });
        place(ui, controls, |ui| {
            self.withhold(ui);
            panels::controls(self, ui);
        });
    }

    /// What the banner has to say, if anything: first the answer to a click
    /// a moment ago, which would otherwise seem to have done nothing, and
    /// which a click puts away; then what keeps the voice from being
    /// processed, what became of the settings, and last what is no fault.
    fn problem(&self) -> Option<Problem> {
        let texts = self.texts;
        if let Some((words, read)) = self.what_was_not_shown() {
            return Some(Problem {
                words,
                color: theme::BAD,
                help: Help::PutAway(read),
            });
        }
        // While a job of this window works the state goes through all kinds of
        // things, and the dialog says what is going on.
        let own = self.setting_up.as_ref();
        let at_work = own.is_some_and(|it| it.working().is_some());
        let (color, words, help) = match (self.status(), &self.notice) {
            (Status::Offline(outage), _) => {
                let reason = &explain::outage(texts, &outage);
                let button = if explain::replaceable(&outage) {
                    Message::RestartService
                } else {
                    Message::Reconnect
                };
                let words = texts.say(Message::NoConnection { reason });
                (theme::BAD, words, Help::Line(button))
            }
            (Status::Failed(Trouble::Engine(error)), _) if !self.without_sound() => {
                let reason = &explain::audio(texts, &error);
                let words = texts.say(Message::NoSound { reason });
                (theme::BAD, words, Help::Microphone)
            }
            (Status::Failed(Trouble::Processor(trouble)), _) if !at_work => {
                let microphone = self.processed.as_ref();
                let state = self.audio_now();
                let (words, remedy) = match &self.setting_up {
                    Some(it) if it.is_in_vain(state) => {
                        let words = texts.say(match trouble {
                            ProcessorTrouble::Outdated => Message::ProcessorUpdateInVain,
                            _ => Message::ProcessorRepairInVain,
                        });
                        (words, it.offer(state).remedy)
                    }
                    Some(it) => {
                        let words = explain::processor_here(texts, &trouble, microphone);
                        (words, it.offer(state).remedy)
                    }
                    None => (explain::processor(texts, &trouble, microphone), None),
                };
                (
                    theme::BAD,
                    words,
                    remedy.map_or(Help::Nothing, Help::Remedy),
                )
            }
            (_, Some(Notice::NotSaved(error))) => {
                let reason = &explain::configuration(texts, error);
                let words = texts.say(Message::NotSaved { reason });
                (theme::BAD, words, Help::PutAway(Read::Notice))
            }
            (_, None) if self.left_behind => {
                let words = texts.say(Message::LeftBehind);
                (theme::BAD, words, Help::PutAway(Read::LeftBehind))
            }
            (Status::Failed(_), None) if at_work => return None,
            (Status::Failed(_), None) => {
                let words = texts.say(Message::NoSoundYet);
                (theme::TEXT_DIM, words, Help::Nothing)
            }
            // A card says what there is to do about it.
            (Status::NotAttached, None) => return None,
            (Status::Running | Status::Ready | Status::Connecting | Status::SettingUp(_), None) => {
                return None;
            }
        };
        Some(Problem { words, color, help })
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let texts = self.texts;
        let painter = ui.painter();

        let mark = pos2(rect.left(), rect.center().y - icon::SIDE / 2.0);
        icon::paint(painter, mark);
        let title = painter.text(
            pos2(mark.x + icon::SIDE + 11.0, rect.center().y),
            Align2::LEFT_CENTER,
            NAME,
            theme::semibold(18.5),
            theme::TEXT,
        );

        let controls = ui.scope_builder(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                // What sets something, apart from what only shows.
                ui.scope(|ui| {
                    // The way to the logs needs no service, and is wanted
                    // most when there is none.
                    if self.logs.is_some() {
                        menu::settings(self, ui);
                        self.withhold(ui);
                    } else {
                        self.withhold(ui);
                        menu::settings(self, ui);
                    }
                    // There may be no microphone to choose or to measure.
                    if self.without_microphone() {
                        ui.disable();
                    }
                    // The gear has no body, so it wants a little more air.
                    ui.add_space(4.0);

                    let text = texts.say(Message::Calibrate);
                    let size = vec2(widgets::button_width(ui, &text), 32.0);
                    let (button, _) = ui.allocate_exact_size(size, Sense::hover());
                    if widgets::button(ui, button, &text, ButtonKind::Secondary)
                        .on_hover_text(texts.say(Message::CalibrateHint))
                        .clicked()
                    {
                        self.close_calibration();
                        self.wizard = Some(Wizard::new());
                    }

                    match self.delivery {
                        Delivery::Virtual { .. } => self.input_selector(ui),
                        Delivery::Direct => self.processed_microphone(ui),
                    }
                });
                self.status_display(ui);
            },
        );

        // The line that says what the program is for is the first thing
        // to go when the bar gets full: in a narrow window, with a long
        // status, in a language with longer words.
        let tagline = ui.painter().layout_no_wrap(
            texts.say(Message::Tagline),
            theme::regular(12.5),
            theme::TEXT_MUTED,
        );
        let left = title.right() + 12.0;
        if left + tagline.size().x + TAGLINE_CLEARANCE <= controls.response.rect.left() {
            ui.painter().galley(
                pos2(left, rect.center().y + 1.5 - tagline.size().y / 2.0),
                tagline,
                theme::TEXT_MUTED,
            );
        }
    }

    /// The language of this window while the setting leaves it to the
    /// system.
    pub fn language_of_the_system(&self) -> Language {
        Preference::System.resolve(&self.wanted)
    }

    fn input_selector(&mut self, ui: &mut Ui) {
        let texts = self.texts;
        let default = texts.say(Message::SystemDefault);
        let current = match &self.config.input {
            None => default.clone(),
            Some(id) => self
                .devices
                .iter()
                .find(|device| &device.id == id)
                .map_or_else(
                    || texts.say(Message::NotConnected { id }),
                    |d| d.name.clone(),
                ),
        };
        let mut choice = self.config.input.clone();
        let combo = egui::ComboBox::from_id_salt("input")
            .width(INPUT_WIDTH)
            .truncate()
            .selected_text(current)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, None, default);
                for device in &self.devices {
                    ui.selectable_value(&mut choice, Some(device.id.clone()), &device.name);
                }
            });
        let opened = combo.response.clicked();
        combo
            .response
            .accessible_name(texts.say(Message::Microphone));
        if opened {
            // Opening the list: see what is plugged in right now.
            self.refresh_devices();
        }
        self.select_input(choice);
    }

    /// The microphone that is processed in place, where otherwise one is
    /// chosen: which one that is, is a fact of the system and no setting.
    fn processed_microphone(&self, ui: &mut Ui) {
        let texts = self.texts;
        let (color, name) = match (&self.processed, self.status()) {
            (Some(_), _) => (theme::TEXT, self.name_of_processed()),
            (None, Status::NotAttached) => (theme::TEXT_MUTED, texts.say(Message::InPlaceNone)),
            // Not known, or not yet.
            (None, _) => return,
        };
        let (rect, response) = ui.allocate_exact_size(vec2(INPUT_WIDTH, 30.0), Sense::hover());
        ui.painter().rect_stroke(
            rect,
            8.0,
            egui::Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
        let left = rect.left() + 12.0;
        let mut line =
            egui::text::LayoutJob::simple_singleline(name.clone(), theme::medium(13.5), color);
        line.wrap = egui::text::TextWrapping::truncate_at_width(rect.right() - 12.0 - left);
        let galley = ui.painter().layout_job(line);
        let place = pos2(left, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(place, galley, color);
        // A field that says what it is about, which a mere label could not.
        let about = texts.say(Message::Microphone);
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::Role::TextInput, true, &about);
            info.current_text_value = Some(name.clone());
            info
        });
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_read_only());
        if self.processed.is_some() {
            response.on_hover_text(texts.say(Message::InPlaceSetUpOn {
                name: NAME,
                microphone: &name,
            }));
        }
    }

    fn status_display(&self, ui: &mut Ui) {
        let texts = self.texts;
        let own = self.setting_up.as_ref().and_then(SettingUp::working);
        let (color, text) = match self.status() {
            // What the window does itself it knows better than the state does.
            _ if let Some(title) = own => (theme::WARN, title),
            Status::Running => (
                theme::GOOD,
                Message::StatusActive {
                    delay: Amount::delay(self.latency_ms()),
                },
            ),
            Status::Ready => (theme::GOOD, Message::StatusReady),
            Status::Connecting => (theme::WARN, Message::StatusConnecting),
            Status::SettingUp(_) => (theme::WARN, Message::StatusSettingUp),
            Status::NotAttached => (theme::TEXT_MUTED, Message::StatusNotSetUp),
            Status::Failed(_) if self.without_sound() => {
                (theme::TEXT_MUTED, Message::StatusNoSoundYet)
            }
            Status::Failed(_) | Status::Offline(_) => (theme::BAD, Message::StatusFailed),
        };
        let galley =
            ui.painter()
                .layout_no_wrap(texts.say(text), theme::medium(12.5), theme::TEXT_DIM);
        let (rect, response) =
            ui.allocate_exact_size(vec2(galley.size().x + 18.0, 30.0), Sense::hover());
        let dot = pos2(rect.left() + 4.0, rect.center().y);
        if self.status() == Status::Ready {
            // Hollow: all is well, and nothing flows.
            let edge = egui::Stroke::new(1.5, color);
            ui.painter().circle_stroke(dot, 3.25, edge);
        } else {
            ui.painter().circle_filled(dot, 4.0, color);
        }
        ui.painter().galley(
            pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0),
            galley,
            theme::TEXT_DIM,
        );
        if let Some(hint) = self.status_hint() {
            response.on_hover_text(hint);
        }
    }

    /// What there is to know while all is well: what to pick in the voice
    /// chat, and what the number means.
    pub fn status_hint(&self) -> Option<String> {
        let texts = self.texts;
        let active = match self.status() {
            Status::Running => true,
            Status::Ready => false,
            _ => return None,
        };
        if let Delivery::Virtual { name } = &self.delivery {
            return active.then(|| texts.say(Message::StatusHint { microphone: name }));
        }
        let microphone = &self.name_of_processed();
        let who = match (active, self.reach) {
            // Whoever could be left out: nobody gets it processed now.
            (true, _) if self.bypass => Message::InPlaceOriginal { microphone },
            (true, Reach::Every) => Message::InPlaceForAll { microphone },
            (true, Reach::NotEvery) => Message::InPlaceNotForAll { microphone },
            (false, _) if self.bypass => Message::InPlaceReadyOriginal,
            (false, Reach::Every) => Message::InPlaceReadyForAll,
            (false, Reach::NotEvery) => Message::InPlaceReadyNotForAll,
        };
        let mut lines = Vec::new();
        if !active {
            lines.push(Message::InPlaceReady { microphone });
        }
        lines.extend([who, Message::InPlaceKeep]);
        if active {
            lines.push(Message::InPlaceDelay);
        }
        let lines: Vec<String> = lines.into_iter().map(|line| texts.say(line)).collect();
        Some(lines.join("\n"))
    }

    fn banner(&mut self, ui: &mut Ui, problem: &Problem) {
        let rect = ui.max_rect().shrink2(vec2(0.0, 3.0));
        let Problem { words, color, help } = problem;
        let color = *color;
        ui.painter().rect(
            rect,
            10.0,
            theme::fade(color, 0.12),
            egui::Stroke::new(1.0, theme::fade(color, 0.5)),
            egui::StrokeKind::Inside,
        );
        let remedy = match help {
            Help::Line(message) => Some(*message),
            Help::Microphone => Some(Message::Reconnect),
            Help::Remedy(remedy) => Some(attach::label_of(*remedy)),
            Help::PutAway(_) | Help::Nothing => None,
        };
        // As wide as what is on it, and none narrower than another.
        let label = remedy.map(|remedy| self.texts.say(remedy));
        let width = label.as_ref().map_or(0.0, |text| {
            widgets::button_width(ui, text).max(LEAST_REMEDY_WIDTH)
        });
        let button = Rect::from_min_max(
            pos2(rect.right() - 4.0 - width, rect.top() + 4.0),
            pos2(rect.right() - 4.0, rect.bottom() - 4.0),
        );
        let text_right = if label.is_some() {
            button.left() - 10.0
        } else {
            rect.right() - 14.0
        };
        // One line. A reason can be longer than the window is wide (the
        // name of a file, what a system said): then the line ends in an
        // ellipsis, and the pointer resting on it shows all of it.
        let left = rect.left() + 14.0;
        let mut line = egui::text::LayoutJob::simple_singleline(
            words.clone(),
            theme::regular(12.5),
            theme::TEXT,
        );
        line.wrap = egui::text::TextWrapping::truncate_at_width(text_right - left);
        let galley = ui.painter().layout_job(line);
        let shortened = galley.elided;
        ui.painter().galley(
            pos2(left, rect.center().y - galley.size().y / 2.0),
            galley,
            theme::TEXT,
        );
        // Where the message stands; a click anywhere on the banner puts
        // away one that can be.
        let (area, sense) = match help {
            Help::Line(_) | Help::Microphone | Help::Remedy(_) => {
                let beside_the_button = pos2(text_right, rect.bottom());
                (
                    Rect::from_min_max(rect.min, beside_the_button),
                    Sense::hover(),
                )
            }
            Help::PutAway(_) => (rect, Sense::click()),
            Help::Nothing => (rect, Sense::hover()),
        };
        let mut response = ui.allocate_rect(area, sense);
        if shortened {
            response = response.on_hover_text(words);
        }
        if let Some(text) = label {
            if widgets::button(ui, button, &text, ButtonKind::Secondary).clicked() {
                match help {
                    Help::Line(_) => self.link.retry(),
                    Help::Remedy(remedy) => self.press(ui.ctx(), Press::Remedy(*remedy)),
                    Help::Microphone | Help::PutAway(_) | Help::Nothing => {
                        self.refresh_devices();
                        self.link.send(Request::RestartAudio);
                    }
                }
            }
        } else if let Help::PutAway(read) = help
            && response.clicked()
        {
            match read {
                Read::Logs => self.logs.iter().for_each(native::Logs::put_away),
                Read::Place => self.guide.iter().for_each(native::Guide::put_away),
                Read::Notice => self.notice = None,
                Read::LeftBehind => self.left_behind = false,
            }
        }
    }
}

impl eframe::App for App {
    // eframe calls this before every frame, and also while the window
    // cannot be seen. Then it does not call `ui`.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(ctx);
    }

    // Before both, with what has happened since the last frame.
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.strokes.portion(ctx, input);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.is_drawn(ui.ctx());
        if self.strokes.drawn() {
            ui.ctx().request_repaint();
        }
        self.draw(ui);
        // What was set in this frame is handed on by the pass before the
        // next one, which nothing else may ask for.
        if self.offer == Offer::Usable && self.unsent() {
            ui.ctx().request_repaint();
        }
    }

    fn on_exit(&mut self) {
        // What it has to say goes where complaints go.
        self.leave(&mut logbook::pen());
    }
}

/// Cuts a strip of the given height off the top, with a gap below it.
fn split_top(rect: Rect, height: f32) -> (Rect, Rect) {
    let top = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + height));
    let rest = Rect::from_min_max(pos2(rect.left(), top.bottom() + GAP), rect.max);
    (top, rest)
}

/// Runs `add` in a child that covers exactly `rect`.
pub fn place<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().max_rect(rect), add).inner
}

/// What the window system is told about the window. Its title is the
/// program's name, which is the same in every language.
fn viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(NAME)
        .with_app_id(ID)
        .with_inner_size(WINDOW_SIZE)
        .with_min_inner_size(MIN_WINDOW_SIZE)
}

/// What the window is opened with. `texts` says why it cannot be, if the
/// system finds that out.
fn options(texts: Texts) -> eframe::NativeOptions {
    let mut options = eframe::NativeOptions {
        viewport: viewport(),
        ..Default::default()
    };
    native::prepare(&mut options, texts, icon::of_the_window);
    options
}

/// Why the window could not be opened. What this program found out itself
/// comes back from the window toolkit behind two remarks of the toolkit's,
/// in English; it is a whole sentence without them.
fn refusal(error: &eframe::Error) -> String {
    match error {
        eframe::Error::Wgpu(WgpuError::CustomNativeAdapterSelectionError(ours)) => ours.clone(),
        other => other.to_string(),
    }
}

/// Opens the window and returns when it has been closed, or with what the
/// window system said if it could not be opened. `line` makes the line to
/// the service once there is a window, and is handed what tells the window
/// that there is something new to show. `config` is what the window shows
/// until the service has said how things stand, and `file` where it was
/// read from. `input` is the microphone to switch to, if one was asked
/// for, and `wanted` are the languages the system says its user wants.
pub fn run(
    line: impl FnOnce(Notify) -> Box<dyn Link> + 'static,
    config: Config,
    file: Option<String>,
    input: Option<String>,
    wanted: Vec<String>,
) -> Result<(), String> {
    let texts = Texts::new(config.language.resolve(&wanted));
    eframe::run_native(
        NAME,
        options(texts),
        Box::new(move |context| {
            let furnishing = furnished(context, line);
            Ok(Box::new(furnishing.window(config, file, input, wanted)))
        }),
    )
    .map_err(|error| refusal(&error))
}

/// What a window needs of the system it was opened on.
pub struct Furnishing {
    link: Box<dyn Link>,
    pace: Pace,
    attacher: Option<Box<dyn Attacher>>,
}

impl Furnishing {
    /// The window; the arguments are those of [`App::new`].
    pub fn window(
        self,
        config: Config,
        file: Option<String>,
        input: Option<String>,
        wanted: Vec<String>,
    ) -> App {
        App {
            pace: self.pace,
            logs: native::logs(),
            setting_up: self.attacher.map(SettingUp::new),
            guide: native::guide(),
            ..App::new(self.link, config, file, input, wanted)
        }
    }
}

/// Makes the window that was opened look the way it is to look, and the
/// line that tells it when there is something new to show.
pub fn furnished(
    context: &eframe::CreationContext<'_>,
    line: impl FnOnce(Notify) -> Box<dyn Link>,
) -> Furnishing {
    let pace = Pace::new(native::drawn_by_the_processor(context));
    furnished_at(pace, context, line)
}

/// The same for a window that is drawn at `pace`.
fn furnished_at(
    pace: Pace,
    context: &eframe::CreationContext<'_>,
    line: impl FnOnce(Notify) -> Box<dyn Link>,
) -> Furnishing {
    native::opened(context);
    theme::install(&context.egui_ctx);
    let (window, paced) = (context.egui_ctx.clone(), pace.clone());
    let link = line(Arc::new(move || window.request_repaint_after(paced.wait())));
    Furnishing {
        link,
        pace,
        attacher: native::attacher(context),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use deinklang_dsp::calibration::Error as CalibrationError;
    use deinklang_service::audio::Scripted;
    use deinklang_service::proto::{Lifetime, ServiceInfo};
    use deinklang_text::proof;
    use eframe::App as _;

    use super::*;
    use crate::preview::{covered, unseen};

    /// A line that is what a test says it is, to a service that says
    /// what the test has it say.
    #[derive(Clone)]
    struct Played(Rc<RefCell<Play>>);

    struct Play {
        line: Line,
        /// What the service says next.
        events: VecDeque<Event>,
        /// What it was asked, but for what every window asks on arrival.
        asked: Vec<Request>,
        /// Each time it was told whether anybody looks at the displays.
        watched: Vec<bool>,
        /// Whether the line that is up took the place of one whose
        /// service went without a word, by itself.
        follows_a_crash: bool,
    }

    impl Played {
        fn new(line: Line) -> Self {
            let (events, asked) = (VecDeque::new(), Vec::new());
            Self(Rc::new(RefCell::new(Play {
                line,
                events,
                asked,
                watched: Vec::new(),
                follows_a_crash: false,
            })))
        }

        fn follow_a_crash(&self, follows: bool) {
            self.0.borrow_mut().follows_a_crash = follows;
        }

        fn say(&self, event: Event) {
            self.0.borrow_mut().events.push_back(event);
        }

        fn set_line(&self, line: Line) {
            self.0.borrow_mut().line = line;
        }

        /// What it was told about the displays since this was asked last.
        fn watched(&self) -> Vec<bool> {
            std::mem::take(&mut self.0.borrow_mut().watched)
        }

        /// What it was asked since this was asked last.
        fn asked(&self) -> Vec<Request> {
            std::mem::take(&mut self.0.borrow_mut().asked)
        }
    }

    impl Link for Played {
        fn send(&mut self, request: Request) -> bool {
            let mut play = self.0.borrow_mut();
            let up = play.line == Line::Up;
            let on_arrival = matches!(request, Request::Watch(_) | Request::ListInputs);
            if let (true, Request::Watch(watch)) = (up, &request) {
                play.watched.push(*watch);
            }
            if up && !on_arrival {
                play.asked.push(request);
            }
            up
        }

        fn advance(&mut self, _now: f64) {}

        fn next_event(&mut self) -> Option<Event> {
            self.0.borrow_mut().events.pop_front()
        }

        fn follows_a_crash(&self) -> bool {
            self.0.borrow().follows_a_crash
        }

        fn close(&mut self) {}

        fn line(&self) -> Line {
            self.0.borrow().line.clone()
        }

        fn retry(&mut self) {
            self.set_line(Line::Connecting);
        }
    }

    const USUAL: &str = "/home/anna/.config/deinklang/config.toml";
    const PODCAST: &str = "/home/anna/podcast.toml";

    fn warmer(warmth: f32) -> Config {
        let mut config = Config::default();
        config.macros.warmth = warmth;
        config
    }

    /// What a service says to a window that arrives: what it has, the
    /// file it keeps that in, and whether anybody has told it anything.
    fn welcome(config: &Config, file: Option<&str>, untouched: bool) -> Event {
        Event::Welcome(Box::new(welcome_of(config, file, untouched)))
    }

    /// What such a service says to somebody who arrives.
    fn welcome_of(config: &Config, file: Option<&str>, untouched: bool) -> Welcome {
        Welcome {
            config: Box::new(config.clone()),
            status: proto::Status {
                audio: AudioState::Running,
                bypass: false,
                rate: SAMPLE_RATE,
                processed: None,
                reach: Reach::Every,
                tray: false,
            },
            notice: None,
            delivery: Delivery::Virtual {
                name: "Microphone".into(),
            },
            service: ServiceInfo {
                process: 4711,
                program: "0.1.0".into(),
                lifetime: Lifetime::Stays,
                goes_on: true,
                windows: 1,
                config_file: file.map(str::to_owned),
                untouched,
            },
        }
    }

    /// A window that has read `config` from the usual file, and the line
    /// it is on, which is still looking for the service.
    fn window(config: &Config) -> (App, Played) {
        let line = Played::new(Line::Connecting);
        let link = Box::new(line.clone());
        let file = Some(USUAL.to_owned());
        let app = App::new(link, config.clone(), file, None, Vec::new());
        (app, line)
    }

    /// A window on a service that keeps `file` and has `config`.
    fn window_on(config: &Config, file: Option<&str>) -> (App, Played) {
        let (mut app, line) = window(&Config::default());
        arrive(&mut app, &line, welcome(config, file, false));
        assert_eq!(line.asked(), []);
        (app, line)
    }

    /// A frame in which the line is up and the service says `welcome`.
    fn arrive(app: &mut App, line: &Played, welcome: Event) {
        line.set_line(Line::Up);
        line.say(welcome);
        app.tick(&egui::Context::default());
    }

    fn set(config: &Config) -> Request {
        Request::SetConfig(Box::new(config.clone()))
    }

    /// The offer of everything a window shows: what that is, and what it
    /// had agreed on with a service, each with whether the original is
    /// passed on.
    fn offer(shown: (&Config, bool), agreed: (&Config, bool)) -> Request {
        let everything = |(config, bypass): (&Config, bool)| Everything {
            config: config.clone(),
            bypass,
        };
        Request::HandOver(Box::new(HandOver {
            shown: everything(shown),
            agreed: everything(agreed),
        }))
    }

    /// The configuration in force, as a service reports it that has heard
    /// `answered` changes of this window.
    fn report(config: &Config, answered: u64) -> Event {
        Event::Config {
            config: Box::new(config.clone()),
            answered,
        }
    }

    fn status(bypass: bool) -> Event {
        Event::Status(proto::Status {
            audio: AudioState::Running,
            bypass,
            rate: SAMPLE_RATE,
            processed: None,
            reach: Reach::Every,
            tray: false,
        })
    }

    /// What happens to a window on display: a pass, and the frame.
    fn shown(app: &mut App, ctx: &egui::Context) {
        app.tick(ctx);
        app.is_drawn(ctx);
    }

    #[test]
    fn whoever_is_on_the_line_can_have_the_window_drawn_again() {
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let window = context.egui_ctx.clone();
        let kept: Rc<RefCell<Option<Notify>>> = Rc::default();
        let keeper = kept.clone();
        let _link = furnished(&context, move |notify| {
            *keeper.borrow_mut() = Some(notify);
            Box::new(Played::new(Line::Connecting))
        });
        // A new window draws a few frames in any case. Nothing here shows
        // the pictures they are made of.
        for _ in 0..5 {
            let mut frame = window.run_ui(egui::RawInput::default(), |_| {});
            frame.textures_delta.clear();
        }
        assert!(!window.has_requested_repaint());
        kept.borrow().as_ref().unwrap()();
        assert!(window.has_requested_repaint());
    }

    #[test]
    fn news_from_the_service_waits_for_the_frame_that_is_due_at_the_pace_of_the_window() {
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let ctx = context.egui_ctx.clone();
        let asked = Arc::new(Mutex::new(None));
        let asking = asked.clone();
        ctx.set_repaint_observer(move |info| *asking.lock().unwrap() = Some(info.delay));
        // So long that no machine is too slow for it.
        let pace = Pace {
            interval: Duration::from_secs(3600),
            ..Pace::new(false)
        };
        let kept: Rc<RefCell<Option<Notify>>> = Rc::default();
        let keeper = kept.clone();
        let line = Played::new(Line::Up);
        line.say(welcome(&Config::default(), None, true));
        let link = Box::new(line.clone());
        let furnishing = furnished_at(pace, &context, move |notify| {
            *keeper.borrow_mut() = Some(notify);
            link
        });
        let mut app = furnishing.window(Config::default(), None, None, Vec::new());
        let news = || {
            kept.borrow().as_ref().unwrap()();
            asked.lock().unwrap().take()
        };
        // Nothing was drawn yet, so nothing is due that could be waited for.
        assert_eq!(news(), Some(Duration::ZERO));
        app.tick(&ctx);
        // Something moves in the window: its next frame is due by its own
        // pace ...
        let due = asked.lock().unwrap().take();
        assert_eq!(due, Some(Duration::from_secs(3600)));
        // ... and the news comes with that frame, not on top of it.
        let waits = news().unwrap();
        assert!(waits > Duration::ZERO && waits <= Duration::from_secs(3600));
    }

    #[test]
    fn a_setup_at_work_is_looked_after_seldom_enough_to_leave_it_the_processor() {
        use crate::attach::testing::Bench;
        use deinklang_service::attach::offer::Errand;

        for (by_the_processor, seen, wanted) in [
            (false, true, SETUP_INTERVAL),
            (true, true, SLOW_SETUP_INTERVAL),
            (false, false, UNSEEN_SETUP_INTERVAL),
        ] {
            // Nothing else has this window look after itself any sooner.
            let mut app = App::preview(Config::default(), Status::Offline(Outage::Ended));
            app.pace = Pace::new(by_the_processor);
            assert!(app.due_in(seen) > wanted, "{:?}", app.due_in(seen));
            let mut bench = Bench::first();
            bench.begin(Errand::SetUp);
            app.setting_up = Some(bench.it);
            assert_eq!(app.due_in(seen), wanted);
            // Somebody talks meanwhile, and the displays would have to follow.
            app.measured = moment(-20.0);
            assert!(app.moving());
            assert_eq!(app.due_in(seen), wanted);
        }

        // Nor does what arrives, a new measurement each time, wake it sooner.
        let pace = Pace::new(false);
        let just_now = || pace.left(Some(Duration::ZERO));
        pace.spare(true);
        assert_eq!(just_now(), SETUP_INTERVAL);
        pace.spare(false);
        assert_eq!(just_now(), FRAME_INTERVAL);
        // The window tells it.
        let ctx = egui::Context::default();
        let mut app = App::preview(Config::default(), Status::Offline(Outage::Ended));
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        app.setting_up = Some(bench.it);
        app.tick(&ctx);
        assert_eq!(app.pace.left(Some(Duration::ZERO)), SETUP_INTERVAL);
        app.setting_up = None;
        app.tick(&ctx);
        assert_eq!(app.pace.left(Some(Duration::ZERO)), FRAME_INTERVAL);
    }

    #[test]
    fn a_window_is_furnished_with_the_pace_of_the_adapter_that_draws_it() {
        use egui_kittest::wgpu::create_render_state;
        use wgpu::{Backends, NoopBackendOptions};
        // An adapter that draws nothing, and passes for the processor.
        let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
        setup.instance_descriptor.backends = Backends::NOOP;
        setup.instance_descriptor.backend_options.noop = NoopBackendOptions {
            enable: true,
            ..Default::default()
        };
        let state = create_render_state(setup.into(), Default::default());
        let mut context = eframe::CreationContext::_new_kittest(egui::Context::default());
        for (drawn_by, interval) in [(None, FRAME_INTERVAL), (Some(state), SLOW_FRAME_INTERVAL)] {
            context.wgpu_render_state = drawn_by;
            let furnishing = furnished(&context, |_| Box::new(Played::new(Line::Connecting)));
            let app = furnishing.window(Config::default(), None, None, Vec::new());
            assert_eq!(app.pace.interval, interval);
        }
    }

    #[test]
    fn a_window_listens_to_a_service_whose_microphone_failed_but_not_where_there_is_no_sound() {
        use deinklang_engine::Error;
        let gone = Error::Backend("gone".into());
        for (error, listens) in [(gone, &[true][..]), (Error::Unsupported, &[])] {
            let (mut app, line) = window(&Config::default());
            line.say(Event::Status(proto::Status {
                audio: AudioState::Failed(error.clone().into()),
                bypass: false,
                rate: SAMPLE_RATE,
                processed: None,
                reach: Reach::Every,
                tray: false,
            }));
            line.0.borrow_mut().line = Line::Up;
            line.0
                .borrow_mut()
                .events
                .push_front(welcome(&Config::default(), None, true));
            app.tick(&egui::Context::default());
            assert_eq!(app.status(), Status::Failed(error.into()));
            assert_eq!(line.watched(), listens);
        }
    }

    /// Nothing moves in a window whose microphone has failed, so it could
    /// rest, but a measurement in it has to come to its end.
    #[test]
    fn a_calibration_without_a_signal_ends_in_time_also_in_a_window_that_rests() {
        use deinklang_service::core::SIGNAL_PATIENCE_S;
        let failed = Status::Failed(deinklang_engine::Error::Backend("gone".into()).into());
        for (by_the_processor, seen) in [(false, true), (true, true), (true, false)] {
            let mut app = App::preview(Config::default(), failed.clone());
            app.pace = Pace::new(by_the_processor);
            let mut now = 0.0;
            app.pass(seen, now);
            let resting = app.due_in(seen);
            assert!(resting >= Duration::from_secs(1), "{resting:?}");

            app.wizard = Some(Wizard::new());
            app.start_calibration();
            let ended = |app: &App| {
                let ended = Phase::Finished(Err(CalibrationError::NoSignal));
                *app.wizard.as_ref().unwrap().phase() == ended
            };
            // The window looks after itself exactly when it says it will.
            while !ended(&app) && now < 60.0 {
                now += app.due_in(seen).as_secs_f64();
                app.pass(seen, now);
            }
            assert!(ended(&app));
            let latest = SIGNAL_PATIENCE_S + 3.0 * SLOW_FRAME_INTERVAL.as_secs_f64();
            assert!(now >= SIGNAL_PATIENCE_S && now <= latest, "{now}");
            // Once that is shown it can rest again.
            app.pass(seen, now);
            assert_eq!(app.due_in(seen), resting);
        }
    }

    #[test]
    fn the_spectrum_falls_to_its_end_also_after_the_meters() {
        let (mut app, _line) = window_on(&Config::default(), None);
        app.audio = AudioState::Failed(deinklang_engine::Error::Backend("gone".into()).into());
        assert_ne!(app.due_in(true), FRAME_INTERVAL);
        let bands = [-20.0; deinklang_service::analysis::POINTS];
        app.spectrum.set_bands(Some(&bands));
        app.spectrum.update(0.1);
        app.spectrum.set_bands(None);
        assert!(app.meters.shows(&NOTHING));
        assert_eq!(app.due_in(true), FRAME_INTERVAL);
        app.spectrum.update(60.0);
        assert_ne!(app.due_in(true), FRAME_INTERVAL);
    }

    /// How often a window with a job under way is drawn in ten seconds. The
    /// effect is in `audio`, and its microphone delivers `meters`.
    fn frames_beside_a_setup(
        (by_the_processor, sound_wakes): (bool, bool),
        audio: AudioState,
        meters: impl Fn(f64) -> Option<MeterSnapshot>,
    ) -> usize {
        use crate::attach::testing::Bench;
        use deinklang_service::attach::offer::Errand;

        let microphone = Some(crate::attach::testing::microphone("in place"));
        let mut app =
            App::preview_in_place(Config::default(), audio.clone(), microphone, Reach::Every);
        app.pace = Pace::new(by_the_processor);
        app.script().wakes = sound_wakes;
        let mut bench = Bench::new(AudioState::Ready);
        bench.begin(Errand::Remove);
        app.setting_up = Some(bench.it);
        let time = Rc::new(std::cell::Cell::new(0.0));
        let clock = time.clone();
        app.clock = Box::new(move || clock.get());
        let ctx = egui::Context::default();
        let mut frames = 0;
        while time.get() < 15.0 {
            app.script().meters = meters(time.get());
            app.tick(&ctx);
            app.is_drawn(&ctx);
            frames += usize::from(time.get() >= 5.0);
            time.set(time.get() + app.due_in(true).as_secs_f64());
        }
        assert!(app.setting_up.as_ref().unwrap().working().is_some());
        frames
    }

    #[test]
    fn a_window_with_a_job_under_way_is_drawn_for_that_and_not_for_the_sound() {
        let silence = |_| Some(moment(-90.0));
        let voice = |now: f64| Some(moment(-20.0 - (now * 10.0 % 20.0) as f32));
        for audio in [
            AudioState::Running,
            AudioState::Ready,
            AudioState::Connecting,
            AudioState::SettingUp(deinklang_service::attach::Stage::Testing),
        ] {
            // Four a second, and one where the processor draws.
            for (by_the_processor, wanted) in [(false, 40..=41), (true, 10..=11)] {
                for wakes in [true, false] {
                    let kind = (by_the_processor, wakes);
                    let counted = [
                        frames_beside_a_setup(kind, audio.clone(), voice),
                        frames_beside_a_setup(kind, audio.clone(), silence),
                        frames_beside_a_setup(kind, audio.clone(), |_| None),
                    ];
                    let right = counted.iter().all(|frames| wanted.contains(frames));
                    assert!(right, "{audio:?} {kind:?}: {counted:?}");
                }
            }
        }
    }

    #[test]
    fn a_window_that_hears_the_effect_run_forgets_the_repair_in_vain() {
        use crate::attach::testing::Bench;
        use deinklang_service::attach::{Outcome, offer::Errand};

        let off = || AudioState::Failed(ProcessorTrouble::SwitchedOff.into());
        // Blocks of audio count, however quiet they are.
        for active in [false, true] {
            let mut bench = Bench::new(off());
            bench.begin(Errand::Repair);
            bench.end(Outcome::WentBack, off());
            assert!(bench.it.is_in_vain(&off()));
            let microphone = Some(crate::attach::testing::microphone("in place"));
            let ready = AudioState::Ready;
            let mut app = App::preview_in_place(Config::default(), ready, microphone, Reach::Every);
            app.setting_up = Some(bench.it);
            let time = Rc::new(std::cell::Cell::new(0.0));
            let clock = time.clone();
            app.clock = Box::new(move || clock.get());
            for n in 0..20 {
                let silence = moment(-90.0);
                app.script().meters = Some(MeterSnapshot { active, ..silence });
                time.set(f64::from(n) * 0.1);
                app.tick(&egui::Context::default());
            }
            let setting_up = app.setting_up.as_ref().unwrap();
            assert_eq!(setting_up.is_in_vain(&off()), !active);
        }
    }

    #[test]
    fn the_displays_move_again_as_soon_as_the_page_of_a_repair_is_closed() {
        use crate::attach::testing::Bench;
        use deinklang_service::attach::{Outcome, State, offer::Errand};

        let broken = || AudioState::Failed(ProcessorTrouble::Incomplete.into());
        let mut bench = Bench::new(broken());
        bench.begin(Errand::Repair);
        bench.script().state = State::Over(Outcome::Failed);
        bench.pass(0.1);
        let just_after = bench.now + 0.1;
        let mut app = App::preview(Config::default(), Status::Running);
        app.measured = moment(-20.0);
        app.setting_up = Some(bench.it);
        assert_eq!(app.due_in(true), SETUP_INTERVAL);
        let setting_up = app.setting_up.as_mut().unwrap();
        setting_up.press(Press::Close, 0.0, &broken(), None);
        assert!(setting_up.is_awaited() && app.page().is_none());
        assert_eq!(app.due_in(true), FRAME_INTERVAL);
        // What the repair came to is looked for all the same.
        app.measured = NOTHING;
        assert!(!app.moving() && app.due_in(true) <= SETUP_INTERVAL);
        // What the service has to do sooner does not wait for that.
        app.script().wakes = false;
        app.pass(true, just_after);
        app.pace = Pace::new(true);
        assert!(app.link.due_in() < SLOW_FRAME_INTERVAL && !app.moving());
        assert_eq!(app.due_in(true), SLOW_FRAME_INTERVAL);
        // Nor does what arrives wait as it does beside a setup.
        app.pace = Pace::new(false);
        app.clock = Box::new(move || just_after);
        app.tick(&egui::Context::default());
        assert!(app.awaits_a_setup());
        assert_eq!(app.pace.left(Some(Duration::ZERO)), FRAME_INTERVAL);

        // Unseen, and with a service that has nothing to do itself.
        let mut quiet = App::preview(Config::default(), Status::Offline(Outage::Ended));
        assert!(quiet.due_in(false) > UNSEEN_SETUP_INTERVAL);
        quiet.setting_up = app.setting_up.take();
        assert_eq!(quiet.due_in(false), UNSEEN_SETUP_INTERVAL);
        assert_eq!(quiet.due_in(true), SETUP_INTERVAL);
    }

    #[test]
    fn the_card_does_not_keep_the_service_waiting_for_the_list_of_microphones() {
        let mut app = App::preview(Config::default(), Status::NotAttached);
        app.pass(true, 0.0);
        app.setting_up = Some(crate::attach::testing::Bench::first().it);
        let service = app.link.due_in();
        app.listed_at = Some(0.0);
        assert!(service < Duration::from_secs_f64(LISTS_EVERY_S));
        assert_eq!(app.due_in(true), service);
    }

    #[test]
    fn beside_a_job_of_the_window_nothing_is_offered_and_no_fault_is_told_of() {
        use crate::attach::testing::Bench;
        use deinklang_service::attach::offer::Errand;

        let window = |state: AudioState, errand| {
            let mut app =
                App::preview_in_place(Config::default(), state.clone(), None, Reach::Every);
            app.pass(true, 0.0);
            let mut bench = Bench::new(state);
            let idle = Bench::new(AudioState::Ready).it;
            bench.begin(errand);
            app.setting_up = Some(idle);
            (app, bench.it)
        };
        // Windows still asks, and the effect runs as before.
        let (mut app, working) = window(AudioState::Ready, Errand::Remove);
        assert!(!app.without_microphone());
        app.setting_up = Some(working);
        assert!(app.without_microphone());
        // The dialog says what is going on.
        for (trouble, errand) in [
            (ProcessorTrouble::Incomplete, Errand::Repair),
            (ProcessorTrouble::SoundOff, Errand::StartSound),
        ] {
            let (mut app, working) = window(AudioState::Failed(trouble.into()), errand);
            assert!(app.problem().is_some());
            app.setting_up = Some(working);
            assert!(app.problem().is_none(), "{errand:?}");
        }
    }

    #[test]
    fn nothing_is_offered_by_a_state_from_before_the_line_went_down() {
        let microphone = Some(crate::attach::testing::microphone("in place"));
        let mut app = App::preview_in_place(
            Config::default(),
            AudioState::Ready,
            microphone,
            Reach::Every,
        );
        app.pass(true, 0.0);
        app.setting_up = Some(crate::attach::testing::Bench::new(AudioState::Ready).it);
        assert!(app.removal().is_some());
        for line in [Line::Connecting, Line::Down(Outage::Ended)] {
            app.line = line;
            assert!(app.removal().is_none());
        }
    }

    /// A moment with this level at the microphone and in what goes out, where
    /// the gate holds back a little.
    fn moment(level: f32) -> MeterSnapshot {
        MeterSnapshot {
            input_peak_db: level,
            input_rms_db: level - 10.0,
            output_peak_db: level,
            output_rms_db: level - 10.0,
            gate_db: 6.0,
            active: true,
            ..NOTHING
        }
    }

    /// How many frames a window draws in ten seconds, if nobody touches it, on
    /// a microphone that delivers `meters`. It has had some time to settle.
    fn frames_in_ten_seconds(
        (by_the_processor, sound_wakes): (bool, bool),
        audio: AudioState,
        mut meters: impl FnMut(f64) -> Option<MeterSnapshot>,
    ) -> usize {
        let mut app = App::preview(Config::default(), Status::Running);
        app.pace = Pace::new(by_the_processor);
        app.script().state = audio;
        app.script().wakes = sound_wakes;
        let (mut now, mut frames) = (0.0, 0);
        while now < 15.0 {
            app.script().meters = meters(now);
            app.pass(true, now);
            frames += usize::from(now >= 5.0);
            now += app.due_in(true).as_secs_f64();
        }
        frames
    }

    #[test]
    fn a_window_is_drawn_often_only_while_what_it_shows_moves() {
        let silence = |_| Some(moment(-90.0));
        let tone = |_| Some(moment(-20.0));
        let voice = |now: f64| Some(moment(-20.0 - (now * 10.0 % 20.0) as f32));
        for audio in [AudioState::Running, AudioState::Ready] {
            // Whatever draws it: what is still costs one frame a second, on
            // which the window looks after the effect and its settings.
            for by_the_processor in [false, true] {
                let kind = (by_the_processor, true);
                let still = [
                    frames_in_ten_seconds(kind, audio.clone(), silence),
                    frames_in_ten_seconds(kind, audio.clone(), tone),
                    frames_in_ten_seconds(kind, audio.clone(), |_| None),
                ];
                assert!(still.iter().all(|frames| *frames <= 11), "{still:?}");
            }
            // With a voice about thirty a second, and two if the processor has
            // to draw them.
            let quick = frames_in_ten_seconds((false, true), audio.clone(), voice);
            assert!((290..=305).contains(&quick), "{quick}");
            let slow = frames_in_ten_seconds((true, true), audio.clone(), voice);
            assert!((19..=21).contains(&slow), "{slow}");
            // An audio side that does not say when sound begins is asked.
            let asked = frames_in_ten_seconds((false, false), audio.clone(), silence);
            assert!((290..=305).contains(&asked), "{asked}");
        }
    }

    #[test]
    fn what_a_service_has_measured_last_stands_until_it_says_something_else() {
        let (mut app, line) = window_on(&Config::default(), None);
        let live = |meters: Option<MeterSnapshot>| {
            let bands = meters.map(|_| Box::new([-40.0; deinklang_service::analysis::POINTS]));
            Event::Live(proto::Live { meters, bands })
        };
        let mut now = 0.0;
        app.pass(true, now);
        let mut pass = |app: &mut App, seconds: f64| {
            let until = now + seconds;
            while now < until {
                now += 0.03;
                app.pass(true, now);
            }
        };
        line.say(live(Some(moment(-20.0))));
        pass(&mut app, 0.03);
        assert_eq!(app.due_in(true), FRAME_INTERVAL);
        // It says no more, because the tone goes on; also while the user moves
        // the mouse and has frames drawn. Once all of it is on display, the
        // window waits for news.
        pass(&mut app, 5.0);
        assert!(app.meters.shows(&moment(-20.0)) && !app.spectrum.moves());
        assert_eq!(app.due_in(true), deinklang_service::link::NOTHING_DUE);
        // No audio is something else, and so is a microphone that has failed.
        for ends in 0..2 {
            line.say(live(Some(moment(-20.0))));
            pass(&mut app, 5.0);
            if ends == 0 {
                line.say(live(None));
            } else {
                line.set_line(Line::Down(Outage::Ended));
            }
            pass(&mut app, 0.03);
            assert_eq!(app.due_in(true), FRAME_INTERVAL);
            pass(&mut app, 5.0);
            assert!(app.meters.shows(&NOTHING) && !app.spectrum.moves());
        }
    }

    #[test]
    fn frames_that_are_far_apart_let_nothing_fall_more_slowly() {
        for by_the_processor in [false, true] {
            let (mut app, _line) = window_on(&Config::default(), None);
            app.pace = Pace::new(by_the_processor);
            app.pass(true, 0.0);
            app.meters.input.peak = 0.0;
            let mut now = 0.0;
            while now < 1.0 {
                now += app.pace.interval.as_secs_f64();
                app.pass(true, now);
            }
            let fallen = Level::FALL_DB_PER_S * now as f32;
            assert!((app.meters.input.peak + fallen).abs() < 0.1);
        }
    }

    #[test]
    fn the_first_service_a_window_meets_knows_best_whatever_file_it_keeps() {
        for file in [Some(USUAL), Some(PODCAST), None] {
            for untouched in [true, false] {
                // What the window has read is not handed to anybody,
                // not even to a service that has just read the same
                // file: that one has read it later.
                let (mut app, line) = window(&warmer(0.2));
                arrive(&mut app, &line, welcome(&warmer(0.9), file, untouched));
                assert_eq!(app.config, warmer(0.9), "{file:?}");
                assert_eq!(line.asked(), [], "{file:?}");
            }
        }
        // What the user had set before is kept, if the service keeps
        // the file the window has read: that, and nothing else of what
        // the window showed.
        let mut read = warmer(0.2);
        read.macros.presence = 0.4;
        let (mut app, line) = window(&read);
        app.config.macros.air = 0.7;
        app.set_bypass(true);
        arrive(&mut app, &line, welcome(&warmer(0.9), Some(USUAL), true));
        let mut wanted = warmer(0.9);
        wanted.macros.air = 0.7;
        assert_eq!(app.config, wanted);
        let offered = offer((&wanted, true), (&warmer(0.9), false));
        assert_eq!(line.asked(), [offered]);
        assert!(app.bypass && !app.left_behind);
    }

    /// What is wrong when a service could not write its file.
    fn could_not_save() -> Notice {
        Notice::NotSaved(deinklang_service::config::Error {
            path: PODCAST.into(),
            fault: deinklang_service::config::Fault::System("Read-only file system".into()),
        })
    }

    /// What a service says when it could not write its file.
    fn not_saved() -> Event {
        Event::Notice(Some(could_not_save()))
    }

    /// How a window comes from one service to the next.
    #[derive(Clone, Copy, Debug)]
    struct Change {
        /// The file the service before kept, and the one the next keeps.
        before: Option<&'static str>,
        after: Option<&'static str>,
        /// Whether nobody has told the next one anything.
        untouched: bool,
        /// Whether the service before went without a word and the line
        /// took up with the next by itself.
        by_itself: bool,
        /// Whether the service before had said that it could not write
        /// its file.
        unsaved: bool,
    }

    /// The service a window is on has `warmer(0.9)` and was told to pass
    /// on the original. It goes, and another answers that has
    /// `warmer(0.3)`: what the window shows then, and what it hands
    /// over.
    fn next(change: Change) -> (Config, bool, Vec<Request>) {
        let frame = egui::Context::default();
        let (mut app, line) = window_on(&warmer(0.9), change.before);
        app.set_bypass(true);
        assert_eq!(line.asked(), [Request::SetBypass(true)]);
        if change.unsaved {
            line.say(not_saved());
            app.tick(&frame);
            // The user puts the message away. What the window knows is
            // not what it shows.
            assert!(app.notice.take().is_some());
        }
        line.set_line(Line::Connecting);
        app.tick(&frame);
        line.follow_a_crash(change.by_itself);
        let theirs = welcome(&warmer(0.3), change.after, change.untouched);
        arrive(&mut app, &line, theirs);
        assert!(!app.left_behind, "{change:?}");
        (app.config.clone(), app.bypass, line.asked())
    }

    #[test]
    fn all_a_window_shows_is_handed_over_only_where_it_can_be_the_newest_there_is() {
        let all = (
            warmer(0.9),
            true,
            vec![offer((&warmer(0.9), true), (&warmer(0.9), true))],
        );
        let theirs = (warmer(0.3), false, Vec::new());
        let orderly = Change {
            before: Some(PODCAST),
            after: Some(PODCAST),
            untouched: true,
            by_itself: false,
            unsaved: false,
        };
        // The service before ended in order, or the user asked for the
        // line: the file had everything that one was told, and may hold
        // something newer by now.
        assert_eq!(next(orderly), theirs);
        // It went without a word, and the line took up with one that
        // had only just started on the same file: that one has what was
        // in the file, and the window knows what came after.
        let crashed = Change {
            by_itself: true,
            ..orderly
        };
        assert_eq!(next(crashed), all);
        // It had said that it could not write the file: then it does
        // not matter how it ended, or how the line came back.
        let unsaved = Change {
            unsaved: true,
            ..orderly
        };
        assert_eq!(next(unsaved), all);
        // It kept no file, and neither does the next: nothing is
        // written anywhere that could be newer.
        let nowhere = Change {
            before: None,
            after: None,
            ..orderly
        };
        assert_eq!(next(nowhere), all);

        // One that somebody has told something since knows best,
        // whatever came before.
        for before in [orderly, crashed, unsaved, nowhere] {
            let touched = Change {
                untouched: false,
                ..before
            };
            assert_eq!(next(touched), theirs, "{touched:?}");
        }
        // One that keeps another file, or none where there was one, or
        // one where there was none: what the window shows is none of
        // its business, however new it is.
        for (before, after) in [
            (Some(PODCAST), Some(USUAL)),
            (Some(PODCAST), None),
            (None, Some(USUAL)),
        ] {
            for untouched in [true, false] {
                for (by_itself, unsaved) in [(false, false), (true, false), (false, true)] {
                    let other = Change {
                        before,
                        after,
                        untouched,
                        by_itself,
                        unsaved,
                    };
                    assert_eq!(next(other), theirs, "{other:?}");
                }
            }
        }
    }

    #[test]
    fn a_service_that_says_it_could_write_after_all_is_taken_at_its_word() {
        // It could not write, and then it could: the file has all it
        // was told, and the next service knows best again.
        let frame = egui::Context::default();
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.say(not_saved());
        app.tick(&frame);
        assert!(app.notice.is_some());
        line.say(Event::Notice(None));
        app.tick(&frame);
        assert!(app.notice.is_none());
        line.set_line(Line::Down(Outage::Ended));
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), true));
        assert_eq!(app.config, warmer(0.3));
        assert_eq!(line.asked(), []);

        // What a service says of its file when a window arrives counts
        // the same as what it says later.
        let mut unsaved = welcome_of(&warmer(0.9), Some(PODCAST), false);
        unsaved.notice = Some(could_not_save());
        let (mut app, line) = window(&Config::default());
        arrive(&mut app, &line, Event::Welcome(Box::new(unsaved)));
        assert!(app.notice.is_some());
        line.set_line(Line::Down(Outage::Ended));
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), true));
        assert_eq!(app.config, warmer(0.9));
        let agreed = (&warmer(0.9), false);
        assert_eq!(line.asked(), [offer(agreed, agreed)]);
        assert!(app.notice.is_none());
    }

    #[test]
    fn what_was_set_as_the_line_went_down_is_set_in_what_the_next_service_on_that_file_has() {
        for (untouched, by_itself) in [(true, false), (false, false), (false, true)] {
            let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
            // The line goes down, and the window cannot know yet.
            line.set_line(Line::Connecting);
            app.config.macros.air = 0.7;
            app.set_bypass(true);
            app.tick(&egui::Context::default());
            assert_eq!(line.asked(), []);
            let mut theirs = warmer(0.3);
            theirs.macros.presence = 0.6;
            line.follow_a_crash(by_itself);
            arrive(&mut app, &line, welcome(&theirs, Some(PODCAST), untouched));
            let mut wanted = theirs.clone();
            wanted.macros.air = 0.7;
            assert_eq!(app.config, wanted, "{untouched} {by_itself}");
            let offered = offer((&wanted, true), (&theirs, false));
            assert_eq!(line.asked(), [offered]);
            assert!(!app.left_behind);
        }
    }

    #[test]
    fn what_was_set_as_the_line_went_down_is_dropped_with_a_word_if_the_next_service_keeps_another_file()
     {
        let frame = egui::Context::default();
        let closed = |app: &mut App| {
            let mut said = Vec::new();
            app.leave(&mut said);
            String::from_utf8(said).unwrap()
        };
        let not_kept = "deinklang: what was set last in the window did not reach the service and \
                        is not kept\n";
        for (after, untouched, by_itself) in [
            (Some(USUAL), true, false),
            (Some(USUAL), false, true),
            (None, true, true),
        ] {
            let mut theirs = warmer(0.3);
            theirs.macros.presence = 0.6;
            // A control, or the original that was to be passed on.
            for control in [true, false] {
                let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
                line.set_line(Line::Connecting);
                if control {
                    app.config.macros.air = 0.7;
                } else {
                    app.set_bypass(true);
                }
                app.tick(&frame);
                line.follow_a_crash(by_itself);
                arrive(&mut app, &line, welcome(&theirs, after, untouched));
                // Nothing of it reaches the other file's service: the
                // window shows what that one has, and says what became
                // of the rest.
                assert_eq!((&app.config, app.bypass), (&theirs, false), "{after:?}");
                assert_eq!(line.asked(), []);
                assert!(app.left_behind);
                // A window that goes before the user has put that away
                // says it once more, where complaints go: something else
                // may have been on display in its place all the while.
                assert_eq!(closed(&mut app), not_kept, "{after:?}");
                // Put away, it has been said, and nothing is left to say.
                app.left_behind = false;
                assert_eq!(closed(&mut app), "");
            }
        }
        // The word about it is not lost with the next change of service,
        // on which nothing was dropped.
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.set_line(Line::Connecting);
        app.config.macros.air = 0.7;
        app.tick(&frame);
        for file in [USUAL, PODCAST] {
            arrive(&mut app, &line, welcome(&warmer(0.3), Some(file), true));
            assert!(app.left_behind, "{file}");
            line.set_line(Line::Connecting);
            app.tick(&frame);
        }
        // With nothing set that nobody was told, nothing was dropped.
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.set_line(Line::Connecting);
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(USUAL), true));
        assert!(!app.left_behind);
        // Nor if the first service a window meets keeps another file
        // than the window has read: nothing can have been set by then.
        let (mut app, line) = window(&warmer(0.2));
        arrive(&mut app, &line, welcome(&warmer(0.9), Some(PODCAST), true));
        assert!(!app.left_behind);
        // Had something been set all the same, it would go the same way.
        let (mut app, line) = window(&warmer(0.2));
        app.config.macros.air = 0.7;
        arrive(&mut app, &line, welcome(&warmer(0.9), Some(PODCAST), true));
        assert_eq!(app.config, warmer(0.9));
        assert_eq!(line.asked(), []);
        assert!(app.left_behind);
    }

    /// A window on a service that has `warmer(0.9)`, which dies. In the
    /// frame in which the line goes down, `set` is done in the window.
    fn after_a_crash(set: impl FnOnce(&mut App)) -> (App, Played) {
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.set_line(Line::Connecting);
        set(&mut app);
        app.tick(&egui::Context::default());
        line.follow_a_crash(true);
        line.set_line(Line::Up);
        assert_eq!(line.asked(), []);
        (app, line)
    }

    #[test]
    fn a_window_that_offered_everything_shows_what_the_service_made_of_it() {
        let frame = egui::Context::default();
        let (mut app, line) = after_a_crash(|app| {
            app.config.macros.air = 0.7;
        });
        let mut ours = warmer(0.9);
        ours.macros.air = 0.7;
        // When the service said its welcome nobody had told it anything.
        // By the time the window comes to it, somebody has. What came of
        // the offer is for the service to say: a report from before it
        // had the offer changes nothing.
        line.say(welcome(&warmer(0.3), Some(PODCAST), true));
        line.say(report(&warmer(0.4), 0));
        app.tick(&frame);
        assert_eq!(app.config, ours);
        let offered = offer((&ours, false), (&warmer(0.9), false));
        assert_eq!(line.asked(), [offered]);
        line.say(report(&warmer(0.4), 0));
        app.tick(&frame);
        assert_eq!(app.config, ours);
        // The offer is made once.
        assert_eq!(line.asked(), []);

        // Something else is set before the answer is there. The window
        // does not know what the service has, so it says what is new and
        // not how everything is to be.
        app.config.macros.presence = 0.6;
        let mut newer = ours.clone();
        newer.macros.presence = 0.6;
        app.tick(&frame);
        assert_eq!(line.asked(), [offer((&newer, false), (&ours, false))]);
        // The answer to the first offer does not know of that yet.
        let mut theirs = warmer(0.4);
        theirs.macros.air = 0.7;
        line.say(report(&theirs, 1));
        app.tick(&frame);
        assert_eq!(app.config, newer);
        // The one to the second does. What was set in the frame before it
        // arrives is set in it, and from then on said as ever.
        theirs.macros.presence = 0.6;
        line.say(report(&theirs, 2));
        app.config.macros.denoise = 0.1;
        app.tick(&frame);
        theirs.macros.denoise = 0.1;
        assert_eq!(app.config, theirs);
        assert_eq!(line.asked(), [set(&theirs)]);
        line.say(report(&warmer(0.2), 3));
        app.tick(&frame);
        assert_eq!(app.config, warmer(0.2));
        assert_eq!(line.asked(), []);
    }

    #[test]
    fn the_original_is_offered_with_the_settings_and_shown_as_the_service_answers() {
        let frame = egui::Context::default();
        for taken in [true, false] {
            let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
            app.set_bypass(true);
            line.asked();
            line.follow_a_crash(true);
            // The microphone is open a moment after the welcome.
            let mut theirs = welcome_of(&warmer(0.9), Some(PODCAST), true);
            theirs.status.audio = AudioState::Connecting;
            line.say(Event::Welcome(Box::new(theirs)));
            line.say(status(false));
            app.tick(&frame);
            // That report may be from before the service had the offer.
            assert!(app.bypass);
            assert_eq!(app.status(), Status::Running);
            let agreed = (&warmer(0.9), true);
            assert_eq!(line.asked(), [offer(agreed, agreed)]);
            // The service takes it, or somebody was first and has
            // switched the original off: then it stays off.
            line.say(status(taken));
            app.tick(&frame);
            assert!(app.bypass);
            line.say(report(&warmer(0.9), 1));
            app.tick(&frame);
            assert_eq!(app.bypass, taken);
            // From here on every report counts.
            for bypass in [true, false] {
                line.say(status(bypass));
                app.tick(&frame);
                assert_eq!(app.bypass, bypass);
            }
            assert_eq!(line.asked(), []);
        }
        // Switched in the moment the line went down, it is new.
        let (mut app, line) = after_a_crash(|app| app.set_bypass(true));
        line.say(welcome(&warmer(0.9), Some(PODCAST), true));
        app.tick(&frame);
        let offered = offer((&warmer(0.9), true), (&warmer(0.9), false));
        assert_eq!(line.asked(), [offered]);
        // An answer without any status before it leaves what was offered.
        line.say(report(&warmer(0.9), 1));
        app.tick(&frame);
        assert!(app.bypass);
    }

    #[test]
    fn an_offer_that_the_line_did_not_take_is_made_to_the_next_service() {
        let frame = egui::Context::default();
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.say(not_saved());
        app.tick(&frame);
        // The next service is gone again before it hears a word.
        line.set_line(Line::Down(Outage::Ended));
        line.say(welcome(&warmer(0.3), Some(PODCAST), true));
        app.tick(&frame);
        assert_eq!(app.config, warmer(0.9));
        assert_eq!(line.asked(), []);
        // A window that goes now says what is lost with it.
        let mut said = Vec::new();
        app.leave(&mut said);
        assert!(!said.is_empty());
        // The one after that is offered it, for the same reason.
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), true));
        let agreed = (&warmer(0.9), false);
        assert_eq!(line.asked(), [offer(agreed, agreed)]);
        // With that it was told, and nothing is left to say.
        let mut said = Vec::new();
        app.leave(&mut said);
        assert_eq!(said, b"");
        line.set_line(Line::Down(Outage::Ended));
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), true));
        assert_eq!(app.config, warmer(0.3));
        assert_eq!(line.asked(), []);
    }

    #[test]
    fn an_offer_that_an_ending_service_refused_is_made_to_the_one_the_user_asks_for() {
        let frame = egui::Context::default();
        // The next service had only just started after a crash, and is
        // gone again before it hears a word.
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.follow_a_crash(true);
        line.set_line(Line::Down(Outage::Ended));
        line.say(welcome(&warmer(0.3), Some(PODCAST), true));
        app.tick(&frame);
        assert_eq!(app.config, warmer(0.9));
        assert_eq!(line.asked(), []);
        // The user presses "Reconnect". The line that comes of it does
        // not follow a crash, but nobody has written yet what the window
        // shows.
        line.follow_a_crash(false);
        app.link.retry();
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), true));
        assert_eq!(app.config, warmer(0.9));
        let agreed = (&warmer(0.9), false);
        assert_eq!(line.asked(), [offer(agreed, agreed)]);
        line.say(report(&warmer(0.9), 1));
        app.tick(&frame);
        // This one took it. Whatever comes after it knows best again.
        line.set_line(Line::Down(Outage::Ended));
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), true));
        assert_eq!(app.config, warmer(0.3));
        assert_eq!(line.asked(), []);
    }

    #[test]
    fn a_change_that_an_ending_service_refused_takes_nothing_else_to_the_next() {
        let frame = egui::Context::default();
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.set_line(Line::Connecting);
        app.config.macros.air = 0.7;
        app.tick(&frame);
        // The next service has what was in the file, and is gone before
        // it is told of the change.
        line.set_line(Line::Down(Outage::Ended));
        line.say(welcome(&warmer(0.3), Some(PODCAST), true));
        app.tick(&frame);
        assert_eq!(line.asked(), []);
        // Then somebody edits the file. The one after has read that, and
        // is told of the change and not of what the file was before.
        let mut wanted = warmer(0.5);
        arrive(&mut app, &line, welcome(&wanted, Some(PODCAST), true));
        wanted.macros.air = 0.7;
        assert_eq!(app.config, wanted);
        let offered = offer((&wanted, false), (&warmer(0.5), false));
        assert_eq!(line.asked(), [offered]);
    }

    #[test]
    fn a_change_that_arrives_with_a_window_does_not_make_it_forget_that_the_file_is_behind() {
        let frame = egui::Context::default();
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        line.set_line(Line::Connecting);
        app.config.macros.air = 0.7;
        app.tick(&frame);
        // The next service cannot write its file, and says so at once.
        let mut unsaved = welcome_of(&warmer(0.3), Some(PODCAST), false);
        unsaved.notice = Some(could_not_save());
        arrive(&mut app, &line, Event::Welcome(Box::new(unsaved)));
        let shown = app.config.clone();
        line.say(report(&shown, 1));
        app.tick(&frame);
        line.asked();
        // So what it was told is not in the file that the one after reads.
        line.set_line(Line::Down(Outage::Ended));
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), true));
        let agreed = (&shown, false);
        assert_eq!(line.asked(), [offer(agreed, agreed)]);
    }

    /// A window that has something to say when it arrives, at a service
    /// where another window sets something in the same moment.
    #[test]
    fn a_change_that_arrives_with_a_window_leaves_alone_what_another_one_has_just_set() {
        use deinklang_service::core::Core;
        use deinklang_service::hub::Hub;
        use deinklang_service::link::Local;

        let frame = egui::Context::default();
        let audio = Scripted::new(AudioState::Running);
        let core = Core::new(audio.clone(), warmer(0.3), None);
        let hub = Hub::new(core, None, Lifetime::Stays);
        let mut other = Local::new(hub);
        // The welcome is on its way to this window ...
        let here = other.guest();
        // ... when the other one sets something: the report of that waits
        // right behind it.
        let mut theirs = warmer(0.8);
        theirs.macros.presence = 0.6;
        other.send(Request::SetConfig(Box::new(theirs.clone())));
        other.send(Request::SetBypass(true));
        let input = Some("usb".to_owned());
        let mut app = App::new(Box::new(here), Config::default(), None, input, Vec::new());
        assert_eq!(app.config.macros, warmer(0.3).macros);
        app.tick(&frame);
        app.tick(&frame);
        // Both are in force, here and at the service.
        theirs.input = Some("usb".into());
        assert_eq!((&app.config, app.bypass), (&theirs, true));
        assert_eq!(audio.script().settings, theirs.effective_settings());
        assert_eq!(audio.script().starts.last(), Some(&Some("usb".to_owned())),);
        assert!(audio.script().bypass);
        let last = std::iter::from_fn(|| other.next_event())
            .filter_map(|event| match event {
                Event::Config { config, .. } => Some(*config),
                _ => None,
            })
            .last();
        assert_eq!(last, Some(theirs));
    }

    #[test]
    fn the_delay_on_display_goes_by_the_rate_the_service_reports() {
        let frame = egui::Context::default();
        let (mut app, line) = window(&Config::default());
        let at = |app: &App, rate: f32| {
            let samples = app.config.effective_settings().latency_samples(rate);
            samples as f32 * 1000.0 / rate
        };
        assert_eq!(app.latency_ms(), at(&app, 48_000.0));
        let mut theirs = welcome_of(&Config::default(), Some(USUAL), true);
        theirs.status.rate = 44_100;
        arrive(&mut app, &line, Event::Welcome(Box::new(theirs)));
        assert_eq!(app.latency_ms(), at(&app, 44_100.0));
        assert_ne!(at(&app, 44_100.0), at(&app, 48_000.0));
        line.say(status(false));
        app.tick(&frame);
        assert_eq!(app.latency_ms(), at(&app, 48_000.0));
    }

    fn minimised() -> egui::ViewportInfo {
        egui::ViewportInfo {
            minimized: Some(true),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_is_recorded_for_a_window_behind_a_locked_screen() {
        let ctx = egui::Context::default();
        let mut app = App::preview(Config::default(), Status::Running);
        app.locked = || false;
        app.tick(&ctx);
        assert_eq!(app.script().listens, [true]);
        // It is still open, and as large as it was.
        app.locked = || true;
        app.tick(&ctx);
        assert_eq!(app.script().listens, [true, false]);
        // Its own work goes on once a second.
        for _ in 0..5 {
            app.tick(&ctx);
        }
        assert_eq!(app.due_in(false), Duration::from_secs(1));
        // And with the first look of somebody who is back it is as before.
        app.locked = || false;
        app.tick(&ctx);
        assert_eq!(app.script().listens, [true, false, true]);
    }

    #[test]
    fn the_displays_are_measured_only_while_the_window_can_be_seen() {
        let (mut app, line) = window(&Config::default());
        let ctx = egui::Context::default();
        // A context that nothing was said to is that of a window that can
        // be seen.
        let seen = egui::Context::default();
        // Nobody is told before there is somebody to tell.
        unseen(&mut app, &ctx, covered());
        assert!(line.watched().is_empty());
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(USUAL), true));
        assert_eq!(line.watched(), [true]);
        shown(&mut app, &seen);
        assert!(line.watched().is_empty());
        for info in [covered(), minimised()] {
            unseen(&mut app, &ctx, info.clone());
            assert_eq!(line.watched(), [false]);
            // Once is enough.
            unseen(&mut app, &ctx, info);
            assert!(line.watched().is_empty());
            shown(&mut app, &seen);
            assert_eq!(line.watched(), [true]);
        }
        // The next service is told anew, and one that a hidden window
        // comes to has nothing to measure until the window is seen.
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(USUAL), true));
        assert_eq!(line.watched(), [true]);
        line.say(welcome(&warmer(0.3), Some(USUAL), true));
        unseen(&mut app, &ctx, covered());
        assert!(line.watched().is_empty());
        // What the line does not take is said again.
        line.set_line(Line::Connecting);
        shown(&mut app, &seen);
        line.set_line(Line::Up);
        shown(&mut app, &seen);
        assert_eq!(line.watched(), [true]);
    }

    /// A window of which the system does not say whether it can be seen:
    /// any on Wayland.
    fn unknown() -> egui::ViewportInfo {
        egui::ViewportInfo {
            minimized: Some(false),
            ..Default::default()
        }
    }

    #[test]
    fn a_window_whose_frames_are_wanted_no_more_is_taken_for_hidden_until_one_is() {
        let (mut app, line) = window(&Config::default());
        let ctx = egui::Context::default();
        line.set_line(Line::Up);
        line.say(welcome(&warmer(0.3), Some(USUAL), true));
        let on_display = |app: &mut App| {
            unseen(app, &ctx, unknown());
            app.is_drawn(&ctx);
        };
        for _ in 0..10 {
            on_display(&mut app);
        }
        // Not for one frame that is late, however often that happens.
        for _ in 0..10 {
            unseen(&mut app, &ctx, unknown());
            unseen(&mut app, &ctx, unknown());
            app.is_drawn(&ctx);
        }
        assert_eq!(line.watched(), [true]);
        for _ in 0..10 {
            unseen(&mut app, &ctx, unknown());
        }
        assert_eq!(line.watched(), [false]);
        // The pass before the first frame cannot know of it yet. The one
        // after does.
        on_display(&mut app);
        assert!(line.watched().is_empty());
        on_display(&mut app);
        assert_eq!(line.watched(), [true]);
        // Where the system does say, it is known at once.
        for _ in 0..10 {
            unseen(&mut app, &ctx, covered());
        }
        assert_eq!(line.watched(), [false]);
        on_display(&mut app);
        assert_eq!(line.watched(), [true]);
    }

    #[test]
    fn a_window_asks_for_its_next_pass_soon_enough_for_what_is_due() {
        use std::sync::{Arc, Mutex};

        let ctx = egui::Context::default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let asking = asked.clone();
        ctx.set_request_repaint_callback(move |info| asking.lock().unwrap().push(info.delay));
        // The soonest that was asked for since this was called last: that
        // is when eframe has the window look after itself again.
        let soonest = || {
            std::mem::take(&mut *asked.lock().unwrap())
                .into_iter()
                .min()
        };

        let file = temporary_file("next-pass");
        let (mut app, time) = alone(file.clone());
        let on_display = |app: &mut App| {
            let input = egui::RawInput::default();
            let mut frame = ctx.run_ui(input, |ui| shown(app, ui.ctx()));
            // Nobody paints it.
            frame.textures_delta.clear();
        };
        // On display. egui itself asks for a second frame after the first.
        for _ in 0..3 {
            soonest();
            on_display(&mut app);
        }
        assert_eq!(soonest(), Some(FRAME_INTERVAL));
        // Hidden, with a change that is still to be written.
        app.config.macros.warmth = 0.8;
        unseen(&mut app, &ctx, minimised());
        assert_eq!(soonest(), Some(UNSEEN_INTERVAL));
        // Hidden, and it is written.
        time.set(10.0);
        unseen(&mut app, &ctx, minimised());
        time.set(20.0);
        soonest();
        unseen(&mut app, &ctx, minimised());
        assert!(file.exists());
        assert_eq!(soonest(), Some(Duration::from_secs(1)));

        // Hidden without a word from the system, the same; and with the
        // first frame that is wanted again, the next one follows soon.
        for _ in 0..5 {
            soonest();
            unseen(&mut app, &ctx, unknown());
        }
        assert_eq!(soonest(), Some(Duration::from_secs(1)));
        on_display(&mut app);
        assert_eq!(soonest(), Some(FRAME_INTERVAL));
        std::fs::remove_file(file).unwrap();
    }

    /// A window that does the processing itself and keeps its settings in
    /// `file`, on a clock that the test sets.
    fn alone(file: PathBuf) -> (App, Rc<std::cell::Cell<f64>>) {
        let mut app = App::preview_with_file(Config::default(), file);
        let time = Rc::new(std::cell::Cell::new(0.0));
        let clock = time.clone();
        app.clock = Box::new(move || clock.get());
        (app, time)
    }

    fn temporary_file(name: &str) -> PathBuf {
        let name = format!("{ID}-unseen-{}-{name}.toml", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_window_that_cannot_be_seen_goes_on_saving_and_minding_the_microphone() {
        let file = temporary_file("goes-on");
        let (mut app, time) = alone(file.clone());
        let ctx = egui::Context::default();
        app.tick(&ctx);
        let readings = |app: &App| app.script().meter_readings;
        time.set(0.03);
        app.tick(&ctx);
        assert!(readings(&app) > 0);

        // It is minimised with a change that was not even handed on yet.
        app.config.macros.warmth = 0.8;
        time.set(0.1);
        unseen(&mut app, &ctx, minimised());
        assert_eq!(app.script().settings, warmer(0.8).effective_settings());
        // Something is still to be written, so it looks again soon.
        assert_eq!(app.due_in(false), UNSEEN_INTERVAL);
        assert!(!file.exists());
        let before = readings(&app);
        for step in 1..=20 {
            time.set(0.1 + 0.1 * f64::from(step));
            unseen(&mut app, &ctx, minimised());
        }
        assert_eq!(Config::load(&file).unwrap(), warmer(0.8));
        // Nothing was measured for displays that nobody sees, and with
        // nothing to do it takes its time.
        assert_eq!(readings(&app), before);
        assert_eq!(app.due_in(false), Duration::from_secs(1));

        // What becomes of the microphone is noticed all the same.
        let gone = deinklang_engine::Error::Backend("gone".into());
        app.script().state = AudioState::Failed(gone.clone().into());
        time.set(3.0);
        unseen(&mut app, &ctx, minimised());
        assert_eq!(app.status(), Status::Failed(gone.into()));

        // Back on the screen, the displays are measured again.
        time.set(3.1);
        app.tick(&egui::Context::default());
        assert!(readings(&app) > before);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_window_that_is_closed_while_it_is_minimised_goes_and_leaves_nothing_behind() {
        let file = temporary_file("closed");
        let (mut app, time) = alone(file.clone());
        let ctx = egui::Context::default();
        app.tick(&ctx);
        app.config.macros.warmth = 0.8;
        time.set(0.1);
        let mut closing = minimised();
        closing.events.push(egui::ViewportEvent::Close);
        // Not told to stay, it is closed by eframe after this.
        let commands = unseen(&mut app, &ctx, closing);
        assert_eq!(commands, []);
        assert!(!file.exists());
        app.on_exit();
        assert_eq!(Config::load(&file).unwrap(), warmer(0.8));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_window_that_looks_for_its_service_waits_for_news_or_until_it_dims() {
        let (mut app, line) = window(&Config::default());
        let time = Rc::new(std::cell::Cell::new(0.0));
        let clock = time.clone();
        app.clock = Box::new(move || clock.get());
        let ctx = egui::Context::default();
        app.tick(&ctx);
        assert_eq!(app.offer, Offer::Held);
        assert_eq!(app.due_in(true), Duration::from_secs_f64(DIM_AFTER_S));
        time.set(DIM_AFTER_S - 0.1);
        app.tick(&ctx);
        let left = app.due_in(true).as_secs_f64();
        assert!((left - 0.1).abs() < 1e-6, "{left}");
        time.set(DIM_AFTER_S);
        app.tick(&ctx);
        assert_eq!(app.offer, Offer::Dimmed);
        // Nothing changes by itself any more. Whoever has news wakes it.
        assert_eq!(app.due_in(true), deinklang_service::link::NOTHING_DUE);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(USUAL), true));
        assert_eq!(app.offer, Offer::Usable);
    }

    #[test]
    fn a_window_the_processor_draws_is_drawn_less_often_and_loses_no_peak() {
        let (mut app, line) = window_on(&Config::default(), None);
        app.meters.output.peak = -10.0;
        assert_eq!(app.due_in(true), FRAME_INTERVAL);
        app.pace = Pace::new(true);
        assert_eq!(app.due_in(true), SLOW_FRAME_INTERVAL);

        // Three measurements arrive for one frame. They count as one: the
        // highest is shown, and nothing falls three times.
        app.clock = Box::new(|| 0.1);
        app.passed_at = Some(0.0);
        app.meters.output.peak = -10.0;
        for input_peak_db in [-30.0, -6.0, -40.0] {
            let quiet = MeterSnapshot {
                input_peak_db,
                input_rms_db: SILENCE_DB,
                output_peak_db: SILENCE_DB,
                output_rms_db: SILENCE_DB,
                gate_db: 0.0,
                compressor_db: -input_peak_db,
                deesser_db: 0.0,
                limiter_db: 0.0,
                leveller_db: 0.0,
                voice: 0.0,
                active: true,
            };
            line.say(Event::Live(deinklang_service::proto::Live {
                meters: Some(quiet),
                bands: None,
            }));
        }
        app.tick(&egui::Context::default());
        assert_eq!(app.meters.input.peak, -6.0);
        assert_eq!(app.meters.compressor_db, 40.0);
        let fallen = -10.0 - 0.1 * Level::FALL_DB_PER_S;
        assert!((app.meters.output.peak - fallen).abs() < 1e-3);
    }

    #[test]
    fn what_arrives_right_after_a_frame_waits_for_the_next() {
        for (by_the_processor, interval) in [(false, FRAME_INTERVAL), (true, SLOW_FRAME_INTERVAL)] {
            let pace = Pace::new(by_the_processor);
            // Before the first frame, and after a rest, at once.
            assert_eq!(pace.wait(), Duration::ZERO);
            assert_eq!(pace.left(Some(2 * interval)), Duration::ZERO);
            assert_eq!(pace.left(Some(Duration::ZERO)), interval);
            assert_eq!(pace.left(Some(interval / 2)), interval - interval / 2);
            pace.pass();
            assert!(pace.wait() <= interval);
        }
    }

    #[test]
    fn the_clock_of_a_window_goes_on_by_itself() {
        // egui's stands still while the window cannot be seen.
        let (app, _line) = window(&Config::default());
        let before = (app.clock)();
        crate::cli::testing::eventually("time to pass", || ((app.clock)() > before).then_some(()));
    }

    #[test]
    fn the_displays_do_not_jump_after_a_pause() {
        let (mut app, _line) = window_on(&Config::default(), None);
        app.clock = Box::new(|| 0.0);
        app.passed_at = Some(0.0);
        app.meters.input.peak = -10.0;
        app.pass(true, 60.0);
        let fallen = Level::FALL_DB_PER_S * LONGEST_STEP_S as f32;
        assert!((app.meters.input.peak - (-10.0 - fallen)).abs() < 1e-3);
    }

    #[test]
    fn whoever_comes_back_does_not_see_how_loud_it_was_before() {
        let (mut app, line) = window_on(&Config::default(), None);
        let bands = Some(Box::new([-20.0; deinklang_service::analysis::POINTS]));
        let meters = Some(MeterSnapshot {
            input_peak_db: -10.0,
            compressor_db: 12.0,
            ..NOTHING
        });
        line.say(Event::Live(deinklang_service::proto::Live {
            meters,
            bands,
        }));
        app.passed_at = Some(0.9);
        app.pass(true, 1.0);
        let spectrum = |app: &App| app.spectrum.levels()[0];
        assert!(!app.meters.shows(&NOTHING) && spectrum(&app) > -30.0);
        app.pass(false, 1.1);
        assert!(app.meters.shows(&NOTHING) && spectrum(&app) < -100.0);
    }

    #[test]
    fn the_displays_have_arrived_only_when_the_last_of_them_has() {
        type Measured = fn(&mut MeterSnapshot) -> &mut f32;
        let gains: [Measured; 5] = [
            |goal| &mut goal.gate_db,
            |goal| &mut goal.compressor_db,
            |goal| &mut goal.deesser_db,
            |goal| &mut goal.limiter_db,
            |goal| &mut goal.leveller_db,
        ];
        for (number, gain) in gains.into_iter().enumerate() {
            let mut goal = NOTHING;
            *gain(&mut goal) = 6.0;
            let mut meters = MeterView::default();
            assert!(!meters.shows(&goal), "{number}");
            meters.update(&goal, 0.1);
            assert!(meters.shows(&goal), "{number}");
            // On its way back it is still seen to move.
            meters.update(&NOTHING, 0.1);
            assert!(!meters.shows(&NOTHING), "{number}");
            meters.update(&NOTHING, 1.0);
            assert!(meters.shows(&NOTHING), "{number}");
        }
    }

    #[test]
    fn what_other_windows_set_is_taken_from_a_new_service_as_from_the_one_before() {
        // A window that has set something itself, and then comes to
        // another service: that one counts this window's changes from
        // none, and so does the window. Otherwise it would take every
        // report of the new service for older than its own change.
        let frame = egui::Context::default();
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        app.config.macros.air = 0.7;
        app.tick(&frame);
        assert_eq!(line.asked().len(), 1);
        line.set_line(Line::Down(Outage::Ended));
        app.tick(&frame);
        arrive(&mut app, &line, welcome(&warmer(0.3), Some(PODCAST), false));
        assert_eq!(line.asked(), []);
        let config = Box::new(warmer(0.5));
        line.say(Event::Config {
            config,
            answered: 0,
        });
        app.tick(&frame);
        assert_eq!(app.config, warmer(0.5));
        assert_eq!(line.asked(), []);
    }

    #[test]
    fn a_report_that_is_older_than_a_change_made_here_does_not_undo_it() {
        let frame = egui::Context::default();
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        let report = |warmth, answered| Event::Config {
            config: Box::new(warmer(warmth)),
            answered,
        };
        // A change of this window is on its way. What another window
        // set before the service had it arrives after.
        app.config.macros.air = 0.7;
        app.tick(&frame);
        let ours = app.config.clone();
        assert_eq!(line.asked(), [set(&ours)]);
        line.say(report(0.1, 0));
        app.tick(&frame);
        assert_eq!(app.config, ours);
        // What was set after the service had it is newer, and taken.
        line.say(report(0.2, 1));
        app.tick(&frame);
        assert_eq!(app.config, warmer(0.2));
        // Nothing of it was said back to the service.
        assert_eq!(line.asked(), []);

        // A change that is still to be sent is not undone either, by a
        // report that includes everything this window has said so far.
        app.config.macros.air = 0.4;
        let ours = app.config.clone();
        line.say(report(0.6, 1));
        app.tick(&frame);
        assert_eq!(app.config, ours);
        assert_eq!(line.asked(), [set(&ours)]);
    }

    #[test]
    fn a_request_that_the_line_does_not_take_is_made_again_when_it_does() {
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        let frame = egui::Context::default();
        // The line says it is up when the frame begins, and is not any
        // more when the window comes to speak.
        line.set_line(Line::Connecting);
        app.config.macros.air = 0.7;
        app.send_changes();
        app.set_bypass(true);
        assert_eq!(line.asked(), []);
        // It is not taken for said.
        line.set_line(Line::Up);
        app.tick(&frame);
        let mut wanted = warmer(0.9);
        wanted.macros.air = 0.7;
        assert_eq!(line.asked(), [set(&wanted), Request::SetBypass(true)]);
        // Once is enough.
        app.tick(&frame);
        assert_eq!(line.asked(), []);
    }

    #[test]
    fn a_late_report_of_an_earlier_measurement_does_not_move_the_assistant() {
        let (mut app, line) = window_on(&Config::default(), None);
        let frame = egui::Context::default();
        app.wizard = Some(Wizard::new());
        app.start_calibration();
        // The user starts over before the first has got anywhere.
        app.start_calibration();
        let started = |id| Request::StartCalibration { id };
        assert_eq!(line.asked(), [started(1), started(2)]);
        let report = |id, phase, progress| Event::Calibration {
            id,
            phase,
            progress,
        };
        // What the first still has to say is not about what is shown.
        line.say(report(1, Phase::Speech, 0.75));
        app.tick(&frame);
        let shown = |app: &App| {
            let wizard = app.wizard.as_ref().unwrap();
            (wizard.phase().clone(), wizard.progress())
        };
        assert_eq!(shown(&app), (Phase::Silence, 0.0));
        line.say(report(2, Phase::Silence, 0.25));
        app.tick(&frame);
        assert_eq!(shown(&app), (Phase::Silence, 0.25));
        // Without an assistant there is nothing to start, and no report
        // opens one.
        app.close_calibration();
        assert_eq!(line.asked(), [Request::EndCalibration { id: 2 }]);
        app.start_calibration();
        line.say(report(2, Phase::Speech, 0.5));
        app.tick(&frame);
        assert!(app.wizard.is_none());
        assert_eq!(line.asked(), []);
    }

    #[test]
    fn a_measurement_does_not_outlast_its_service_even_if_no_frame_saw_the_line_down() {
        let (mut app, line) = window_on(&Config::default(), Some(PODCAST));
        app.wizard = Some(Wizard::new());
        app.start_calibration();
        // The window is not drawn for a while: minimised, or covered.
        // Its service goes meanwhile, and the next one is there when the
        // next frame comes. It knows of no measurement.
        arrive(
            &mut app,
            &line,
            welcome(&Config::default(), Some(PODCAST), true),
        );
        assert!(app.wizard.is_none());
    }

    #[test]
    fn the_frame_that_takes_a_welcome_in_shows_its_line_as_up() {
        // The line looks after itself on another thread: it may come up
        // between a frame's look at it and its look for what has arrived.
        let (mut app, line) = window(&Config::default());
        line.say(welcome(&warmer(0.3), None, true));
        app.pass(true, 1.0);
        assert_eq!(app.config, warmer(0.3));
        assert_eq!(app.status(), Status::Running);
        assert_eq!(app.offer, Offer::Usable);
    }

    #[test]
    fn controls_are_offered_while_there_is_a_service_to_take_what_they_set() {
        let down = Line::Down(Outage::Ended);
        assert_eq!(Offer::of(&Line::Up, true, 0.0), Offer::Usable);
        // A line whose service has not said how things stand yet.
        assert_eq!(Offer::of(&Line::Up, false, 0.0), Offer::Held);
        // Looking for the service: for a moment it does not show ...
        assert_eq!(Offer::of(&Line::Connecting, false, 0.0), Offer::Held);
        assert_eq!(Offer::of(&Line::Connecting, true, 0.4), Offer::Held);
        // ... and then it does.
        assert_eq!(
            Offer::of(&Line::Connecting, true, DIM_AFTER_S),
            Offer::Dimmed
        );
        // No line, and a banner that says why: at once.
        assert_eq!(Offer::of(&down, true, 0.0), Offer::Dimmed);

        // A window goes by it frame by frame.
        let (mut app, line) = window(&Config::default());
        assert_eq!(app.offer, Offer::Held);
        app.pass(true, 10.0);
        assert_eq!(app.offer, Offer::Held);
        app.pass(true, 10.0 + DIM_AFTER_S);
        assert_eq!(app.offer, Offer::Dimmed);
        line.set_line(Line::Up);
        line.say(welcome(&Config::default(), None, true));
        app.pass(true, 11.0);
        assert_eq!(app.offer, Offer::Usable);
        // The next time it starts counting anew.
        line.set_line(Line::Connecting);
        app.pass(true, 20.0);
        assert_eq!(app.offer, Offer::Held);
        line.set_line(down);
        app.pass(true, 20.1);
        assert_eq!(app.offer, Offer::Dimmed);
        // Told to try again, it is looking for a service once more, and
        // nothing lights up for the attempt.
        app.link.retry();
        app.pass(true, 20.2);
        assert_eq!(app.offer, Offer::Dimmed);
    }

    #[test]
    fn a_window_that_goes_says_what_it_could_not_hand_over_and_only_that() {
        let closed = |app: &mut App| {
            let mut said = Vec::new();
            app.leave(&mut said);
            String::from_utf8(said).unwrap()
        };
        // Everything was handed over: also what the last frame set.
        let (mut app, line) = window_on(&warmer(0.9), Some(PODCAST));
        app.config.macros.air = 0.7;
        app.bypass = true;
        assert_eq!(closed(&mut app), "");
        assert_eq!(line.asked().len(), 2);

        // What was set as the line went down, in each language.
        let english = "deinklang: what was set last in the window did not reach the service and is \
                       not kept\n";
        let german = "deinklang: was zuletzt im Fenster eingestellt wurde, hat den Dienst nicht \
                      erreicht und bleibt nicht erhalten\n";
        for (language, complaint) in [(Language::En, english), (Language::De, german)] {
            let mut config = warmer(0.9);
            config.language = language.into();
            let (mut app, line) = window_on(&config, Some(PODCAST));
            app.tick(&egui::Context::default());
            line.set_line(Line::Connecting);
            app.config.macros.air = 0.7;
            assert_eq!(closed(&mut app), complaint);
            // The original that was to be passed on, the same.
            let (mut app, line) = window_on(&config, Some(PODCAST));
            app.tick(&egui::Context::default());
            line.set_line(Line::Down(Outage::Lost));
            app.set_bypass(true);
            assert_eq!(closed(&mut app), complaint);
        }
        // A microphone that was asked for at the start, for a service
        // that never came.
        let link = Box::new(Played::new(Line::Down(Outage::NotStarted(None))));
        let input = Some("usb".to_owned());
        let mut app = App::new(link, Config::default(), None, input, Vec::new());
        assert_eq!(closed(&mut app), english);

        // Whatever the language, the words are from the tables.
        for language in Language::ALL {
            let (mut app, line) = window_on(&Config::default(), None);
            app.texts = Texts::proof(language);
            line.set_line(Line::Connecting);
            app.config.macros.air = 0.7;
            let said = closed(&mut app);
            assert_eq!(proof::stray_besides(&said, &[ID]), None, "{said}");
        }
    }

    #[test]
    fn the_window_is_called_by_the_name_of_the_program_and_nothing_else() {
        // The title is the one text the window system shows and no test of
        // the interface sees. A sentence there would need the tables.
        let viewport = viewport();
        assert_eq!(viewport.title.as_deref(), Some(NAME));
        assert_eq!(viewport.app_id.as_deref(), Some(ID));
        assert_eq!(viewport.inner_size, Some(WINDOW_SIZE.into()));
        assert_eq!(viewport.min_inner_size, Some(MIN_WINDOW_SIZE.into()));
    }

    #[test]
    fn a_window_that_no_adapter_can_draw_says_so_in_whole_sentences_of_its_language() {
        for language in Language::ALL {
            let texts = Texts::proof(language);
            let ours = texts.say(Message::NoGraphics);
            let refused = WgpuError::CustomNativeAdapterSelectionError(ours.clone());
            assert_eq!(refusal(&eframe::Error::Wgpu(refused)), ours);
        }
        // What only the toolkit knows is left in its words.
        let other = eframe::Error::AppCreation("no reason".into());
        assert!(refusal(&other).contains("no reason"));
    }

    #[test]
    fn a_change_made_here_is_not_undone_by_what_another_window_set_meanwhile() {
        use deinklang_service::core::Core;
        use deinklang_service::hub::Hub;
        use deinklang_service::link::Local;
        use deinklang_service::proto::Lifetime;

        let audio = Scripted::new(AudioState::Running);
        let core = Core::new(audio, Config::default(), None);
        let hub = Hub::new(core, None, Lifetime::Stays);
        let here = Local::new(hub);
        let mut other = here.guest();
        let mut app = App::new(Box::new(here), Config::default(), None, None, Vec::new());
        let frame = egui::Context::default();
        app.tick(&frame);
        let set_at_the_other = |other: &mut Local<Scripted>| {
            let heard = std::iter::from_fn(|| other.next_event());
            let configs = heard.filter_map(|event| match event {
                Event::Config { config, .. } => Some(*config),
                _ => None,
            });
            configs.last()
        };
        assert_eq!(set_at_the_other(&mut other), None);

        // The other window turns one control and this one another, before
        // it has heard of that.
        let mut theirs = Config::default();
        theirs.macros.air = 0.9;
        other.send(Request::SetConfig(Box::new(theirs.clone())));
        app.config.macros.warmth = 0.8;
        app.tick(&frame);
        // The settings are set as a whole, and whoever set them last is
        // heard: this window keeps what it shows, and the other gets it.
        let mut ours = Config::default();
        ours.macros.warmth = 0.8;
        assert_eq!(app.config, ours);
        assert_eq!(set_at_the_other(&mut other), Some(ours));

        // With nothing changed here, what the other sets is taken.
        theirs.macros.warmth = 0.1;
        other.send(Request::SetConfig(Box::new(theirs.clone())));
        app.tick(&frame);
        assert_eq!(app.config, theirs);
        assert_eq!(set_at_the_other(&mut other), None);
    }

    #[test]
    fn meter_rises_at_once_and_falls_slowly() {
        let mut level = Level::default();
        level.update(-20.0, -10.0, 0.033);
        assert_eq!(level.peak, -10.0);
        assert_eq!(level.hold, -10.0);
        assert!(level.rms > -60.0);

        // Silence: the peak falls at a fixed rate ...
        level.update(SILENCE_DB, SILENCE_DB, 0.5);
        assert!((level.peak - (-10.0 - 18.0)).abs() < 1e-3);
        // ... while the hold line stays for a moment before it follows.
        assert_eq!(level.hold, -10.0);
        level.update(SILENCE_DB, SILENCE_DB, 1.0);
        assert!(level.hold < -10.0);
    }

    #[test]
    fn reduction_display_holds_the_maximum() {
        let mut view = MeterView::default();
        let mut snapshot = MeterSnapshot {
            input_peak_db: -20.0,
            input_rms_db: -30.0,
            output_peak_db: -12.0,
            output_rms_db: -20.0,
            gate_db: 0.0,
            compressor_db: 6.0,
            deesser_db: 0.0,
            limiter_db: 0.0,
            leveller_db: 9.0,
            voice: 1.0,
            active: true,
        };
        view.update(&snapshot, 0.033);
        assert_eq!(view.compressor_db, 6.0);
        assert_eq!(view.leveller_db, 9.0);
        snapshot.compressor_db = 0.0;
        view.update(&snapshot, 0.1);
        assert!((view.compressor_db - 3.6).abs() < 1e-3);
        view.update(&NOTHING, 10.0);
        assert_eq!(view.compressor_db, 0.0);
        assert_eq!(view.leveller_db, 0.0);
        assert_eq!(view.input.peak, SILENCE_DB);
    }
}
