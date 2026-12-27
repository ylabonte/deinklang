//! The window: state, per-frame housekeeping and the overall layout.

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
use crate::{explain, names, panels, theme};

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
    /// The configuration the service has been given, and how many times
    /// it has been given one.
    sent: Config,
    changes: u64,
    link: Box<dyn Link>,
    /// Whether the service has ever said how things stand.
    welcomed: bool,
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
    pub bypass: bool,
    /// A problem worth showing that is not about audio (saving failed).
    pub notice: Option<Notice>,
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
    /// says how things stand, the window shows `config`. `input` is the
    /// microphone to switch to, if one was asked for, and `wanted` are
    /// the languages the system says its user wants.
    pub fn new(
        link: Box<dyn Link>,
        config: Config,
        input: Option<String>,
        wanted: Vec<String>,
    ) -> Self {
        let texts = Texts::new(config.language.resolve(&wanted));
        // What a service on this system calls it. The service says so
        // itself as soon as there is one.
        let microphone = names::in_the_language_of_the_system(&wanted).microphone;
        let mut app = Self {
            sent: config.clone(),
            changes: 0,
            config,
            link,
            welcomed: false,
            input,
            measurement: 0,
            audio: AudioState::Connecting,
            devices: Vec::new(),
            meters: MeterView::default(),
            spectrum: Spectrum::new(),
            wizard: None,
            bypass: false,
            notice: None,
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
        let link = crate::line::local(audio, &config, path, &wanted);
        let mut app = Self::new(link, config, None, wanted);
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
            fn send(&mut self, _request: Request) {}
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

        let mut app = Self::new(Box::new(Down(outage)), config, None, Vec::new());
        // Nothing reads its script: there is nobody to play it.
        app.scripted = Some(crate::cli::testing::unheard());
        app
    }

    /// An instance on `link` that was asked to use the microphone
    /// `input`, with a script that is `scripted`'s to look at.
    #[cfg(test)]
    pub fn on_line(
        link: Box<dyn Link>,
        config: Config,
        input: Option<String>,
        scripted: deinklang_service::audio::Scripted,
    ) -> Self {
        let mut app = Self::new(link, config, input, Vec::new());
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

    pub fn status(&self) -> Status {
        match (self.link.line(), &self.audio) {
            (Line::Down(outage), _) => Status::Offline(outage),
            (Line::Connecting, _) | (Line::Up, AudioState::Connecting) => Status::Connecting,
            (Line::Up, AudioState::Running) => Status::Running,
            (Line::Up, AudioState::Failed(error)) => Status::Failed(error.clone()),
        }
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
        self.link.send(Request::SetBypass(bypass));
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
    fn arrive(&mut self, welcome: Welcome) {
        let first = !self.welcomed;
        self.welcomed = true;
        // The first time, the service knows best: it may have been running
        // for days. Later this window knows something too: what a service
        // that has only just started was never told, and what was changed
        // here while there was no line.
        let fresh = !first && welcome.service.untouched;
        let ours = fresh || (!first && self.config != self.sent);
        self.sent = *welcome.config;
        // The service counts the changes of this line, from none.
        self.changes = 0;
        if !ours {
            self.config = self.sent.clone();
        }
        if let Some(input) = self.input.take() {
            self.config.input = Some(input);
        }
        if fresh && self.bypass {
            self.link.send(Request::SetBypass(true));
        } else {
            self.bypass = welcome.status.bypass;
        }
        self.audio = welcome.status.audio;
        self.notice = welcome.notice;
        self.microphone = welcome.microphone;
        self.link.send(Request::Watch(true));
        self.link.send(Request::ListInputs);
    }

    /// Hands the service what the controls have changed. Not before it
    /// has said how things stand, and not while there is no line: what is
    /// changed meanwhile is handed over when there is one again.
    fn send_changes(&mut self) {
        let up = self.welcomed && self.link.line() == Line::Up;
        if up && self.config != self.sent {
            self.sent = self.config.clone();
            self.changes += 1;
            self.link
                .send(Request::SetConfig(Box::new(self.sent.clone())));
        }
    }

    /// Everything that happens once per frame besides drawing.
    fn tick(&mut self, ctx: &egui::Context) {
        let (dt, now) = ctx.input(|i| (i.stable_dt.min(0.1), i.time));

        self.link.advance(now);

        let mut metered = false;
        while let Some(event) = self.link.next_event() {
            match event {
                Event::Welcome(welcome) => self.arrive(*welcome),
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
                }
                Event::Notice(notice) => self.notice = notice,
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
        if self.link.line() != Line::Up {
            // A measurement does not outlast the line it runs on.
            self.wizard = None;
        }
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
            (Status::Failed(error), _) => Some(texts.say(Message::NoSound {
                reason: &explain::audio(texts, &error),
            })),
            (_, Some(Notice::NotSaved(error))) => Some(texts.say(Message::NotSaved {
                reason: &explain::configuration(texts, error),
            })),
            (_, None) => None,
        };
        if let Some(problem) = problem {
            let (banner, below) = split_top(rest, 40.0);
            rest = below;
            place(ui, banner, |ui| self.banner(ui, &problem));
        }

        let meters = Rect::from_min_max(rest.min, pos2(rest.left() + METERS_WIDTH, rest.bottom()));
        let main = Rect::from_min_max(pos2(meters.right() + GAP, rest.top()), rest.max);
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
        place(ui, chain, |ui| panels::chain(self, ui, &settings));
        place(ui, controls, |ui| panels::controls(self, ui));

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

        // Mark: a rounded square with a little waveform.
        let mark = Rect::from_min_size(pos2(rect.left(), rect.center().y - 15.0), vec2(30.0, 30.0));
        painter.rect_filled(mark, 9.0, theme::ACCENT);
        for (index, height) in [8.0_f32, 16.0, 11.0, 5.0].into_iter().enumerate() {
            let x = mark.left() + 8.0 + 4.7 * index as f32;
            painter.rect_filled(
                Rect::from_center_size(pos2(x, mark.center().y), vec2(2.6, height)),
                1.3,
                egui::Color32::from_rgb(0x24, 0x16, 0x06),
            );
        }
        let title = painter.text(
            pos2(mark.right() + 11.0, rect.center().y),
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

                self.language_selector(ui);
                // The selector has no body, so it wants a little more air.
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
        ui.painter().rect(
            rect,
            10.0,
            theme::fade(theme::BAD, 0.12),
            egui::Stroke::new(1.0, theme::fade(theme::BAD, 0.5)),
            egui::StrokeKind::Inside,
        );
        // What can be done about it, if anything.
        let status = self.status();
        let remedy = match &status {
            Status::Offline(outage) if explain::replaceable(outage) => {
                Some(Message::RestartService)
            }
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
            self.notice = None;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self) {
        // Also what the very last frame changed.
        self.send_changes();
        self.link.close();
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
        .with_inner_size(WINDOW_SIZE)
        .with_min_inner_size(MIN_WINDOW_SIZE)
}

/// Opens the window and returns when it has been closed, or with what the
/// window system said if it could not be opened. `line` makes the line to
/// the service once there is a window, and is handed what tells the window
/// that there is something new to show. `input` is the microphone to
/// switch to, if one was asked for, and `wanted` are the languages the
/// system says its user wants.
pub fn run(
    line: impl FnOnce(Notify) -> Box<dyn Link> + 'static,
    config: Config,
    input: Option<String>,
    wanted: Vec<String>,
) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: viewport(),
        ..Default::default()
    };
    eframe::run_native(
        NAME,
        options,
        Box::new(move |context| {
            theme::install(&context.egui_ctx);
            let window = context.egui_ctx.clone();
            let link = line(std::sync::Arc::new(move || window.request_repaint()));
            Ok(Box::new(App::new(link, config, input, wanted)))
        }),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut app = App::new(Box::new(here), Config::default(), None, Vec::new());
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
