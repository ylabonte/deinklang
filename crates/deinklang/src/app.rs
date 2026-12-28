//! The window: state, per-frame housekeeping and the overall layout.

use std::io::Write;
#[cfg(test)]
use std::path::PathBuf;
use std::time::Duration;

use deinklang_dsp::util::SILENCE_DB;
use deinklang_engine::identity::{ID, NAME};
use deinklang_engine::{InputDevice, MeterSnapshot, SAMPLE_RATE};
use deinklang_service::client::Notify;
use deinklang_service::link::{Line, Link, Outage};
use deinklang_service::proto::{AudioState, Event, Notice, Request, Welcome};
use deinklang_text::{Amount, Language, Message, Preference, Texts};
use eframe::egui::{self, Align, Align2, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};

use crate::config::Config;
use crate::spectrum::Spectrum;
use crate::widgets::{self, ButtonKind};
use crate::wizard::{Phase, Wizard};
use crate::{explain, icon, logbook, names, native, panels, theme};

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
/// The smallest the window can be made.
pub const MIN_WINDOW_SIZE: [f32; 2] = [1060.0, 740.0];

/// Space between the line next to the name and the controls to its right.
const TAGLINE_CLEARANCE: f32 = 24.0;

const FRAME_INTERVAL: Duration = Duration::from_millis(33);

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

    /// Lets everything fall back while no audio arrives.
    fn decay(&mut self, dt: f32) {
        self.update(
            &MeterSnapshot {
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
            },
            dt,
        );
    }
}

/// How the audio side is doing, for the status display.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Running,
    /// The microphone is being opened, or the service looked for.
    Connecting,
    Failed(deinklang_engine::Error),
    /// There is no line to the service that does the processing.
    Offline(Outage),
}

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
    link: Box<dyn Link>,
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
    pub devices: Vec<InputDevice>,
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
    /// What other programs call the virtual microphone, for telling the
    /// user which one to pick.
    pub microphone: String,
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
        // What a service on this system calls it. The service says so
        // itself as soon as there is one.
        let microphone = names::in_the_language_of_the_system(&wanted).microphone;
        let mut app = Self {
            sent: config.clone(),
            origin: file,
            changes: 0,
            config,
            line: link.line(),
            link,
            welcomed: false,
            offer: Offer::Held,
            without_line_since: None,
            input,
            measurement: 0,
            audio: AudioState::Connecting,
            devices: Vec::new(),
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
            microphone,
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
    /// audio side is `scripted`.
    #[cfg(test)]
    fn scripted(
        scripted: deinklang_service::audio::Scripted,
        config: Config,
        path: Option<PathBuf>,
        wanted: Vec<String>,
    ) -> Self {
        let mut named = None;
        let audio = |names| {
            named = Some(names);
            scripted.clone()
        };
        let file = path.as_ref().map(|path| path.display().to_string());
        let link = crate::line::local(audio, &config, path, &wanted);
        let mut app = Self::new(link, config, file, None, wanted);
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
            Status::Connecting => AudioState::Connecting,
            Status::Failed(error) => AudioState::Failed(error),
            Status::Offline(outage) => return Self::offline(config, outage),
        };
        let scripted = deinklang_service::audio::Scripted::new(state);
        Self::scripted(scripted, config, None, Vec::new())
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
        Self::scripted(scripted, config, Some(path), Vec::new())
    }

    /// Like [`Self::preview`] with audio running, on a system that says
    /// its user wants the languages `wanted`.
    #[cfg(test)]
    pub fn preview_on_system(config: Config, wanted: &[&str]) -> Self {
        let scripted = deinklang_service::audio::Scripted::new(AudioState::Running);
        let wanted = wanted.iter().map(|tag| (*tag).to_owned()).collect();
        Self::scripted(scripted, config, None, wanted)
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
            (Line::Up, AudioState::Failed(error)) => Status::Failed(error.clone()),
        }
    }

    /// Whether the window has no way to the sound of this system yet: not a
    /// fault, so it does not look like one.
    pub fn without_sound(&self) -> bool {
        self.status() == Status::Failed(deinklang_engine::Error::Unsupported)
    }

    /// Delay the processing adds with the stages that are switched on, in
    /// milliseconds.
    pub fn latency_ms(&self) -> f32 {
        let rate = SAMPLE_RATE as f32;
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
    /// and the service cannot have it. All of this has to hold:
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
    ///   it kept no file.
    ///
    /// **What nobody was told yet**, set in what the service has, in
    /// every other case on the same file. That is what was set here in
    /// the frame in which the line went down; nothing else can be, see
    /// [`Offer`]. A service that ended in order has written everything
    /// it was told, so the window knows nothing that the file does not,
    /// and the file may have changed since: somebody edited it, or
    /// another window set something on another service. The same goes
    /// for a line that the user asked for with the button, however the
    /// service before had ended: that can be any time later.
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
        // Whether the service before can have been told something that
        // is not in its file.
        let ahead = self.link.follows_a_crash() || self.unsaved || self.origin.is_none();
        let theirs = *welcome.config;
        if !first && same_file && service.untouched && ahead {
            // Everything stays as the window shows it, and is handed
            // over by the frame this is a part of.
        } else if same_file {
            self.config = theirs.with_changes(&self.sent, &self.config);
            if self.bypass == self.bypass_sent {
                self.bypass = welcome.status.bypass;
            }
        } else {
            let unsent = self.config != self.sent || self.bypass != self.bypass_sent;
            self.left_behind |= unsent;
            self.config = theirs.clone();
            self.bypass = welcome.status.bypass;
        }
        self.sent = theirs;
        self.bypass_sent = welcome.status.bypass;
        self.origin.clone_from(&service.config_file);
        // The service counts the changes of this line, from none.
        self.changes = 0;
        if let Some(input) = self.input.take() {
            self.config.input = Some(input);
        }
        self.audio = welcome.status.audio;
        self.unsaved = welcome.notice.is_some();
        self.notice = welcome.notice;
        self.microphone = welcome.microphone;
        // A measurement does not outlast the line it ran on, also if no
        // frame was drawn between that line and this one.
        self.wizard = None;
        self.link.send(Request::Watch(true));
        self.link.send(Request::ListInputs);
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
    fn send_changes(&mut self) {
        let changed = self.welcomed && self.config != self.sent;
        let request = Request::SetConfig(Box::new(self.config.clone()));
        if changed && self.link.send(request) {
            self.sent = self.config.clone();
            self.changes += 1;
        }
        self.send_bypass();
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
        let unsent = self.config != self.sent || self.bypass != self.bypass_sent;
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

    /// Everything that happens once per frame besides drawing.
    fn tick(&mut self, ctx: &egui::Context) {
        let (dt, now) = ctx.input(|i| (i.stable_dt.min(0.1), i.time));
        self.pass(dt, now);
        // A list that was open when the controls stopped being offered
        // goes with them: an entry in it is a control like any other,
        // and would set what nobody takes.
        if self.offer != Offer::Usable {
            egui::Popup::close_all(ctx);
        }
    }

    /// What a frame does that comes `dt` seconds after the one before,
    /// at `now` seconds on the window's clock.
    fn pass(&mut self, dt: f32, now: f64) {
        // Looked at before what has arrived is taken in: a line that is
        // up has said its welcome, so a frame that shows the line as up
        // shows what that service has.
        self.line = self.link.line();
        self.link.advance(now);

        let mut metered = false;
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
                    // that change is still to be sent or on its way.
                    if answered == self.changes && self.config == self.sent {
                        self.config = (*config).clone();
                        self.sent = *config;
                    }
                }
                Event::Status(status) => {
                    self.audio = status.audio;
                    self.bypass = status.bypass;
                    self.bypass_sent = status.bypass;
                }
                Event::Notice(notice) => {
                    self.unsaved = notice.is_some();
                    self.notice = notice;
                }
                Event::Inputs(devices) => self.devices = devices,
                Event::Live(live) => {
                    if let Some(snapshot) = live.meters {
                        self.meters.update(&snapshot, dt);
                        metered = true;
                    }
                    if let Some(bands) = live.bands {
                        self.spectrum.set_bands(*bands);
                    }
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
        if !metered {
            self.meters.decay(dt);
        }
        self.spectrum.update(dt);

        // The setting may have changed, in this window or in what the
        // service reported. What is drawn from here on is in the language
        // it asks for.
        let language = self.config.language.resolve(&self.wanted);
        self.texts = self.texts.in_language(language);
    }

    /// Draws one frame into `ui`, which is expected to span the window.
    pub fn draw(&mut self, ui: &mut Ui) {
        self.tick(ui.ctx());

        let window = ui.max_rect();
        ui.painter().rect_filled(window, 0.0, theme::BACKGROUND);
        let content = window.shrink(MARGIN);

        let (top, mut rest) = split_top(content, TOP_BAR_HEIGHT);
        place(ui, top, |ui| self.top_bar(ui));

        let texts = self.texts;
        let problem = match (self.status(), &self.notice) {
            (Status::Offline(outage), _) => Some(texts.say(Message::NoConnection {
                reason: &explain::outage(texts, &outage),
            })),
            (Status::Failed(error), _) if !self.without_sound() => {
                Some(texts.say(Message::NoSound {
                    reason: &explain::audio(texts, &error),
                }))
            }
            (_, Some(Notice::NotSaved(error))) => Some(texts.say(Message::NotSaved {
                reason: &explain::configuration(texts, error),
            })),
            (_, None) if self.left_behind => Some(texts.say(Message::LeftBehind)),
            (_, None) => self.without_sound().then(|| texts.say(Message::NoSoundYet)),
        };
        if let Some(problem) = problem {
            let (banner, below) = split_top(rest, 40.0);
            rest = below;
            place(ui, banner, |ui| self.banner(ui, &problem));
        }

        let meters = Rect::from_min_max(rest.min, pos2(rest.left() + METERS_WIDTH, rest.bottom()));
        let main = Rect::from_min_max(pos2(meters.right() + GAP, rest.top()), rest.max);
        // The displays are no controls; the one button among them sees
        // to itself.
        place(ui, meters, |ui| panels::meters(self, ui));

        let controls_height = if self.config.expert {
            EXPERT_CONTROLS_HEIGHT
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

        if self.wizard.is_some() {
            panels::calibration(self, ui.ctx());
        }

        // Meters and spectrum move all the time.
        ui.ctx().request_repaint_after(FRAME_INTERVAL);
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
                    self.withhold(ui);
                    self.language_selector(ui);
                    // Without sound there is no microphone to choose or to
                    // measure.
                    if self.without_sound() {
                        ui.disable();
                    }
                    // The selector has no body, so it wants a little more
                    // air.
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

                    self.input_selector(ui);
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

    /// The language: a quiet two letters at the end of the bar, with the
    /// choices behind them. It is set once, if ever.
    fn language_selector(&mut self, ui: &mut Ui) {
        let texts = self.texts;
        let button = widgets::quiet_button(
            ui,
            &texts.say(Message::LanguageCode),
            &texts.say(Message::LanguageSetting),
        );
        // What the system chooses, so that its entry says what it stands
        // for while another language is set.
        let system = texts.say(name_of(Preference::System.resolve(&self.wanted)));
        let mut choice = self.config.language;
        egui::Popup::menu(&button)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(4.0)
            // A list like that of the microphones next to it, with the
            // theme's room around each entry, not the tight rows of a menu.
            .style(egui::style::StyleModifier::default())
            .show(|ui| {
                for preference in Preference::all() {
                    let name = match preference.language() {
                        None => texts.say(Message::SystemLanguage { language: &system }),
                        Some(language) => texts.say(name_of(language)),
                    };
                    ui.selectable_value(&mut choice, preference, name);
                }
            });
        self.config.language = choice;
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
            .width(310.0)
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

    fn status_display(&self, ui: &mut Ui) {
        let texts = self.texts;
        let (color, text) = match self.status() {
            Status::Running => (
                theme::GOOD,
                Message::StatusActive {
                    delay: Amount::delay(self.latency_ms()),
                },
            ),
            Status::Connecting => (theme::WARN, Message::StatusConnecting),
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
        ui.painter()
            .circle_filled(pos2(rect.left() + 4.0, rect.center().y), 4.0, color);
        ui.painter().galley(
            pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0),
            galley,
            theme::TEXT_DIM,
        );
        if matches!(self.status(), Status::Running) {
            response.on_hover_text(texts.say(Message::StatusHint {
                microphone: &self.microphone,
            }));
        }
    }

    fn banner(&mut self, ui: &mut Ui, message: &str) {
        let rect = ui.max_rect().shrink2(vec2(0.0, 3.0));
        // What is no fault is not said in red, unless there is a fault too.
        let color = if self.without_sound() && self.notice.is_none() {
            theme::TEXT_DIM
        } else {
            theme::BAD
        };
        ui.painter().rect(
            rect,
            10.0,
            theme::fade(color, 0.12),
            egui::Stroke::new(1.0, theme::fade(color, 0.5)),
            egui::StrokeKind::Inside,
        );
        // What can be done about it, if anything.
        let status = self.status();
        let remedy = match &status {
            Status::Offline(outage) if explain::replaceable(outage) => {
                Some(Message::RestartService)
            }
            Status::Failed(_) if self.without_sound() => None,
            Status::Offline(_) | Status::Failed(_) => Some(Message::Reconnect),
            Status::Running | Status::Connecting => None,
        };
        let retry = remedy.is_some();
        let button = Rect::from_min_max(
            pos2(rect.right() - 138.0, rect.top() + 4.0),
            pos2(rect.right() - 4.0, rect.bottom() - 4.0),
        );
        let text_right = if retry {
            button.left() - 10.0
        } else {
            rect.right() - 14.0
        };
        // One line. A reason can be longer than the window is wide (the
        // name of a file, what a system said): then the line ends in an
        // ellipsis, and the pointer resting on it shows all of it.
        let left = rect.left() + 14.0;
        let mut line = egui::text::LayoutJob::simple_singleline(
            message.to_owned(),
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
        // away one that has no button.
        let (area, sense) = if retry {
            let beside_the_button = pos2(text_right, rect.bottom());
            (
                Rect::from_min_max(rect.min, beside_the_button),
                Sense::hover(),
            )
        } else {
            (rect, Sense::click())
        };
        let mut response = ui.allocate_rect(area, sense);
        if shortened {
            response = response.on_hover_text(message);
        }
        if let Some(remedy) = remedy {
            let text = self.texts.say(remedy);
            if widgets::button(ui, button, &text, ButtonKind::Secondary).clicked() {
                if matches!(status, Status::Offline(_)) {
                    self.link.retry();
                } else {
                    self.refresh_devices();
                    self.link.send(Request::RestartAudio);
                }
            }
        } else if response.clicked() {
            // What was on display: the one, or else the other.
            if self.notice.take().is_none() {
                self.left_behind = false;
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self) {
        // What it has to say goes where complaints go.
        self.leave(&mut logbook::pen());
    }
}

/// What a language is called in the list of languages: each in its own
/// words, whoever reads.
const fn name_of(language: Language) -> Message<'static> {
    match language {
        Language::En => Message::English,
        Language::De => Message::German,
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
        .with_icon(icon::of_the_window())
        .with_inner_size(WINDOW_SIZE)
        .with_min_inner_size(MIN_WINDOW_SIZE)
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
    let mut options = eframe::NativeOptions {
        viewport: viewport(),
        ..Default::default()
    };
    native::prepare(&mut options, Texts::new(config.language.resolve(&wanted)));
    eframe::run_native(
        NAME,
        options,
        Box::new(move |context| {
            let link = furnished(context, line);
            Ok(Box::new(App::new(link, config, file, input, wanted)))
        }),
    )
    .map_err(|e| e.to_string())
}

/// Makes the window that was opened look the way it is to look, and the
/// line that tells it when there is something new to show.
fn furnished(
    context: &eframe::CreationContext<'_>,
    line: impl FnOnce(Notify) -> Box<dyn Link>,
) -> Box<dyn Link> {
    native::opened(context);
    theme::install(&context.egui_ctx);
    let window = context.egui_ctx.clone();
    line(std::sync::Arc::new(move || window.request_repaint()))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use deinklang_service::proto::{Lifetime, ServiceInfo};
    use deinklang_text::proof;

    use super::*;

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
            status: deinklang_service::proto::Status {
                audio: AudioState::Running,
                bypass: false,
            },
            notice: None,
            microphone: "Microphone".into(),
            service: ServiceInfo {
                process: 4711,
                program: "0.1.0".into(),
                lifetime: Lifetime::Stays,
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
        assert_eq!(line.asked(), [set(&wanted), Request::SetBypass(true)]);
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
            vec![set(&warmer(0.9)), Request::SetBypass(true)],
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
        assert_eq!(line.asked(), [set(&warmer(0.9))]);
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
            assert_eq!(line.asked(), [set(&wanted), Request::SetBypass(true)]);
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
        app.pass(0.03, 1.0);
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
        app.pass(0.03, 10.0);
        assert_eq!(app.offer, Offer::Held);
        app.pass(0.03, 10.0 + DIM_AFTER_S);
        assert_eq!(app.offer, Offer::Dimmed);
        line.set_line(Line::Up);
        line.say(welcome(&Config::default(), None, true));
        app.pass(0.03, 11.0);
        assert_eq!(app.offer, Offer::Usable);
        // The next time it starts counting anew.
        line.set_line(Line::Connecting);
        app.pass(0.03, 20.0);
        assert_eq!(app.offer, Offer::Held);
        line.set_line(down);
        app.pass(0.03, 20.1);
        assert_eq!(app.offer, Offer::Dimmed);
        // Told to try again, it is looking for a service once more, and
        // nothing lights up for the attempt.
        app.link.retry();
        app.pass(0.03, 20.2);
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
    fn a_change_made_here_is_not_undone_by_what_another_window_set_meanwhile() {
        use deinklang_service::audio::Scripted;
        use deinklang_service::core::Core;
        use deinklang_service::hub::Hub;
        use deinklang_service::link::Local;
        use deinklang_service::proto::Lifetime;

        let audio = Scripted::new(AudioState::Running);
        let core = Core::new(audio, Config::default(), None);
        let hub = Hub::new(core, "Microphone".into(), None, Lifetime::Stays);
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
        view.decay(10.0);
        assert_eq!(view.compressor_db, 0.0);
        assert_eq!(view.leveller_db, 0.0);
        assert_eq!(view.input.peak, SILENCE_DB);
    }
}
