//! The window: state, per-frame housekeeping and the overall layout.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Align, Align2, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use stimmwerk_dsp::Settings;
use stimmwerk_dsp::util::SILENCE_DB;
use stimmwerk_engine::{
    Engine, EngineConfig, InputDevice, MeterSnapshot, SAMPLE_RATE, StreamState,
};

use crate::cli::VIRTUAL_MIC_NAME;
use crate::config::Config;
use crate::spectrum::Spectrum;
use crate::widgets::{self, ButtonKind};
use crate::wizard::Wizard;
use crate::{panels, theme};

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

/// Changes are written to disk once nothing has changed for this long.
const SAVE_DELAY_S: f64 = 0.8;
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
    Connecting,
    Failed(String),
}

pub struct App {
    pub config: Config,
    config_path: Option<PathBuf>,
    /// What is on disk, to notice changes.
    saved: Config,
    changed_at: Option<f64>,
    engine: Option<Engine>,
    engine_error: Option<String>,
    /// The parameters the engine currently runs with.
    applied: Settings,
    pub devices: Vec<InputDevice>,
    pub meters: MeterView,
    pub spectrum: Spectrum,
    scratch: Vec<f32>,
    pub wizard: Option<Wizard>,
    pub bypass: bool,
    /// A problem worth showing that is not about audio (saving failed).
    notice: Option<String>,
    /// Without audio, for looking at the interface with canned content.
    preview: Option<Status>,
}

impl App {
    pub fn new(config: Config, config_path: Option<PathBuf>) -> Self {
        let mut app = Self::without_audio(config, config_path);
        app.refresh_devices();
        app.start_engine();
        app
    }

    fn without_audio(config: Config, config_path: Option<PathBuf>) -> Self {
        Self {
            saved: config.clone(),
            applied: config.effective_settings(),
            config,
            config_path,
            changed_at: None,
            engine: None,
            engine_error: None,
            devices: Vec::new(),
            meters: MeterView::default(),
            spectrum: Spectrum::new(SAMPLE_RATE as f32),
            scratch: Vec::new(),
            wizard: None,
            bypass: false,
            notice: None,
            preview: None,
        }
    }

    /// An instance that shows the given status and never touches audio or
    /// the disk.
    #[cfg(test)]
    pub fn preview(config: Config, status: Status) -> Self {
        let mut app = Self::without_audio(config, None);
        app.preview = Some(status);
        app
    }

    /// Moves the meters as if the engine had reported `snapshot`.
    #[cfg(test)]
    pub fn feed_meters(&mut self, snapshot: &MeterSnapshot) {
        self.meters.update(snapshot, 0.033);
    }

    pub fn status(&self) -> Status {
        if let Some(status) = &self.preview {
            return status.clone();
        }
        if let Some(message) = &self.engine_error {
            return Status::Failed(message.clone());
        }
        match self.engine.as_ref().map(Engine::state) {
            Some(StreamState::Running) => Status::Running,
            Some(StreamState::Failed(message)) => Status::Failed(message),
            Some(StreamState::Connecting) | None => Status::Connecting,
        }
    }

    /// Delay the processing adds with the stages that are switched on, in
    /// milliseconds.
    pub fn latency_ms(&self) -> f32 {
        let rate = SAMPLE_RATE as f32;
        self.config.effective_settings().latency_samples(rate) as f32 * 1000.0 / rate
    }

    pub fn refresh_devices(&mut self) {
        if self.preview.is_some() {
            return;
        }
        // On failure the status display already tells what is wrong; the
        // list just stays as it was.
        if let Ok(devices) = stimmwerk_engine::inputs() {
            self.devices = devices;
        }
    }

    pub fn start_engine(&mut self) {
        if self.preview.is_some() {
            return;
        }
        // The old stream has to be gone before the new one claims the name
        // of the virtual microphone.
        self.engine = None;
        self.engine_error = None;
        let settings = self.config.effective_settings();
        match Engine::start(EngineConfig {
            input: self.config.input.clone(),
            virtual_mic_name: VIRTUAL_MIC_NAME.to_owned(),
            settings,
        }) {
            Ok(engine) => {
                engine.set_bypass(self.bypass);
                self.applied = settings;
                self.engine = Some(engine);
            }
            Err(error) => self.engine_error = Some(error.to_string()),
        }
    }

    pub fn select_input(&mut self, input: Option<String>) {
        if self.config.input != input {
            self.config.input = input;
            self.start_engine();
        }
    }

    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass = bypass;
        if let Some(engine) = &self.engine {
            engine.set_bypass(bypass);
        }
    }

    /// Everything that happens once per frame besides drawing.
    fn tick(&mut self, ctx: &egui::Context) {
        let (dt, now) = ctx.input(|i| (i.stable_dt.min(0.1), i.time));

        if let Some(engine) = &mut self.engine {
            engine.poll();
            let snapshot = engine.meters();
            if snapshot.active {
                self.meters.update(&snapshot, dt);
            } else {
                self.meters.decay(dt);
            }

            self.scratch.clear();
            engine.read_output(&mut self.scratch);
            self.spectrum.push(&self.scratch);

            self.scratch.clear();
            engine.read_input(&mut self.scratch);
            if let Some(wizard) = &mut self.wizard {
                wizard.feed(&self.scratch);
            }

            let settings = self.config.effective_settings();
            if settings != self.applied {
                engine.set_settings(&settings);
                self.applied = settings;
            }
        } else if self.preview.is_none() {
            self.meters.decay(dt);
        }
        self.spectrum.update(dt);

        if self.config != self.saved {
            let changed_at = *self.changed_at.get_or_insert(now);
            if now - changed_at >= SAVE_DELAY_S {
                self.save();
            }
        }
    }

    /// Writes the configuration to disk if it has changed.
    pub fn save(&mut self) {
        self.changed_at = None;
        if self.config == self.saved {
            return;
        }
        self.saved = self.config.clone();
        if let Some(path) = &self.config_path {
            self.notice = self
                .config
                .save(path)
                .err()
                .map(|e| format!("Einstellungen konnten nicht gespeichert werden: {e}"));
        }
    }

    /// Draws one frame into `ui`, which is expected to span the window.
    pub fn draw(&mut self, ui: &mut Ui) {
        self.tick(ui.ctx());

        let window = ui.max_rect();
        ui.painter().rect_filled(window, 0.0, theme::BACKGROUND);
        let content = window.shrink(MARGIN);

        let (top, mut rest) = split_top(content, TOP_BAR_HEIGHT);
        place(ui, top, |ui| self.top_bar(ui));

        let problem = match self.status() {
            Status::Failed(message) => Some(format!("Kein Ton: {message}")),
            _ => self.notice.clone(),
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
            SIMPLE_CONTROLS_HEIGHT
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
            "Stimmwerk",
            theme::semibold(18.5),
            theme::TEXT,
        );
        painter.text(
            pos2(title.right() + 12.0, rect.center().y + 1.5),
            Align2::LEFT_CENTER,
            "Dein Mikrofon, aufbereitet für Voice-Chats",
            theme::regular(12.5),
            theme::TEXT_MUTED,
        );

        ui.scope_builder(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                let text = "Einmessen";
                let size = vec2(widgets::button_width(ui, text), 32.0);
                let (button, _) = ui.allocate_exact_size(size, Sense::hover());
                if widgets::button(ui, button, text, ButtonKind::Secondary)
                    .on_hover_text("Misst Raum und Stimme und stellt die Pegel darauf ein.")
                    .clicked()
                {
                    self.wizard = Some(Wizard::new(SAMPLE_RATE as f32));
                }

                self.input_selector(ui);
                self.status_display(ui);
            },
        );
    }

    fn input_selector(&mut self, ui: &mut Ui) {
        const DEFAULT: &str = "Systemstandard";
        let current = match &self.config.input {
            None => DEFAULT.to_owned(),
            Some(id) => self
                .devices
                .iter()
                .find(|device| &device.id == id)
                .map_or_else(|| format!("{id} (nicht verbunden)"), |d| d.name.clone()),
        };
        let mut choice = self.config.input.clone();
        let combo = egui::ComboBox::from_id_salt("input")
            .width(310.0)
            .truncate()
            .selected_text(current)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, None, DEFAULT);
                for device in &self.devices {
                    ui.selectable_value(&mut choice, Some(device.id.clone()), &device.name);
                }
            });
        let opened = combo.response.clicked();
        combo.response.accessible_name("Mikrofon");
        if opened {
            // Opening the list: see what is plugged in right now.
            self.refresh_devices();
        }
        self.select_input(choice);
    }

    fn status_display(&self, ui: &mut Ui) {
        let (color, text) = match self.status() {
            Status::Running => (
                theme::GOOD,
                format!("Aktiv · {}", widgets::milliseconds(self.latency_ms())),
            ),
            Status::Connecting => (theme::WARN, "Verbinde …".to_owned()),
            Status::Failed(_) => (theme::BAD, "Fehler".to_owned()),
        };
        let galley = ui
            .painter()
            .layout_no_wrap(text, theme::medium(12.5), theme::TEXT_DIM);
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
            response.on_hover_text(format!(
                "Wähle im Voice-Chat „{VIRTUAL_MIC_NAME}“ als Mikrofon.\n\
                 Die Zahl ist die Verzögerung durch die Bearbeitung; sie hängt \
                 davon ab, welche Stufen der Kette eingeschaltet sind. Dazu \
                 kommt ein Block des Audiosystems, typisch 5 ms."
            ));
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
        let retry = matches!(self.status(), Status::Failed(_));
        let button = Rect::from_min_max(
            pos2(rect.right() - 138.0, rect.top() + 4.0),
            pos2(rect.right() - 4.0, rect.bottom() - 4.0),
        );
        let text_right = if retry {
            button.left() - 10.0
        } else {
            rect.right() - 14.0
        };
        let galley = ui.painter().layout(
            message.to_owned(),
            theme::regular(12.5),
            theme::TEXT,
            f32::INFINITY,
        );
        let clip = Rect::from_min_max(rect.min, pos2(text_right, rect.bottom()));
        ui.painter().with_clip_rect(clip).galley(
            pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0),
            galley,
            theme::TEXT,
        );
        if retry {
            if widgets::button(ui, button, "Neu verbinden", ButtonKind::Secondary).clicked() {
                self.refresh_devices();
                self.start_engine();
            }
        } else if ui.allocate_rect(rect, Sense::click()).clicked() {
            self.notice = None;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self) {
        self.save();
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

pub fn run(config: Config, config_path: Option<PathBuf>) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Stimmwerk")
            .with_app_id("stimmwerk")
            .with_inner_size(WINDOW_SIZE)
            .with_min_inner_size(MIN_WINDOW_SIZE),
        ..Default::default()
    };
    eframe::run_native(
        "Stimmwerk",
        options,
        Box::new(move |context| {
            theme::install(&context.egui_ctx);
            Ok(Box::new(App::new(config, config_path)))
        }),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            voice: 1.0,
            active: true,
        };
        view.update(&snapshot, 0.033);
        assert_eq!(view.compressor_db, 6.0);
        snapshot.compressor_db = 0.0;
        view.update(&snapshot, 0.1);
        assert!((view.compressor_db - 3.6).abs() < 1e-3);
        view.decay(10.0);
        assert_eq!(view.compressor_db, 0.0);
        assert_eq!(view.input.peak, SILENCE_DB);
    }
}
