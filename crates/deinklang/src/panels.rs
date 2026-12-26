//! The contents of the cards and of the calibration dialog.

use std::ops::RangeInclusive;

use deinklang_dsp::calibration::{Error as CalibrationError, Report};
use deinklang_dsp::eq::response_db;
use deinklang_dsp::{Macros, Settings, Stage};
use deinklang_engine::SAMPLE_RATE;
use deinklang_engine::identity::NAME;
use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Layout, Pos2, Rect, RichText, Role, Sense, Shape,
    Stroke, Ui, WidgetInfo, pos2, vec2,
};

use crate::app::{App, GAP, Level, place};
use crate::spectrum::{self, MAX_HZ, MIN_HZ};
use crate::theme;
use crate::widgets::{self, ButtonKind, Knob, MINUS, Slider};
use crate::wizard::{Phase, SILENCE_S, SPEECH_S};

const CARD_PADDING: f32 = 16.0;
/// Space a card's caption takes at its top.
const CAPTION_HEIGHT: f32 = 40.0;

fn card_caption(ui: &Ui, rect: Rect, text: &str) {
    widgets::caption(
        ui,
        rect.left_top() + vec2(CARD_PADDING, 15.0),
        Align2::LEFT_TOP,
        text,
    );
}

// --- Levels ---------------------------------------------------------------

pub fn meters(app: &mut App, ui: &mut Ui) {
    let rect = ui.max_rect();
    widgets::card(ui, rect);
    card_caption(ui, rect, "Pegel");

    let button = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.bottom() - 12.0 - 34.0),
        pos2(rect.right() - 12.0, rect.bottom() - 12.0),
    );
    let (text, kind) = if app.bypass {
        ("Original aktiv", ButtonKind::Engaged)
    } else {
        ("Original hören", ButtonKind::Secondary)
    };
    if widgets::button(ui, button, text, kind)
        .on_hover_text("Schaltet zum Vergleich auf das unbearbeitete Mikrofonsignal um.")
        .clicked()
    {
        app.set_bypass(!app.bypass);
    }

    let area = Rect::from_min_max(
        pos2(
            rect.left() + CARD_PADDING + 2.0,
            rect.top() + CAPTION_HEIGHT + 4.0,
        ),
        pos2(rect.right() - CARD_PADDING - 2.0, button.top() - 58.0),
    );
    let bar_width = 24.0;
    let bars = [
        (
            Rect::from_min_max(area.min, pos2(area.left() + bar_width, area.bottom())),
            app.meters.input,
            "IN",
        ),
        (
            Rect::from_min_max(pos2(area.right() - bar_width, area.top()), area.max),
            app.meters.output,
            "OUT",
        ),
    ];
    for (bar, level, name) in bars {
        widgets::level_meter(ui, bar, level.rms, level.peak, level.hold);
        ui.painter().text(
            pos2(bar.center().x, bar.bottom() + 10.0),
            Align2::CENTER_TOP,
            name,
            theme::medium(11.0),
            theme::TEXT_MUTED,
        );
        ui.painter().text(
            pos2(bar.center().x, bar.bottom() + 27.0),
            Align2::CENTER_TOP,
            level_text(&level),
            theme::semibold(12.5),
            level_color(level.hold),
        );
    }

    // The scale between the two bars.
    for db in [0.0_f32, -12.0, -24.0, -36.0, -48.0, -60.0] {
        let t = (db - widgets::METER_FLOOR_DB) / -widgets::METER_FLOOR_DB;
        let y = area.bottom() - t * area.height();
        ui.painter().text(
            pos2(area.center().x, y),
            Align2::CENTER_CENTER,
            widgets::number(db, 0),
            theme::regular(10.5),
            theme::TEXT_MUTED,
        );
    }
}

fn level_text(level: &Level) -> String {
    if level.hold <= widgets::METER_FLOOR_DB {
        "–".to_owned()
    } else {
        widgets::number(level.hold, 0)
    }
}

fn level_color(db: f32) -> Color32 {
    if db > -3.0 {
        theme::BAD
    } else if db > -12.0 {
        theme::WARN
    } else {
        theme::TEXT
    }
}

// --- Tone -----------------------------------------------------------------

/// The tone curve spans this many dB up and down.
const CURVE_RANGE_DB: f32 = 15.0;
/// Levels at the bottom and top edge of the spectrum.
const SPECTRUM_RANGE_DB: (f32, f32) = (-100.0, -10.0);

pub fn tone(app: &App, ui: &mut Ui, settings: &Settings) {
    let rect = ui.max_rect();
    widgets::card(ui, rect);
    card_caption(ui, rect, "Klang");

    // Legend, right-aligned in the caption row.
    let mut x = rect.right() - CARD_PADDING;
    for (color, text) in [(theme::GOOD, "Ausgang"), (theme::ACCENT, "Klangkurve")] {
        let label = ui.painter().text(
            pos2(x, rect.top() + 20.0),
            Align2::RIGHT_CENTER,
            text,
            theme::regular(11.5),
            theme::TEXT_MUTED,
        );
        ui.painter()
            .circle_filled(pos2(label.left() - 9.0, rect.top() + 20.0), 3.5, color);
        x = label.left() - 30.0;
    }

    let plot = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.top() + CAPTION_HEIGHT),
        pos2(rect.right() - 12.0, rect.bottom() - 12.0),
    );
    let painter = ui.painter().with_clip_rect(plot);
    painter.rect_filled(plot, 10.0, theme::WELL);

    let x_of = |hz: f32| plot.left() + (hz / MIN_HZ).ln() / (MAX_HZ / MIN_HZ).ln() * plot.width();
    let y_of = |db: f32| plot.center().y - db / CURVE_RANGE_DB * (plot.height() / 2.0 - 16.0);
    let grid = Stroke::new(1.0, theme::fade(theme::BORDER, 0.7));

    for hz in [
        50.0_f32, 100.0, 200.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0,
    ] {
        painter.line_segment(
            [pos2(x_of(hz), plot.top()), pos2(x_of(hz), plot.bottom())],
            grid,
        );
    }
    for (hz, label) in [(100.0, "100 Hz"), (1_000.0, "1 kHz"), (10_000.0, "10 kHz")] {
        painter.text(
            pos2(x_of(hz) + 6.0, plot.bottom() - 6.0),
            Align2::LEFT_BOTTOM,
            label,
            theme::regular(10.5),
            theme::TEXT_MUTED,
        );
    }
    for db in [-12.0_f32, -6.0, 0.0, 6.0, 12.0] {
        let stroke = if db == 0.0 {
            Stroke::new(1.0, theme::BORDER)
        } else {
            grid
        };
        painter.line_segment(
            [pos2(plot.left(), y_of(db)), pos2(plot.right(), y_of(db))],
            stroke,
        );
        painter.text(
            pos2(plot.left() + 8.0, y_of(db) - 3.0),
            Align2::LEFT_BOTTOM,
            format!("{} dB", widgets::signed(db, 0)),
            theme::regular(10.5),
            theme::TEXT_MUTED,
        );
    }

    // What leaves the chain right now.
    let levels = smoothed(app.spectrum.levels());
    let (low, high) = SPECTRUM_RANGE_DB;
    let outline: Vec<Pos2> = levels
        .iter()
        .enumerate()
        .map(|(index, &level)| {
            let t = ((level - low) / (high - low)).clamp(0.0, 1.0);
            pos2(
                x_of(spectrum::frequency(index)),
                plot.bottom() - t * plot.height(),
            )
        })
        .collect();
    let mut mesh = egui::Mesh::default();
    for (index, point) in outline.iter().enumerate() {
        mesh.colored_vertex(*point, theme::fade(theme::GOOD, 0.28));
        mesh.colored_vertex(pos2(point.x, plot.bottom()), theme::fade(theme::GOOD, 0.03));
        if index > 0 {
            let i = 2 * index as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(
        outline,
        Stroke::new(1.2, theme::fade(theme::GOOD, 0.6)),
    ));

    // What low cut and equaliser do to the tone.
    let response = |hz: f32| {
        response_db(&settings.highpass, &settings.eq, SAMPLE_RATE as f32, hz)
            .clamp(-2.0 * CURVE_RANGE_DB, 2.0 * CURVE_RANGE_DB)
    };
    const STEPS: usize = 200;
    let curve: Vec<Pos2> = (0..=STEPS)
        .map(|step| {
            let hz = MIN_HZ * (MAX_HZ / MIN_HZ).powf(step as f32 / STEPS as f32);
            pos2(x_of(hz), y_of(response(hz)))
        })
        .collect();
    painter.add(Shape::line(
        curve.clone(),
        Stroke::new(7.0, theme::fade(theme::ACCENT, 0.10)),
    ));
    painter.add(Shape::line(curve, Stroke::new(2.0, theme::ACCENT)));

    if settings.eq.enabled {
        let eq = &settings.eq;
        let mut bands = vec![
            ("Wärme", eq.warmth),
            ("Präsenz", eq.presence),
            ("Luft", eq.air),
        ];
        if app.config.expert {
            bands.push(("Mulm", eq.mud));
        }
        for (name, band) in bands {
            let point = pos2(x_of(band.freq_hz), y_of(response(band.freq_hz)));
            painter.circle_filled(point, 5.5, theme::WELL);
            painter.circle_filled(point, 3.5, theme::ACCENT);
            let (offset, anchor) = if band.gain_db < 0.0 {
                (12.0, Align2::CENTER_TOP)
            } else {
                (-12.0, Align2::CENTER_BOTTOM)
            };
            painter.text(
                point + vec2(0.0, offset),
                anchor,
                name,
                theme::medium(11.0),
                theme::TEXT_DIM,
            );
        }
    }
}

/// Averages each point with its neighbours (in power), so that single
/// harmonics do not turn the display into a comb.
fn smoothed(levels: &[f32; spectrum::POINTS]) -> [f32; spectrum::POINTS] {
    let power = |index: usize| 10.0_f32.powf(levels[index] / 10.0);
    std::array::from_fn(|index| {
        let before = power(index.saturating_sub(1));
        let after = power((index + 1).min(spectrum::POINTS - 1));
        10.0 * (0.25 * before + 0.5 * power(index) + 0.25 * after).log10()
    })
}

// --- Signal path ----------------------------------------------------------

struct Chip {
    stage: Stage,
    name: &'static str,
    /// What the stage is for, in a sentence or two.
    purpose: &'static str,
    value: String,
    /// How hard the stage works right now (0..1) and in which colour.
    activity: Option<(f32, Color32)>,
}

/// A gain reduction for the narrow space of a chip: one decimal while it
/// is small, whole decibels from ten on.
fn reduction_text(db: f32) -> String {
    if db < 0.05 {
        "0 dB".to_owned()
    } else if db < 9.95 {
        format!("{MINUS}{} dB", widgets::number(db, 1))
    } else {
        format!("{MINUS}{} dB", widgets::number(db, 0))
    }
}

/// Delay a stage adds while it runs, in milliseconds.
fn stage_delay_ms(stage: Stage) -> f32 {
    stage.latency_samples(SAMPLE_RATE as f32) as f32 * 1000.0 / SAMPLE_RATE as f32
}

/// The stages in signal order. Each one shows what it does and what it
/// costs in delay, and a click switches it on or off.
pub fn chain(app: &mut App, ui: &mut Ui, s: &Settings) {
    let rect = ui.max_rect();
    widgets::card(ui, rect);
    let m = &app.meters;
    let chips = [
        Chip {
            stage: Stage::Highpass,
            name: "Hochpass",
            purpose: "Entfernt Rumpeln und Trittschall unterhalb der Stimme.",
            value: format!("{:.0} Hz", s.highpass.freq_hz),
            activity: None,
        },
        Chip {
            stage: Stage::Denoise,
            name: "Rauschfilter",
            purpose: "Nimmt Lüfter, Tastatur und Raumrauschen heraus. \
                      Arbeitet dafür in Blöcken von 10 ms.",
            // A limit, not what is being removed right now.
            value: format!("bis {} dB", widgets::number(s.denoise.reduction_db, 0)),
            activity: None,
        },
        Chip {
            stage: Stage::Gate,
            name: "Gate",
            purpose: "Dreht das Mikrofon leiser, solange niemand spricht.",
            value: reduction_text(m.gate_db),
            activity: Some((m.gate_db / s.gate.range_db.max(1.0), theme::ACCENT)),
        },
        Chip {
            stage: Stage::Compressor,
            name: "Kompressor",
            purpose: "Gleicht laute und leise Stellen einander an.",
            value: reduction_text(m.compressor_db),
            activity: Some((m.compressor_db / 12.0, theme::ACCENT)),
        },
        Chip {
            stage: Stage::Eq,
            name: "Klang",
            purpose: "Vier Bänder für Mulm, Wärme, Präsenz und Luft.",
            value: "EQ".to_owned(),
            activity: None,
        },
        Chip {
            stage: Stage::DeEsser,
            name: "De-Esser",
            purpose: "Senkt die Höhen nur während scharfer S-Laute ab.",
            value: reduction_text(m.deesser_db),
            activity: Some((m.deesser_db / s.deesser.range_db.max(1.0), theme::ACCENT)),
        },
        Chip {
            stage: Stage::Limiter,
            name: "Limiter",
            purpose: "Fängt Spitzen ab, damit nichts übersteuert. \
                      Schaut dafür ein Stück voraus.",
            value: reduction_text(m.limiter_db),
            activity: Some((m.limiter_db / 6.0, theme::BAD)),
        },
    ];

    let inner = rect.shrink2(vec2(10.0, 9.0));
    let arrow = 14.0;
    let width = (inner.width() - arrow * (chips.len() - 1) as f32) / chips.len() as f32;
    let mut clicked = None;
    for (index, chip) in chips.iter().enumerate() {
        let cell = Rect::from_min_size(
            pos2(inner.left() + (width + arrow) * index as f32, inner.top()),
            vec2(width, inner.height()),
        );
        let on = s.stage_enabled(chip.stage);
        let delay_ms = stage_delay_ms(chip.stage);

        let response = ui
            .allocate_rect(cell, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| {
            WidgetInfo::selected(Role::Switch, true, on, format!("Stufe {}", chip.name))
        });
        if response.clicked() {
            clicked = Some(chip.stage);
        }
        let hovered = response.hovered();
        response.on_hover_text(format!(
            "{}\n{}\nEin Klick schaltet die Stufe {}.",
            chip.purpose,
            if delay_ms > 0.0 {
                format!(
                    "Verzögert das Signal um {}.",
                    widgets::milliseconds(delay_ms)
                )
            } else {
                "Verzögert das Signal nicht.".to_owned()
            },
            if on { "aus" } else { "ein" },
        ));

        let painter = ui.painter().with_clip_rect(cell);
        let (fill, track) = if hovered {
            (theme::RAISED, theme::RAISED_HOVER)
        } else {
            (theme::WELL, theme::RAISED)
        };
        painter.rect_filled(cell, 9.0, fill);
        let (name_color, value_color) = if on {
            (theme::TEXT, theme::TEXT_DIM)
        } else {
            (theme::TEXT_MUTED, theme::TEXT_MUTED)
        };
        painter.text(
            cell.left_top() + vec2(11.0, 8.0),
            Align2::LEFT_TOP,
            chip.name,
            theme::medium(12.5),
            name_color,
        );
        // A lamp that is lit while the stage runs.
        let lamp = pos2(cell.right() - 13.0, cell.top() + 16.0);
        if on {
            painter.circle_filled(lamp, 3.0, theme::ACCENT);
        } else {
            painter.circle_stroke(lamp, 2.6, Stroke::new(1.2, theme::TEXT_MUTED));
        }

        let second_row = cell.top() + 27.0;
        painter.text(
            pos2(cell.left() + 11.0, second_row),
            Align2::LEFT_TOP,
            if on { chip.value.as_str() } else { "aus" },
            theme::regular(11.5),
            value_color,
        );
        if on {
            // What the stage costs. A stage that is off costs nothing.
            painter.text(
                pos2(cell.right() - 10.0, second_row),
                Align2::RIGHT_TOP,
                widgets::milliseconds(delay_ms),
                theme::regular(11.5),
                if delay_ms > 0.0 {
                    theme::WARN
                } else {
                    theme::TEXT_MUTED
                },
            );
        }
        if let (Some((amount, color)), true) = (chip.activity, on) {
            let bar = Rect::from_min_max(
                pos2(cell.left() + 11.0, cell.bottom() - 9.0),
                pos2(cell.right() - 11.0, cell.bottom() - 6.0),
            );
            painter.rect_filled(bar, 1.5, track);
            if amount > 0.005 {
                let fill = Rect::from_min_size(
                    bar.min,
                    vec2(
                        (bar.width() * amount.clamp(0.0, 1.0)).max(4.0),
                        bar.height(),
                    ),
                );
                painter.rect_filled(fill, 1.5, color);
            }
        }
        if index + 1 < chips.len() {
            ui.painter().text(
                pos2(cell.right() + arrow / 2.0, cell.center().y - 1.0),
                Align2::CENTER_CENTER,
                "›",
                theme::regular(15.0),
                theme::TEXT_MUTED,
            );
        }
    }
    if let Some(stage) = clicked {
        app.config.toggle_stage(stage);
    }
}

// --- Controls -------------------------------------------------------------

pub fn controls(app: &mut App, ui: &mut Ui) {
    let rect = ui.max_rect();
    widgets::card(ui, rect);
    card_caption(ui, rect, "Regler");

    let tabs = Rect::from_min_size(
        pos2(rect.right() - CARD_PADDING - 176.0, rect.top() + 8.0),
        vec2(176.0, 28.0),
    );
    let mut tab = usize::from(app.config.expert);
    if widgets::segmented(ui, tabs, &mut tab, &["Einfach", "Experte"]) {
        app.config.set_expert(tab == 1);
    }

    let body = Rect::from_min_max(
        pos2(
            rect.left() + CARD_PADDING,
            rect.top() + CAPTION_HEIGHT + 4.0,
        ),
        pos2(rect.right() - CARD_PADDING, rect.bottom() - 12.0),
    );
    if app.config.expert {
        place(ui, body, |ui| expert(app, ui));
    } else {
        simple(app, ui, body);
    }
}

fn percent(value: f32) -> String {
    format!("{:.0} %", value * 100.0)
}

fn tone_amount(value: f32) -> String {
    widgets::signed(value * 100.0, 0)
}

fn simple(app: &mut App, ui: &mut Ui, body: Rect) {
    let defaults = Macros::default();
    // A control whose stages are all switched off has nothing to act on.
    let stages = app.config.stages;
    let cleaning = stages.denoise || stages.gate;
    let m = &mut app.config.macros;
    let groups: [(&str, [(&mut f32, Knob<'_>); 3]); 2] = [
        (
            "Aufräumen",
            [
                (
                    &mut m.denoise,
                    Knob {
                        label: "Rauschen",
                        hint: "Hintergrund leiser",
                        range: 0.0..=1.0,
                        default: defaults.denoise,
                        bipolar: false,
                        format: percent,
                        enabled: cleaning,
                    },
                ),
                (
                    &mut m.deess,
                    Knob {
                        label: "Zischlaute",
                        hint: "scharfe S-Laute zähmen",
                        range: 0.0..=1.0,
                        default: defaults.deess,
                        bipolar: false,
                        format: percent,
                        enabled: stages.deesser,
                    },
                ),
                (
                    &mut m.density,
                    Knob {
                        label: "Dichte",
                        hint: "gleichmäßiger Pegel",
                        range: 0.0..=1.0,
                        default: defaults.density,
                        bipolar: false,
                        format: percent,
                        enabled: stages.compressor,
                    },
                ),
            ],
        ),
        (
            "Klangfarbe",
            [
                (
                    &mut m.warmth,
                    Knob {
                        label: "Wärme",
                        hint: "Fülle in den Tiefen",
                        range: -1.0..=1.0,
                        default: defaults.warmth,
                        bipolar: true,
                        format: tone_amount,
                        enabled: stages.eq,
                    },
                ),
                (
                    &mut m.presence,
                    Knob {
                        label: "Präsenz",
                        hint: "Verständlichkeit",
                        range: -1.0..=1.0,
                        default: defaults.presence,
                        bipolar: true,
                        format: tone_amount,
                        enabled: stages.eq,
                    },
                ),
                (
                    &mut m.air,
                    Knob {
                        label: "Luft",
                        hint: "Offenheit in den Höhen",
                        range: -1.0..=1.0,
                        default: defaults.air,
                        bipolar: true,
                        format: tone_amount,
                        enabled: stages.eq,
                    },
                ),
            ],
        ),
    ];

    let group_width = (body.width() - GAP) / 2.0;
    for (index, (name, knobs)) in groups.into_iter().enumerate() {
        let group = Rect::from_min_size(
            pos2(body.left() + (group_width + GAP) * index as f32, body.top()),
            vec2(group_width, body.height()),
        );
        ui.painter().rect_filled(group, 10.0, theme::WELL);
        widgets::caption(
            ui,
            group.left_top() + vec2(14.0, 12.0),
            Align2::LEFT_TOP,
            name,
        );
        let cell_width = group.width() / knobs.len() as f32;
        for (position, (value, knob)) in knobs.into_iter().enumerate() {
            // Below the caption of the group.
            let rect = Rect::from_min_size(
                pos2(
                    group.left() + cell_width * (position as f32 + 0.5)
                        - widgets::KNOB_SIZE.x / 2.0,
                    group.top() + 32.0,
                ),
                widgets::KNOB_SIZE,
            );
            let response = widgets::knob(ui, rect, value, &knob);
            if !knob.enabled {
                response.on_hover_text(
                    "Ausgeschaltet. Ein Klick auf die Stufe in der Kette \
                     darüber schaltet sie wieder ein.",
                );
            }
        }
    }
}

/// One line of an expert panel.
enum Row<'a> {
    Parameter(&'a mut f32, Slider<'a>),
    /// A small heading within a panel.
    Heading(&'a str),
}

const HEADING_HEIGHT: f32 = 24.0;

/// A plain parameter on a linear scale.
fn parameter<'a>(
    label: &'a str,
    value: &'a mut f32,
    range: RangeInclusive<f32>,
    default: f32,
    unit: &'a str,
    decimals: usize,
) -> Row<'a> {
    Row::Parameter(
        value,
        Slider {
            group: "",
            label,
            range,
            default,
            unit,
            decimals,
            logarithmic: false,
            from_zero: false,
            enabled: true,
        },
    )
}

impl Row<'_> {
    /// Frequencies and times: logarithmic scale.
    fn logarithmic(mut self) -> Self {
        if let Row::Parameter(_, slider) = &mut self {
            slider.logarithmic = true;
        }
        self
    }

    /// Gains that go both ways: shown with a sign, filled from zero.
    fn signed(mut self) -> Self {
        if let Row::Parameter(_, slider) = &mut self {
            slider.from_zero = true;
        }
        self
    }

    fn height(&self) -> f32 {
        match self {
            Row::Parameter(..) => widgets::SLIDER_HEIGHT,
            Row::Heading(_) => HEADING_HEIGHT,
        }
    }
}

struct Section<'a> {
    title: &'a str,
    /// The switch of the stage, if it can be switched off.
    enabled: Option<&'a mut bool>,
    rows: Vec<Row<'a>>,
}

const STAGE_HEADER: f32 = 40.0;
const STAGE_PADDING: f32 = 14.0;

impl Section<'_> {
    fn height(&self) -> f32 {
        STAGE_HEADER + self.rows.iter().map(Row::height).sum::<f32>() + 10.0
    }

    fn draw(self, ui: &mut Ui, rect: Rect) {
        ui.painter().rect_filled(rect, 10.0, theme::WELL);
        let mut on = true;
        if let Some(enabled) = self.enabled {
            let switch = Rect::from_min_size(
                pos2(
                    rect.right() - STAGE_PADDING - widgets::SWITCH_SIZE.x,
                    rect.top() + 11.0,
                ),
                widgets::SWITCH_SIZE,
            );
            widgets::switch(ui, switch, enabled, self.title);
            on = *enabled;
        }
        ui.painter().text(
            rect.left_top() + vec2(STAGE_PADDING, 20.0),
            Align2::LEFT_CENTER,
            self.title,
            theme::medium(13.5),
            if on { theme::TEXT } else { theme::TEXT_MUTED },
        );

        let mut y = rect.top() + STAGE_HEADER;
        let mut group = self.title.to_owned();
        for row in self.rows {
            let height = row.height();
            let line = Rect::from_min_max(
                pos2(rect.left() + STAGE_PADDING, y),
                pos2(rect.right() - STAGE_PADDING, y + height),
            );
            match row {
                Row::Parameter(value, mut slider) => {
                    slider.enabled = on;
                    slider.group = &group;
                    widgets::slider(ui, line, value, &slider);
                }
                Row::Heading(text) => {
                    group = format!("{} {text}", self.title);
                    widgets::caption(
                        ui,
                        line.left_bottom() + vec2(0.0, -5.0),
                        Align2::LEFT_BOTTOM,
                        text,
                    );
                }
            }
            y += height;
        }
    }
}

fn expert(app: &mut App, ui: &mut Ui) {
    // Double-clicking a control returns it to what the simple view would
    // set by default.
    let d = Macros::default().to_settings(&app.config.calibration);
    let s = &mut app.config.settings;
    let columns: [Vec<Section<'_>>; 3] = [
        vec![
            Section {
                title: "Pegel",
                enabled: None,
                rows: vec![
                    parameter(
                        "Vorverstärkung",
                        &mut s.input_gain_db,
                        -20.0..=30.0,
                        d.input_gain_db,
                        "dB",
                        1,
                    )
                    .signed(),
                    parameter(
                        "Ausgang",
                        &mut s.output_gain_db,
                        -12.0..=18.0,
                        d.output_gain_db,
                        "dB",
                        1,
                    )
                    .signed(),
                ],
            },
            Section {
                title: "Hochpass",
                enabled: Some(&mut s.highpass.enabled),
                rows: vec![
                    parameter(
                        "Frequenz",
                        &mut s.highpass.freq_hz,
                        40.0..=200.0,
                        d.highpass.freq_hz,
                        "Hz",
                        0,
                    )
                    .logarithmic(),
                ],
            },
            Section {
                title: "Rauschfilter",
                enabled: Some(&mut s.denoise.enabled),
                rows: vec![parameter(
                    "Reduktion",
                    &mut s.denoise.reduction_db,
                    0.0..=40.0,
                    d.denoise.reduction_db,
                    "dB",
                    0,
                )],
            },
            Section {
                title: "Gate",
                enabled: Some(&mut s.gate.enabled),
                rows: vec![
                    parameter(
                        "Schwelle",
                        &mut s.gate.threshold_db,
                        -80.0..=-20.0,
                        d.gate.threshold_db,
                        "dB",
                        0,
                    ),
                    parameter(
                        "Absenkung",
                        &mut s.gate.range_db,
                        0.0..=40.0,
                        d.gate.range_db,
                        "dB",
                        0,
                    ),
                    parameter(
                        "Verhältnis",
                        &mut s.gate.ratio,
                        1.0..=8.0,
                        d.gate.ratio,
                        ": 1",
                        1,
                    ),
                    parameter(
                        "Ansprechen",
                        &mut s.gate.attack_ms,
                        0.5..=50.0,
                        d.gate.attack_ms,
                        "ms",
                        1,
                    )
                    .logarithmic(),
                    parameter(
                        "Halten",
                        &mut s.gate.hold_ms,
                        0.0..=500.0,
                        d.gate.hold_ms,
                        "ms",
                        0,
                    ),
                    parameter(
                        "Abklingen",
                        &mut s.gate.release_ms,
                        20.0..=1_000.0,
                        d.gate.release_ms,
                        "ms",
                        0,
                    )
                    .logarithmic(),
                ],
            },
        ],
        vec![
            Section {
                title: "Kompressor",
                enabled: Some(&mut s.compressor.enabled),
                rows: vec![
                    parameter(
                        "Schwelle",
                        &mut s.compressor.threshold_db,
                        -50.0..=0.0,
                        d.compressor.threshold_db,
                        "dB",
                        0,
                    ),
                    parameter(
                        "Verhältnis",
                        &mut s.compressor.ratio,
                        1.0..=10.0,
                        d.compressor.ratio,
                        ": 1",
                        1,
                    ),
                    parameter(
                        "Knie",
                        &mut s.compressor.knee_db,
                        0.0..=18.0,
                        d.compressor.knee_db,
                        "dB",
                        0,
                    ),
                    parameter(
                        "Ansprechen",
                        &mut s.compressor.attack_ms,
                        0.5..=50.0,
                        d.compressor.attack_ms,
                        "ms",
                        1,
                    )
                    .logarithmic(),
                    parameter(
                        "Abklingen",
                        &mut s.compressor.release_ms,
                        20.0..=500.0,
                        d.compressor.release_ms,
                        "ms",
                        0,
                    )
                    .logarithmic(),
                    parameter(
                        "Aufholen",
                        &mut s.compressor.makeup_db,
                        0.0..=24.0,
                        d.compressor.makeup_db,
                        "dB",
                        1,
                    ),
                ],
            },
            Section {
                title: "De-Esser",
                enabled: Some(&mut s.deesser.enabled),
                rows: vec![
                    parameter(
                        "Trennfrequenz",
                        &mut s.deesser.split_hz,
                        3_000.0..=9_000.0,
                        d.deesser.split_hz,
                        "Hz",
                        0,
                    )
                    .logarithmic(),
                    parameter(
                        "Erkennung",
                        &mut s.deesser.threshold_db,
                        -20.0..=0.0,
                        d.deesser.threshold_db,
                        "dB",
                        0,
                    ),
                    parameter(
                        "Zielpegel",
                        &mut s.deesser.level_db,
                        -30.0..=0.0,
                        d.deesser.level_db,
                        "dB",
                        0,
                    ),
                    parameter(
                        "Absenkung",
                        &mut s.deesser.range_db,
                        0.0..=18.0,
                        d.deesser.range_db,
                        "dB",
                        1,
                    ),
                ],
            },
            Section {
                title: "Limiter",
                enabled: Some(&mut s.limiter.enabled),
                rows: vec![
                    parameter(
                        "Decke",
                        &mut s.limiter.ceiling_db,
                        -12.0..=0.0,
                        d.limiter.ceiling_db,
                        "dB",
                        1,
                    ),
                    parameter(
                        "Abklingen",
                        &mut s.limiter.release_ms,
                        20.0..=300.0,
                        d.limiter.release_ms,
                        "ms",
                        0,
                    )
                    .logarithmic(),
                ],
            },
        ],
        vec![Section {
            title: "Klang",
            enabled: Some(&mut s.eq.enabled),
            rows: vec![
                Row::Heading("Wärme"),
                parameter(
                    "Frequenz",
                    &mut s.eq.warmth.freq_hz,
                    80.0..=400.0,
                    d.eq.warmth.freq_hz,
                    "Hz",
                    0,
                )
                .logarithmic(),
                parameter(
                    "Pegel",
                    &mut s.eq.warmth.gain_db,
                    -12.0..=12.0,
                    d.eq.warmth.gain_db,
                    "dB",
                    1,
                )
                .signed(),
                Row::Heading("Mulm"),
                parameter(
                    "Frequenz",
                    &mut s.eq.mud.freq_hz,
                    150.0..=600.0,
                    d.eq.mud.freq_hz,
                    "Hz",
                    0,
                )
                .logarithmic(),
                parameter(
                    "Pegel",
                    &mut s.eq.mud.gain_db,
                    -12.0..=12.0,
                    d.eq.mud.gain_db,
                    "dB",
                    1,
                )
                .signed(),
                parameter("Güte", &mut s.eq.mud.q, 0.3..=4.0, d.eq.mud.q, "", 1).logarithmic(),
                Row::Heading("Präsenz"),
                parameter(
                    "Frequenz",
                    &mut s.eq.presence.freq_hz,
                    1_500.0..=6_000.0,
                    d.eq.presence.freq_hz,
                    "Hz",
                    0,
                )
                .logarithmic(),
                parameter(
                    "Pegel",
                    &mut s.eq.presence.gain_db,
                    -12.0..=12.0,
                    d.eq.presence.gain_db,
                    "dB",
                    1,
                )
                .signed(),
                parameter(
                    "Güte",
                    &mut s.eq.presence.q,
                    0.3..=4.0,
                    d.eq.presence.q,
                    "",
                    1,
                )
                .logarithmic(),
                Row::Heading("Luft"),
                parameter(
                    "Frequenz",
                    &mut s.eq.air.freq_hz,
                    5_000.0..=14_000.0,
                    d.eq.air.freq_hz,
                    "Hz",
                    0,
                )
                .logarithmic(),
                parameter(
                    "Pegel",
                    &mut s.eq.air.gain_db,
                    -12.0..=12.0,
                    d.eq.air.gain_db,
                    "dB",
                    1,
                )
                .signed(),
            ],
        }],
    ];

    let gap = 10.0;
    let total = columns
        .iter()
        .map(|stages| {
            stages.iter().map(Section::height).sum::<f32>() + gap * (stages.len() - 1) as f32
        })
        .fold(0.0_f32, f32::max);

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .show(ui, |ui| {
            // Leave room for the scroll bar.
            let width = ui.available_width() - 12.0;
            let (area, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
            let column_width = (width - gap * 2.0) / 3.0;
            for (index, stages) in columns.into_iter().enumerate() {
                let left = area.left() + (column_width + gap) * index as f32;
                let mut top = area.top();
                for stage in stages {
                    let height = stage.height();
                    let rect = Rect::from_min_size(pos2(left, top), vec2(column_width, height));
                    stage.draw(ui, rect);
                    top += height + gap;
                }
            }
        });
}

// --- Calibration ----------------------------------------------------------

/// What the user decided in the dialog this frame.
enum Decision {
    None,
    Close,
    Start,
    Apply(Report),
}

pub fn calibration(app: &mut App, ctx: &egui::Context) {
    let input = app.meters.input;
    let Some(wizard) = &app.wizard else {
        return;
    };
    let phase = wizard.phase().clone();
    let progress = wizard.progress();
    let mut decision = Decision::None;

    let frame = egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(16.0)
        .inner_margin(26.0);
    let modal = egui::Modal::new(egui::Id::unique("calibration"))
        .frame(frame)
        .backdrop_color(theme::fade(Color32::BLACK, 0.62))
        .show(ctx, |ui| {
            ui.set_width(440.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            let title = |ui: &mut Ui, text: &str| {
                ui.label(
                    RichText::new(text)
                        .font(theme::semibold(19.0))
                        .color(theme::TEXT),
                );
            };
            let body = |ui: &mut Ui, text: &str| {
                ui.label(
                    RichText::new(text)
                        .font(theme::regular(13.5))
                        .color(theme::TEXT_DIM),
                );
            };

            match &phase {
                Phase::Intro => {
                    title(ui, "Einmessen");
                    body(
                        ui,
                        &format!(
                            "{NAME} hört erst {SILENCE_S:.0} Sekunden in den stillen Raum \
                             und danach {SPEECH_S:.0} Sekunden auf deine Stimme. Daraus \
                             ergeben sich Vorverstärkung und Gate-Schwelle – die Grundlage, \
                             auf der alle Regler arbeiten."
                        ),
                    );
                    body(
                        ui,
                        "Tipp: Dreh vorher den Gain-Regler am Interface so weit auf, dass \
                         die Eingangsanzeige beim Sprechen im grünen Bereich bleibt.",
                    );
                    ui.add_space(8.0);
                    decision = buttons(
                        ui,
                        vec![
                            ("Abbrechen", Decision::Close),
                            ("Messung starten", Decision::Start),
                        ],
                    );
                }
                Phase::Silence | Phase::Speech => {
                    if phase == Phase::Silence {
                        title(ui, "Bitte kurz still sein …");
                        body(ui, "Gemessen wird das Grundrauschen im Raum.");
                    } else {
                        title(ui, "Jetzt sprechen");
                        body(
                            ui,
                            "Sprich ganz normal weiter, bis der Balken voll ist – in der \
                             Lautstärke und dem Abstand, die du auch im Voice-Chat hast.",
                        );
                    }
                    ui.add_space(6.0);
                    let (bar, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                    widgets::activity_bar(ui, bar, progress, theme::ACCENT);
                    ui.add_space(2.0);
                    live_level(ui, &input);
                    ui.add_space(8.0);
                    decision = buttons(ui, vec![("Abbrechen", Decision::Close)]);
                }
                Phase::Finished(Ok(report)) => {
                    title(ui, "Fertig gemessen");
                    result_row(ui, "Stimme", &level_value(report.speech_level_db));
                    result_row(ui, "Raumrauschen", &level_value(report.noise_floor_db));
                    result_row(
                        ui,
                        "Vorverstärkung",
                        &format!(
                            "{} dB",
                            widgets::signed(report.calibration.input_gain_db, 1)
                        ),
                    );
                    for (applies, color, text) in [
                        (
                            report.hints.clipping,
                            theme::BAD,
                            "Das Signal übersteuert. Dreh den Gain-Regler am Interface \
                             etwas zurück und miss noch einmal.",
                        ),
                        (
                            report.hints.too_quiet,
                            theme::WARN,
                            "Die Stimme kommt sehr leise an. Dreh den Gain-Regler am \
                             Interface weiter auf oder geh näher ans Mikrofon – das \
                             klingt sauberer als Verstärkung in der Software.",
                        ),
                        (
                            report.hints.noisy,
                            theme::WARN,
                            "Zwischen Stimme und Raumrauschen liegt wenig Abstand. Näher \
                             ans Mikrofon zu gehen hilft mehr als jeder Filter.",
                        ),
                    ] {
                        if applies {
                            hint(ui, color, text);
                        }
                    }
                    ui.add_space(8.0);
                    decision = buttons(
                        ui,
                        vec![
                            ("Verwerfen", Decision::Close),
                            ("Wiederholen", Decision::Start),
                            ("Übernehmen", Decision::Apply(*report)),
                        ],
                    );
                }
                Phase::Finished(Err(error)) => {
                    title(ui, "Das hat nicht geklappt");
                    body(
                        ui,
                        match error {
                            CalibrationError::NoSpeech => {
                                "Im zweiten Teil war keine Stimme zu erkennen. Ist oben \
                                 das richtige Mikrofon gewählt, und ist der Gain-Regler am \
                                 Interface aufgedreht?"
                            }
                            CalibrationError::TooShort => {
                                "Die Aufnahme war zu kurz. Bitte noch einmal versuchen."
                            }
                        },
                    );
                    ui.add_space(8.0);
                    decision = buttons(
                        ui,
                        vec![
                            ("Schließen", Decision::Close),
                            ("Wiederholen", Decision::Start),
                        ],
                    );
                }
            }
        });

    if modal.should_close() && matches!(decision, Decision::None) {
        decision = Decision::Close;
    }
    match decision {
        Decision::None => {}
        Decision::Close => app.close_calibration(),
        Decision::Start => app.start_calibration(),
        Decision::Apply(report) => {
            app.config.apply_calibration(report.calibration);
            app.close_calibration();
        }
    }
}

fn level_value(db: f32) -> String {
    format!("{} dBFS", widgets::number(db, 0))
}

/// The buttons at the bottom of the dialog, right-aligned in the given
/// order; the last one is the action the step is about. Returns what the
/// clicked button stands for.
fn buttons(ui: &mut Ui, actions: Vec<(&str, Decision)>) -> Decision {
    let mut decision = Decision::None;
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 34.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let primary = actions.len().saturating_sub(1);
            for (index, (text, action)) in actions.into_iter().enumerate().rev() {
                let kind = if index == primary && index > 0 {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                };
                let size = vec2(widgets::button_width(ui, text) + 8.0, 34.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                if widgets::button(ui, rect, text, kind).clicked() {
                    decision = action;
                }
            }
        },
    );
    decision
}

/// A horizontal level display, so the user sees that the microphone hears
/// them while measuring.
fn live_level(ui: &mut Ui, level: &Level) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let label = ui.painter().text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        "Mikrofon",
        theme::regular(11.5),
        theme::TEXT_MUTED,
    );
    let bar = Rect::from_min_max(
        pos2(label.right() + 10.0, rect.center().y - 2.0),
        pos2(rect.right(), rect.center().y + 2.0),
    );
    let amount = (level.peak - widgets::METER_FLOOR_DB) / -widgets::METER_FLOOR_DB;
    widgets::activity_bar(ui, bar, amount, level_bar_color(level.peak));
}

fn level_bar_color(db: f32) -> Color32 {
    if db > -3.0 {
        theme::BAD
    } else if db > -12.0 {
        theme::WARN
    } else {
        theme::GOOD
    }
}

fn result_row(ui: &mut Ui, name: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        name,
        theme::regular(13.5),
        theme::TEXT_DIM,
    );
    ui.painter().text(
        rect.right_center(),
        Align2::RIGHT_CENTER,
        value,
        theme::semibold(13.5),
        theme::TEXT,
    );
}

fn hint(ui: &mut Ui, color: Color32, text: &str) {
    egui::Frame::new()
        .fill(theme::fade(color, 0.10))
        .corner_radius(9.0)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(text)
                    .font(theme::regular(12.5))
                    .color(theme::TEXT),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reductions_stay_short() {
        assert_eq!(reduction_text(0.0), "0 dB");
        assert_eq!(reduction_text(4.56), format!("{MINUS}4,6 dB"));
        assert_eq!(reduction_text(9.96), format!("{MINUS}10 dB"));
        assert_eq!(reduction_text(18.2), format!("{MINUS}18 dB"));
    }

    #[test]
    fn simple_controls_show_their_amount() {
        assert_eq!(percent(0.5), "50 %");
        assert_eq!(tone_amount(0.25), "+25");
        assert_eq!(tone_amount(-1.0), format!("{MINUS}100"));
        assert_eq!(tone_amount(0.0), "0");
        assert_eq!(reduction_text(0.0), "0 dB");
        assert_eq!(reduction_text(3.26), format!("{MINUS}3,3 dB"));
    }

    #[test]
    fn levels_close_to_clipping_stand_out() {
        for (db, number, bar) in [
            (-2.9, theme::BAD, theme::BAD),
            (-3.1, theme::WARN, theme::WARN),
            (-11.9, theme::WARN, theme::WARN),
            (-12.1, theme::TEXT, theme::GOOD),
        ] {
            assert_eq!(level_color(db), number, "{db}");
            assert_eq!(level_bar_color(db), bar, "{db}");
        }
    }
}
