//! The contents of the cards and of the calibration dialog.

use std::ops::RangeInclusive;

use deinklang_dsp::calibration::{Error as CalibrationError, Report};
use deinklang_dsp::eq::response_db;
use deinklang_dsp::leveller::{MAX_BASS_DB, MAX_GAIN_DB};
use deinklang_dsp::settings::levelling_limit_db;
use deinklang_dsp::{Macros, Settings, Stage};
use deinklang_engine::identity::NAME;
use deinklang_service::proto::Delivery;
use deinklang_text::{Amount, Message, Texts, Unit};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Pos2, Rect, Response, RichText, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, WidgetInfo, accesskit::Live, pos2, vec2,
};

use crate::app::{App, GAP, Level, place};
use crate::spectrum::{self, MAX_HZ, MIN_HZ, SPECTRUM_FLOOR_DB};
use crate::theme;
use crate::widgets::{self, ButtonKind, Knob, Slider};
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
    let texts = app.texts;
    card_caption(ui, rect, &texts.say(Message::Levels));

    let button = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.bottom() - 12.0 - 34.0),
        pos2(rect.right() - 12.0, rect.bottom() - 12.0),
    );
    let (text, kind) = if app.bypass {
        (Message::OriginalOn, ButtonKind::Engaged)
    } else {
        (Message::HearOriginal, ButtonKind::Secondary)
    };
    let pressed = crate::app::place(ui, button, |ui| {
        app.withhold(ui);
        if app.without_microphone() {
            ui.disable();
        }
        widgets::button(ui, button, &texts.say(text), kind)
            .on_hover_text(texts.say(Message::OriginalHint))
            .clicked()
    });
    if pressed {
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
            Message::MeterIn,
        ),
        (
            Rect::from_min_max(pos2(area.right() - bar_width, area.top()), area.max),
            app.meters.output,
            Message::MeterOut,
        ),
    ];
    for (bar, level, name) in bars {
        widgets::level_meter(ui, bar, level.rms, level.peak, level.hold);
        ui.painter().text(
            pos2(bar.center().x, bar.bottom() + 10.0),
            Align2::CENTER_TOP,
            texts.say(name),
            theme::medium(11.0),
            theme::TEXT_MUTED,
        );
        ui.painter().text(
            pos2(bar.center().x, bar.bottom() + 27.0),
            Align2::CENTER_TOP,
            level_text(texts, &level),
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
            texts.amount(Amount::new(db, 0, Unit::None)),
            theme::regular(10.5),
            theme::TEXT_MUTED,
        );
    }
}

/// The highest recent peak as a number, or a dash while there is none.
fn level_text(texts: Texts, level: &Level) -> String {
    if level.hold <= widgets::METER_FLOOR_DB {
        "–".to_owned()
    } else {
        texts.amount(Amount::new(level.hold, 0, Unit::None))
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
const SPECTRUM_RANGE_DB: (f32, f32) = (SPECTRUM_FLOOR_DB, -10.0);

pub fn tone(app: &App, ui: &mut Ui, settings: &Settings) {
    let rect = ui.max_rect();
    widgets::card(ui, rect);
    let texts = app.texts;
    card_caption(ui, rect, &texts.say(Message::Tone));

    // Legend, right-aligned in the caption row.
    let mut x = rect.right() - CARD_PADDING;
    for (color, text) in [
        (theme::GOOD, Message::LegendOutput),
        (theme::ACCENT, Message::LegendCurve),
    ] {
        let label = ui.painter().text(
            pos2(x, rect.top() + 20.0),
            Align2::RIGHT_CENTER,
            texts.say(text),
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
    for hz in [100.0, 1_000.0, 10_000.0] {
        painter.text(
            pos2(x_of(hz) + 6.0, plot.bottom() - 6.0),
            Align2::LEFT_BOTTOM,
            texts.amount(Amount::frequency(hz)),
            theme::regular(10.5),
            theme::TEXT_MUTED,
        );
    }
    // In a low window the numbers would run into each other, and the lines
    // through them: then there is only every other line, and it begins
    // behind its number instead of below it.
    let low = y_of(0.0) - y_of(6.0) < 14.0;
    let step = if low { 12.0 } else { 6.0 };
    for db in [-12.0_f32, -6.0, 0.0, 6.0, 12.0] {
        if db % step != 0.0 {
            continue;
        }
        let stroke = if db == 0.0 {
            Stroke::new(1.0, theme::BORDER)
        } else {
            grid
        };
        let y = y_of(db);
        let (place, anchor) = if low {
            (pos2(plot.left() + 8.0, y), Align2::LEFT_CENTER)
        } else {
            (pos2(plot.left() + 8.0, y - 3.0), Align2::LEFT_BOTTOM)
        };
        let number = painter.text(
            place,
            anchor,
            texts.amount(Amount::decibels(db, 0).signed()),
            theme::regular(10.5),
            theme::TEXT_MUTED,
        );
        let begins = if low {
            number.right() + 6.0
        } else {
            plot.left()
        };
        painter.line_segment([pos2(begins, y), pos2(plot.right(), y)], stroke);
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
        response_db(&settings.highpass, &settings.eq, app.rate as f32, hz)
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
            (Message::Warmth, eq.warmth),
            (Message::Presence, eq.presence),
            (Message::Air, eq.air),
        ];
        if app.config.expert {
            bands.push((Message::Mud, eq.mud));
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
                texts.say(name),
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
    name: Message<'static>,
    /// What the stage is for, in a sentence or two.
    purpose: Message<'static>,
    value: String,
    /// The longest of what else can stand in the place of `value`: the
    /// stage keeps room for it.
    longest: Vec<String>,
    /// How hard the stage works right now (0..1) and in which colour.
    activity: Option<(f32, Color32)>,
}

/// How far the expert view lets the low cut and the noise filter be set.
/// The signal path shows both values and keeps room for the longest.
const LOW_CUT_HZ: RangeInclusive<f32> = 40.0..=200.0;
const REDUCTION_DB: RangeInclusive<f32> = 0.0..=40.0;

/// The longest readings of a stage that measures, in dB: with a decimal,
/// and without one.
const LONGEST_READINGS_DB: [f32; 2] = [9.9, 99.0];

/// By how much a stage changes the level right now, for the narrow space
/// of a chip: one decimal while it is small, whole decibels from ten on.
fn change_text(texts: Texts, db: f32) -> String {
    let size = db.abs();
    texts.amount(if size < 0.05 {
        Amount::decibels(0.0, 0)
    } else if size < 9.95 {
        Amount::decibels(db, 1).signed()
    } else {
        Amount::decibels(db, 0).signed()
    })
}

/// A gain reduction as a chip shows it.
fn reduction_text(texts: Texts, db: f32) -> String {
    change_text(texts, -db)
}

/// What the leveller adds, as short as a reduction and with its sign.
fn gain_text(texts: Texts, db: f32) -> String {
    change_text(texts, db)
}

/// `text` with `digit` in the place of every digit.
fn with_digits(text: &str, digit: char) -> String {
    text.chars()
        .map(|character| {
            if character.is_ascii_digit() {
                digit
            } else {
                character
            }
        })
        .collect()
}

/// Room between the edge of a chip and what stands on it, left and right.
const CHIP_PADDING: f32 = 10.0;
const LAMP_RADIUS: f32 = 3.0;
/// What a chip needs besides the width of its name: the lamp behind it,
/// and room between the two.
const CHIP_NAME_ROOM: f32 = 2.0 * CHIP_PADDING + 2.0 * LAMP_RADIUS + 6.0;
/// What a chip needs besides the widths of its value and its delay: the
/// least room that keeps two texts on a line apart.
const CHIP_VALUE_ROOM: f32 = 2.0 * CHIP_PADDING + 6.0;
/// Room between two chips, for the arrow from one to the next.
const CHIP_ARROW: f32 = 10.0;

/// Delay a stage adds while it runs, in milliseconds.
fn stage_delay_ms(stage: Stage, rate: u32) -> f32 {
    let rate = rate as f32;
    stage.latency_samples(rate) as f32 * 1000.0 / rate
}

/// The stages in signal order. Each one shows what it does and what it
/// costs in delay, and a click switches it on or off.
pub fn chain(app: &mut App, ui: &mut Ui, s: &Settings) {
    let rect = ui.max_rect();
    widgets::card(ui, rect);
    let texts = app.texts;
    let m = &app.meters;
    let reductions = LONGEST_READINGS_DB.map(|db| reduction_text(texts, db));
    let chips = [
        Chip {
            stage: Stage::Highpass,
            name: Message::LowCut,
            purpose: Message::LowCutPurpose,
            value: texts.amount(Amount::new(s.highpass.freq_hz, 0, Unit::Hertz)),
            longest: vec![texts.amount(Amount::new(*LOW_CUT_HZ.end(), 0, Unit::Hertz))],
            activity: None,
        },
        Chip {
            stage: Stage::Denoise,
            name: Message::NoiseFilter,
            purpose: Message::NoiseFilterPurpose,
            // A limit, not what is being removed right now.
            value: texts.say(Message::UpTo {
                amount: Amount::decibels(s.denoise.reduction_db, 0),
            }),
            longest: vec![texts.say(Message::UpTo {
                amount: Amount::decibels(*REDUCTION_DB.end(), 0),
            })],
            activity: None,
        },
        Chip {
            stage: Stage::Leveller,
            name: Message::Leveller,
            purpose: Message::LevellerPurpose,
            value: gain_text(texts, m.leveller_db),
            longest: [LONGEST_READINGS_DB[0], MAX_GAIN_DB]
                .map(|db| gain_text(texts, db))
                .to_vec(),
            activity: Some((
                m.leveller_db / s.leveller.max_gain_db.max(1.0),
                theme::ACCENT,
            )),
        },
        Chip {
            stage: Stage::Gate,
            name: Message::Gate,
            purpose: Message::GatePurpose,
            value: reduction_text(texts, m.gate_db),
            longest: reductions.to_vec(),
            activity: Some((m.gate_db / s.gate.range_db.max(1.0), theme::ACCENT)),
        },
        Chip {
            stage: Stage::Compressor,
            name: Message::Compressor,
            purpose: Message::CompressorPurpose,
            value: reduction_text(texts, m.compressor_db),
            longest: reductions.to_vec(),
            activity: Some((m.compressor_db / 12.0, theme::ACCENT)),
        },
        Chip {
            stage: Stage::Eq,
            name: Message::Tone,
            purpose: Message::EqualiserPurpose,
            value: texts.say(Message::Equaliser),
            longest: Vec::new(),
            activity: None,
        },
        Chip {
            stage: Stage::DeEsser,
            name: Message::DeEsser,
            purpose: Message::DeEsserPurpose,
            value: reduction_text(texts, m.deesser_db),
            longest: reductions.to_vec(),
            activity: Some((m.deesser_db / s.deesser.range_db.max(1.0), theme::ACCENT)),
        },
        Chip {
            stage: Stage::Limiter,
            name: Message::Limiter,
            purpose: Message::LimiterPurpose,
            value: reduction_text(texts, m.limiter_db),
            longest: reductions.to_vec(),
            activity: Some((m.limiter_db / 6.0, theme::BAD)),
        },
    ];

    let inner = rect.shrink(9.0);
    let name_font = theme::medium(12.5);
    let value_font = theme::regular(11.5);
    // Eight stages of the same width would be too narrow for the longest
    // texts in the smallest window. Each gets what its texts need, and
    // they share what is left over.
    let text_width = |text: &str, font: &egui::FontId| {
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_owned(), font.clone(), theme::TEXT);
        galley.size().x
    };
    // What a text needs must not depend on the number in it, or the whole
    // row would move while someone speaks or turns a control. So a text
    // is given the room it takes with the widest digit in the place of
    // each of its digits (those of the typeface are not all of one
    // width), and a stage the room of the longest text it can show.
    let mut widest_digit = ('0', 0.0);
    for digit in '0'..='9' {
        let width = text_width(digit.encode_utf8(&mut [0; 4]), &value_font);
        if width > widest_digit.1 {
            widest_digit = (digit, width);
        }
    }
    let room = |text: &str| text_width(&with_digits(text, widest_digit.0), &value_font);
    let off = texts.say(Message::Off);
    let needs = chips.each_ref().map(|chip| {
        let value = chip
            .longest
            .iter()
            .chain([&chip.value, &off])
            .map(|text| room(text))
            .fold(0.0, f32::max);
        // A stage's delay is always the same.
        let delay = texts.amount(Amount::delay(stage_delay_ms(chip.stage, app.rate)));
        let delay = text_width(&delay, &value_font);
        let name = text_width(&texts.say(chip.name), &name_font) + CHIP_NAME_ROOM;
        name.max(value + delay + CHIP_VALUE_ROOM)
    });
    let arrows = CHIP_ARROW * (chips.len() - 1) as f32;
    let spare = inner.width() - arrows - needs.iter().sum::<f32>();
    let mut left = inner.left();
    let mut clicked = None;
    for (index, chip) in chips.iter().enumerate() {
        let width = needs[index] + spare / chips.len() as f32;
        let cell = Rect::from_min_size(pos2(left, inner.top()), vec2(width, inner.height()));
        left += width + CHIP_ARROW;
        let on = s.stage_enabled(chip.stage);
        let delay = Amount::delay(stage_delay_ms(chip.stage, app.rate));
        let delays = stage_delay_ms(chip.stage, app.rate) > 0.0;
        let name = texts.say(chip.name);

        let response = ui
            .allocate_rect(cell, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| {
            let switch = texts.say(Message::StageSwitch { name: &name });
            WidgetInfo::selected(Role::Switch, true, on, switch)
        });
        if response.clicked() {
            clicked = Some(chip.stage);
        }
        let hovered = response.hovered();
        // Three lines: what it is for, what it costs, what a click does.
        let lines = [
            chip.purpose,
            if delays {
                Message::StageDelays { delay }
            } else {
                Message::StageDoesNotDelay
            },
            if on {
                Message::ClickSwitchesOff
            } else {
                Message::ClickSwitchesOn
            },
        ];
        response.on_hover_text(lines.map(|line| texts.say(line)).join("\n"));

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
            cell.left_top() + vec2(CHIP_PADDING, 8.0),
            Align2::LEFT_TOP,
            name,
            name_font.clone(),
            name_color,
        );
        // A lamp that is lit while the stage runs.
        let lamp = pos2(cell.right() - CHIP_PADDING - LAMP_RADIUS, cell.top() + 16.0);
        if on {
            painter.circle_filled(lamp, LAMP_RADIUS, theme::ACCENT);
        } else {
            painter.circle_stroke(lamp, 2.6, Stroke::new(1.2, theme::TEXT_MUTED));
        }

        let second_row = cell.top() + 27.0;
        painter.text(
            pos2(cell.left() + CHIP_PADDING, second_row),
            Align2::LEFT_TOP,
            if on { chip.value.clone() } else { off.clone() },
            value_font.clone(),
            value_color,
        );
        if on {
            // What the stage costs. A stage that is off costs nothing.
            painter.text(
                pos2(cell.right() - CHIP_PADDING, second_row),
                Align2::RIGHT_TOP,
                texts.amount(delay),
                value_font.clone(),
                if delays {
                    theme::WARN
                } else {
                    theme::TEXT_MUTED
                },
            );
        }
        if let (Some((amount, color)), true) = (chip.activity, on) {
            let bar = Rect::from_min_max(
                pos2(cell.left() + CHIP_PADDING, cell.bottom() - 9.0),
                pos2(cell.right() - CHIP_PADDING, cell.bottom() - 6.0),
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
                pos2(cell.right() + CHIP_ARROW / 2.0, cell.center().y - 1.0),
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
    let texts = app.texts;
    card_caption(ui, rect, &texts.say(Message::Controls));

    let tabs = Rect::from_min_size(
        pos2(rect.right() - CARD_PADDING - 176.0, rect.top() + 8.0),
        vec2(176.0, 28.0),
    );
    let mut tab = usize::from(app.config.expert);
    let views = [texts.say(Message::Simple), texts.say(Message::Expert)];
    if widgets::segmented(ui, tabs, &mut tab, &views.each_ref().map(String::as_str)) {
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

/// How far a control that goes from nothing to all is turned.
fn share_reading(texts: Texts, value: f32) -> String {
    texts.amount(Amount::percent(value))
}

/// How far a control that goes both ways is turned: hundredths of its
/// range, with a sign.
fn tone_reading(texts: Texts, value: f32) -> String {
    texts.amount(Amount::new(value * 100.0, 0, Unit::None).signed())
}

/// What the control for levelling stands for: the most the leveller turns
/// up, or that it is off. The limit takes two lines, the number and the
/// unit: in one it would reach under the pointer of the control.
fn levelling_reading(texts: Texts, value: f32) -> String {
    match levelling_limit_db(value) {
        Some(limit_db) => texts
            .amount(Amount::decibels(limit_db, 0).signed())
            .replace('\u{a0}', "\n"),
        None => texts.say(Message::Off),
    }
}

/// The names of the controls of the simple view, in their order: four that
/// tidy the signal up, three that colour it.
const SIMPLE_CONTROLS: [Message<'static>; 7] = [
    Message::Noise,
    Message::Sibilants,
    Message::Density,
    Message::Levelling,
    Message::Warmth,
    Message::Presence,
    Message::Air,
];
/// How many of them stand in the first group.
const CLEANING_CONTROLS: usize = 4;

/// How many lines the longest of those names takes in this language.
fn simple_label_lines(texts: Texts) -> usize {
    SIMPLE_CONTROLS
        .map(|name| widgets::label_lines(&texts.say(name)))
        .into_iter()
        .fold(1, usize::max)
}

/// By how much the card of the simple view is higher than with names of
/// one line: a language with a name of two lines needs the room.
pub fn simple_extra_height(texts: Texts) -> f32 {
    widgets::more_lines(simple_label_lines(texts))
}

/// Room between the sides of a group and its outermost controls. The
/// lines below the controls are centred under them and may be wider than
/// a control; this keeps the longest at a side ("Offenheit in den Höhen")
/// off the edge of its group in the smallest window, and still leaves
/// the lines 10 pixels apart from each other there.
const GROUP_PADDING: f32 = 6.0;

fn simple(app: &mut App, ui: &mut Ui, body: Rect) {
    let defaults = Macros::default();
    // A control whose stages are all switched off has nothing to act on.
    let stages = app.config.stages;
    let cleaning = stages.denoise || stages.gate;
    let texts = app.texts;
    let label_lines = simple_label_lines(texts);
    let m = &mut app.config.macros;
    // What each control turns, the line below its name, where it stands
    // as it comes, and whether a stage it acts on is switched on.
    let controls: [(&mut f32, Message<'_>, f32, bool); 7] = [
        (
            &mut m.denoise,
            Message::NoiseHint,
            defaults.denoise,
            cleaning,
        ),
        (
            &mut m.deess,
            Message::SibilantsHint,
            defaults.deess,
            stages.deesser,
        ),
        (
            &mut m.density,
            Message::DensityHint,
            defaults.density,
            stages.compressor,
        ),
        (
            &mut m.levelling_db,
            Message::LevellingHint,
            defaults.levelling_db,
            stages.leveller,
        ),
        (
            &mut m.warmth,
            Message::WarmthHint,
            defaults.warmth,
            stages.eq,
        ),
        (
            &mut m.presence,
            Message::PresenceHint,
            defaults.presence,
            stages.eq,
        ),
        (&mut m.air, Message::AirHint, defaults.air, stages.eq),
    ];

    // Seven controls of the same width in two groups, four and three.
    let cell_width = (body.width() - GAP - 4.0 * GROUP_PADDING) / controls.len() as f32;
    let mut left = body.left();
    for (index, (value, hint, default, enabled)) in controls.into_iter().enumerate() {
        let name = SIMPLE_CONTROLS[index];
        if index == 0 || index == CLEANING_CONTROLS {
            let (caption, count) = if index == 0 {
                (Message::CleanUp, CLEANING_CONTROLS)
            } else {
                left += GROUP_PADDING + GAP;
                (Message::Colour, SIMPLE_CONTROLS.len() - CLEANING_CONTROLS)
            };
            let group = Rect::from_min_size(
                pos2(left, body.top()),
                vec2(
                    cell_width * count as f32 + 2.0 * GROUP_PADDING,
                    body.height(),
                ),
            );
            ui.painter().rect_filled(group, 10.0, theme::WELL);
            widgets::caption(
                ui,
                group.left_top() + vec2(14.0, 12.0),
                Align2::LEFT_TOP,
                &texts.say(caption),
            );
            left += GROUP_PADDING;
        }
        // What the control turns, by its name.
        let (range, bipolar, reading): (_, _, fn(Texts, f32) -> String) = match name {
            Message::Levelling => (0.0..=MAX_GAIN_DB, false, levelling_reading),
            Message::Warmth | Message::Presence | Message::Air => (-1.0..=1.0, true, tone_reading),
            _ => (0.0..=1.0, false, share_reading),
        };
        let knob = Knob {
            label: texts.say(name),
            hint: texts.say(hint),
            range,
            default,
            bipolar,
            reading,
            enabled,
            label_lines,
        };
        // Below the caption of the group.
        let size = widgets::knob_size(label_lines);
        let rect = Rect::from_min_size(
            pos2(left + (cell_width - size.x) / 2.0, body.top() + 32.0),
            size,
        );
        left += cell_width;
        let response = widgets::knob(ui, rect, value, &knob, texts);
        if !knob.enabled {
            response.on_hover_text(texts.say(Message::ControlOff));
        }
    }
}

/// One line of an expert panel.
enum Row<'a> {
    Parameter(&'a mut f32, Parameter),
    /// A small heading within a panel.
    Heading(Message<'static>),
}

/// What a line with a parameter shows and how its control behaves.
struct Parameter {
    label: Message<'static>,
    range: RangeInclusive<f32>,
    default: f32,
    unit: Unit,
    decimals: usize,
    logarithmic: bool,
    from_zero: bool,
}

const HEADING_HEIGHT: f32 = 24.0;

/// A plain parameter on a linear scale.
fn parameter<'a>(
    label: Message<'static>,
    value: &'a mut f32,
    range: RangeInclusive<f32>,
    default: f32,
    unit: Unit,
    decimals: usize,
) -> Row<'a> {
    Row::Parameter(
        value,
        Parameter {
            label,
            range,
            default,
            unit,
            decimals,
            logarithmic: false,
            from_zero: false,
        },
    )
}

impl Row<'_> {
    /// Frequencies and times: logarithmic scale.
    fn logarithmic(mut self) -> Self {
        if let Row::Parameter(_, parameter) = &mut self {
            parameter.logarithmic = true;
        }
        self
    }

    /// Gains that go both ways: shown with a sign, filled from zero.
    fn signed(mut self) -> Self {
        if let Row::Parameter(_, parameter) = &mut self {
            parameter.from_zero = true;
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
    title: Message<'static>,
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

    fn draw(self, ui: &mut Ui, rect: Rect, texts: Texts) {
        ui.painter().rect_filled(rect, 10.0, theme::WELL);
        let title = texts.say(self.title);
        let mut on = true;
        if let Some(enabled) = self.enabled {
            let switch = Rect::from_min_size(
                pos2(
                    rect.right() - STAGE_PADDING - widgets::SWITCH_SIZE.x,
                    rect.top() + 11.0,
                ),
                widgets::SWITCH_SIZE,
            );
            widgets::switch(ui, switch, enabled, &title);
            on = *enabled;
        }
        ui.painter().text(
            rect.left_top() + vec2(STAGE_PADDING, 20.0),
            Align2::LEFT_CENTER,
            &title,
            theme::medium(13.5),
            if on { theme::TEXT } else { theme::TEXT_MUTED },
        );

        let mut y = rect.top() + STAGE_HEADER;
        let mut group = title.clone();
        for row in self.rows {
            let height = row.height();
            let line = Rect::from_min_max(
                pos2(rect.left() + STAGE_PADDING, y),
                pos2(rect.right() - STAGE_PADDING, y + height),
            );
            match row {
                Row::Parameter(value, parameter) => {
                    let slider = Slider {
                        group: &group,
                        label: &texts.say(parameter.label),
                        range: parameter.range,
                        default: parameter.default,
                        unit: parameter.unit,
                        decimals: parameter.decimals,
                        logarithmic: parameter.logarithmic,
                        from_zero: parameter.from_zero,
                        enabled: on,
                    };
                    widgets::slider(ui, line, value, &slider, texts);
                }
                Row::Heading(heading) => {
                    let heading = texts.say(heading);
                    // What follows is a parameter of this band of the panel.
                    group = texts.say(Message::ParameterOf {
                        group: &title,
                        name: &heading,
                    });
                    widgets::caption(
                        ui,
                        line.left_bottom() + vec2(0.0, -5.0),
                        Align2::LEFT_BOTTOM,
                        &heading,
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
    let texts = app.texts;
    let d = Macros::default().to_settings(&app.config.calibration);
    let s = &mut app.config.settings;
    let columns: [Vec<Section<'_>>; 3] = [
        vec![
            Section {
                title: Message::Levels,
                enabled: None,
                rows: vec![
                    parameter(
                        Message::InputGain,
                        &mut s.input_gain_db,
                        -20.0..=30.0,
                        d.input_gain_db,
                        Unit::Decibels,
                        1,
                    )
                    .signed(),
                    parameter(
                        Message::Output,
                        &mut s.output_gain_db,
                        -12.0..=18.0,
                        d.output_gain_db,
                        Unit::Decibels,
                        1,
                    )
                    .signed(),
                ],
            },
            Section {
                title: Message::LowCut,
                enabled: Some(&mut s.highpass.enabled),
                rows: vec![
                    parameter(
                        Message::Frequency,
                        &mut s.highpass.freq_hz,
                        LOW_CUT_HZ,
                        d.highpass.freq_hz,
                        Unit::Hertz,
                        0,
                    )
                    .logarithmic(),
                ],
            },
            Section {
                title: Message::NoiseFilter,
                enabled: Some(&mut s.denoise.enabled),
                rows: vec![parameter(
                    Message::Reduction,
                    &mut s.denoise.reduction_db,
                    REDUCTION_DB,
                    d.denoise.reduction_db,
                    Unit::Decibels,
                    0,
                )],
            },
            Section {
                title: Message::Leveller,
                enabled: Some(&mut s.leveller.enabled),
                rows: vec![
                    parameter(
                        Message::MaxGain,
                        &mut s.leveller.max_gain_db,
                        0.0..=MAX_GAIN_DB,
                        d.leveller.max_gain_db,
                        Unit::Decibels,
                        0,
                    ),
                    parameter(
                        Message::Bass,
                        &mut s.leveller.bass_db,
                        0.0..=MAX_BASS_DB,
                        d.leveller.bass_db,
                        Unit::Decibels,
                        1,
                    ),
                ],
            },
            Section {
                title: Message::Gate,
                enabled: Some(&mut s.gate.enabled),
                rows: vec![
                    parameter(
                        Message::Threshold,
                        &mut s.gate.threshold_db,
                        -80.0..=-20.0,
                        d.gate.threshold_db,
                        Unit::Decibels,
                        0,
                    ),
                    parameter(
                        Message::Range,
                        &mut s.gate.range_db,
                        0.0..=40.0,
                        d.gate.range_db,
                        Unit::Decibels,
                        0,
                    ),
                    parameter(
                        Message::Ratio,
                        &mut s.gate.ratio,
                        1.0..=8.0,
                        d.gate.ratio,
                        Unit::ToOne,
                        1,
                    ),
                    parameter(
                        Message::Attack,
                        &mut s.gate.attack_ms,
                        0.5..=50.0,
                        d.gate.attack_ms,
                        Unit::Milliseconds,
                        1,
                    )
                    .logarithmic(),
                    parameter(
                        Message::Hold,
                        &mut s.gate.hold_ms,
                        0.0..=500.0,
                        d.gate.hold_ms,
                        Unit::Milliseconds,
                        0,
                    ),
                    parameter(
                        Message::Release,
                        &mut s.gate.release_ms,
                        20.0..=1_000.0,
                        d.gate.release_ms,
                        Unit::Milliseconds,
                        0,
                    )
                    .logarithmic(),
                ],
            },
        ],
        vec![
            Section {
                title: Message::Compressor,
                enabled: Some(&mut s.compressor.enabled),
                rows: vec![
                    parameter(
                        Message::Threshold,
                        &mut s.compressor.threshold_db,
                        -50.0..=0.0,
                        d.compressor.threshold_db,
                        Unit::Decibels,
                        0,
                    ),
                    parameter(
                        Message::Ratio,
                        &mut s.compressor.ratio,
                        1.0..=10.0,
                        d.compressor.ratio,
                        Unit::ToOne,
                        1,
                    ),
                    parameter(
                        Message::Knee,
                        &mut s.compressor.knee_db,
                        0.0..=18.0,
                        d.compressor.knee_db,
                        Unit::Decibels,
                        0,
                    ),
                    parameter(
                        Message::Attack,
                        &mut s.compressor.attack_ms,
                        0.5..=50.0,
                        d.compressor.attack_ms,
                        Unit::Milliseconds,
                        1,
                    )
                    .logarithmic(),
                    parameter(
                        Message::Release,
                        &mut s.compressor.release_ms,
                        20.0..=500.0,
                        d.compressor.release_ms,
                        Unit::Milliseconds,
                        0,
                    )
                    .logarithmic(),
                    parameter(
                        Message::MakeUp,
                        &mut s.compressor.makeup_db,
                        0.0..=24.0,
                        d.compressor.makeup_db,
                        Unit::Decibels,
                        1,
                    ),
                ],
            },
            Section {
                title: Message::DeEsser,
                enabled: Some(&mut s.deesser.enabled),
                rows: vec![
                    parameter(
                        Message::SplitFrequency,
                        &mut s.deesser.split_hz,
                        3_000.0..=9_000.0,
                        d.deesser.split_hz,
                        Unit::Hertz,
                        0,
                    )
                    .logarithmic(),
                    parameter(
                        Message::Detection,
                        &mut s.deesser.threshold_db,
                        -20.0..=0.0,
                        d.deesser.threshold_db,
                        Unit::Decibels,
                        0,
                    ),
                    parameter(
                        Message::TargetLevel,
                        &mut s.deesser.level_db,
                        -30.0..=0.0,
                        d.deesser.level_db,
                        Unit::Decibels,
                        0,
                    ),
                    parameter(
                        Message::Range,
                        &mut s.deesser.range_db,
                        0.0..=18.0,
                        d.deesser.range_db,
                        Unit::Decibels,
                        1,
                    ),
                ],
            },
            Section {
                title: Message::Limiter,
                enabled: Some(&mut s.limiter.enabled),
                rows: vec![
                    parameter(
                        Message::Ceiling,
                        &mut s.limiter.ceiling_db,
                        -12.0..=0.0,
                        d.limiter.ceiling_db,
                        Unit::Decibels,
                        1,
                    ),
                    parameter(
                        Message::Release,
                        &mut s.limiter.release_ms,
                        20.0..=300.0,
                        d.limiter.release_ms,
                        Unit::Milliseconds,
                        0,
                    )
                    .logarithmic(),
                ],
            },
        ],
        vec![Section {
            title: Message::Tone,
            enabled: Some(&mut s.eq.enabled),
            rows: vec![
                Row::Heading(Message::Warmth),
                parameter(
                    Message::Frequency,
                    &mut s.eq.warmth.freq_hz,
                    80.0..=400.0,
                    d.eq.warmth.freq_hz,
                    Unit::Hertz,
                    0,
                )
                .logarithmic(),
                parameter(
                    Message::Gain,
                    &mut s.eq.warmth.gain_db,
                    -12.0..=12.0,
                    d.eq.warmth.gain_db,
                    Unit::Decibels,
                    1,
                )
                .signed(),
                Row::Heading(Message::Mud),
                parameter(
                    Message::Frequency,
                    &mut s.eq.mud.freq_hz,
                    150.0..=600.0,
                    d.eq.mud.freq_hz,
                    Unit::Hertz,
                    0,
                )
                .logarithmic(),
                parameter(
                    Message::Gain,
                    &mut s.eq.mud.gain_db,
                    -12.0..=12.0,
                    d.eq.mud.gain_db,
                    Unit::Decibels,
                    1,
                )
                .signed(),
                parameter(
                    Message::Quality,
                    &mut s.eq.mud.q,
                    0.3..=4.0,
                    d.eq.mud.q,
                    Unit::None,
                    1,
                )
                .logarithmic(),
                Row::Heading(Message::Presence),
                parameter(
                    Message::Frequency,
                    &mut s.eq.presence.freq_hz,
                    1_500.0..=6_000.0,
                    d.eq.presence.freq_hz,
                    Unit::Hertz,
                    0,
                )
                .logarithmic(),
                parameter(
                    Message::Gain,
                    &mut s.eq.presence.gain_db,
                    -12.0..=12.0,
                    d.eq.presence.gain_db,
                    Unit::Decibels,
                    1,
                )
                .signed(),
                parameter(
                    Message::Quality,
                    &mut s.eq.presence.q,
                    0.3..=4.0,
                    d.eq.presence.q,
                    Unit::None,
                    1,
                )
                .logarithmic(),
                Row::Heading(Message::Air),
                parameter(
                    Message::Frequency,
                    &mut s.eq.air.freq_hz,
                    5_000.0..=14_000.0,
                    d.eq.air.freq_hz,
                    Unit::Hertz,
                    0,
                )
                .logarithmic(),
                parameter(
                    Message::Gain,
                    &mut s.eq.air.gain_db,
                    -12.0..=12.0,
                    d.eq.air.gain_db,
                    Unit::Decibels,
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
                    stage.draw(ui, rect, texts);
                    top += height + gap;
                }
            }
        });
}

// --- Calibration ----------------------------------------------------------

/// A dialog on top of the window, which can do nothing else meanwhile. What the
/// dialogs have in common is their look: this, [`title`], [`body`], [`hint`] and
/// [`buttons`]. Returns whether the user wants it gone.
///
/// Escape says so, a click beside it does not: that is also how the window is
/// brought to the front, by whoever did something else meanwhile. What a
/// calibration has measured, or what came of a setup that took minutes, is in
/// its dialog only and would be lost.
pub fn dialog(name: &str, ctx: &egui::Context, content: impl FnOnce(&mut Ui)) -> bool {
    let frame = egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(16.0)
        .inner_margin(26.0);
    let modal = egui::Modal::new(egui::Id::unique(name))
        .frame(frame)
        .backdrop_color(theme::fade(Color32::BLACK, 0.62))
        .show(ctx, |ui| {
            ui.set_width(440.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            content(ui);
        });
    modal.should_close() && !modal.backdrop_response.clicked()
}

pub fn title(ui: &mut Ui, text: &str) -> Response {
    ui.label(
        RichText::new(text)
            .font(theme::semibold(19.0))
            .color(theme::TEXT),
    )
}

/// The same, and a screen reader says it as soon as it is there, without being
/// asked.
fn title_read_aloud(ui: &mut Ui, text: &str, live: Live) {
    let title = title(ui, text);
    ui.ctx()
        .accesskit_node_builder(title.id, |node| node.set_live(live));
}

pub fn body(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::regular(13.5))
            .color(theme::TEXT_DIM),
    );
}

/// What one is to do in a part of the measurement, and below it the area for how
/// far that part has come. The two take the same height together, with one line of
/// text or with two, so that the button below stays where it is when one part
/// follows the other.
fn part(ui: &mut Ui, text: &str) -> Rect {
    const HEIGHT: f32 = 136.0;
    let end = ui.cursor().top() + HEIGHT;
    body(ui, text);
    ui.add_space(4.0);
    let size = vec2(ui.available_width(), end - ui.cursor().top());
    ui.allocate_exact_size(size, Sense::hover()).0
}

/// What the user decided in the dialog this frame.
enum Decision {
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
    let texts = app.texts;
    let say = |message: Message<'_>| texts.say(message);
    let mut decision = None;

    let put_away = dialog("calibration", ctx, |ui| match &phase {
        Phase::Intro => {
            title(ui, &say(Message::CalibrationTitle));
            body(
                ui,
                &say(Message::CalibrationIntro {
                    name: NAME,
                    silence: SILENCE_S,
                    speech: SPEECH_S,
                }),
            );
            body(ui, &say(Message::CalibrationTip));
            ui.add_space(8.0);
            decision = buttons(
                ui,
                vec![
                    (say(Message::Cancel), Decision::Close),
                    (say(Message::StartMeasuring), Decision::Start),
                ],
            );
        }
        Phase::Silence => {
            // Never read aloud on its own: through loudspeakers it would be
            // measured as the noise of the room.
            title(ui, &say(Message::SilenceTitle));
            let area = part(ui, &say(Message::SilenceBody));
            // Nothing in this part fills or moves, not even the level of the
            // microphone: people take that for the sign to speak.
            widgets::countdown(
                ui,
                area,
                &say(Message::SecondsLeft {
                    seconds: wizard.seconds_of_silence_left(),
                }),
                &say(Message::UntilYourTurn),
            );
            ui.add_space(8.0);
            decision = buttons(ui, vec![(say(Message::Cancel), Decision::Close)]);
        }
        Phase::Speech => {
            title_read_aloud(ui, &say(Message::SpeechTitle), Live::Assertive);
            let area = part(ui, &say(Message::SpeechBody));
            // In the colour of the bar, so that it is noticed without reading
            // that the waiting is over.
            ui.painter().rect(
                area,
                12.0,
                theme::fade(theme::ACCENT, 0.12),
                Stroke::new(1.0, theme::fade(theme::ACCENT, 0.5)),
                StrokeKind::Inside,
            );
            // A little below the middle: the last line has room under its bar.
            let center = area.center() + vec2(0.0, 4.0);
            let inside = Rect::from_center_size(center, vec2(area.width() - 36.0, 34.0));
            // The area is taken already, so what stands in it takes no more.
            let inside = &mut ui.new_child(egui::UiBuilder::new().max_rect(inside));
            // Without a name for screen readers on purpose: some beep along
            // with a progress bar, and that would be recorded. That the part is
            // over, they learn from the next title.
            let (bar, _) =
                inside.allocate_exact_size(vec2(inside.available_width(), 6.0), Sense::hover());
            widgets::activity_bar(inside, bar, wizard.progress(), theme::ACCENT);
            live_level(inside, &say(Message::Microphone), &input);
            ui.add_space(8.0);
            decision = buttons(ui, vec![(say(Message::Cancel), Decision::Close)]);
        }
        Phase::Finished(Ok(report)) => {
            title_read_aloud(ui, &say(Message::ResultTitle), Live::Polite);
            let level = |db| texts.amount(Amount::new(db, 0, Unit::FullScale));
            result_row(ui, &say(Message::Voice), &level(report.speech_level_db));
            result_row(ui, &say(Message::RoomNoise), &level(report.noise_floor_db));
            let gain = Amount::decibels(report.calibration.input_gain_db, 1).signed();
            result_row(ui, &say(Message::InputGain), &texts.amount(gain));
            for (applies, color, text) in [
                (report.hints.clipping, theme::BAD, Message::HintClipping),
                (report.hints.too_quiet, theme::WARN, Message::HintTooQuiet),
                (report.hints.noisy, theme::WARN, Message::HintNoisy),
            ] {
                if applies {
                    hint(ui, color, &say(text));
                }
            }
            ui.add_space(8.0);
            decision = buttons(
                ui,
                vec![
                    (say(Message::Discard), Decision::Close),
                    (say(Message::Repeat), Decision::Start),
                    (say(Message::Apply), Decision::Apply(*report)),
                ],
            );
        }
        Phase::Finished(Err(error)) => {
            title_read_aloud(ui, &say(Message::FailedTitle), Live::Polite);
            let microphone = &app.name_of_processed();
            let in_place = app.delivery == Delivery::Direct;
            body(
                ui,
                &say(match error {
                    CalibrationError::NoSpeech if in_place => {
                        Message::NoSpeechInPlace { microphone }
                    }
                    CalibrationError::NoSignal if in_place => {
                        Message::NoSignalInPlace { microphone }
                    }
                    CalibrationError::NoSpeech => Message::NoSpeech,
                    CalibrationError::NoSignal => Message::NoSignal,
                    CalibrationError::TooShort => Message::TooShort,
                }),
            );
            ui.add_space(8.0);
            decision = buttons(
                ui,
                vec![
                    (say(Message::Close), Decision::Close),
                    (say(Message::Repeat), Decision::Start),
                ],
            );
        }
    });

    if put_away && decision.is_none() {
        decision = Some(Decision::Close);
    }
    match decision {
        None => {}
        Some(Decision::Close) => app.close_calibration(),
        Some(Decision::Start) => app.start_calibration(),
        Some(Decision::Apply(report)) => {
            app.config.apply_calibration(report.calibration);
            app.close_calibration();
        }
    }
}

/// The buttons at the bottom of the dialog, right-aligned in the given
/// order; the last one is the action the step is about. Returns what the
/// clicked button stands for.
fn buttons<T>(ui: &mut Ui, actions: Vec<(String, T)>) -> Option<T> {
    let usable = |(text, action)| (text, action, true);
    buttons_with_keyboard(ui, actions.into_iter().map(usable).collect(), false)
}

/// The same, where each also says whether it can be used, and `first` gives the
/// keyboard to the first of them. Each keeps it by its place in the row, also
/// when more turn up beside it.
pub fn buttons_with_keyboard<T>(
    ui: &mut Ui,
    actions: Vec<(String, T, bool)>,
    first: bool,
) -> Option<T> {
    const HEIGHT: f32 = 34.0;
    const BETWEEN: f32 = 10.0;
    let mut decision = None;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let widths: Vec<f32> = actions
        .iter()
        .map(|(text, ..)| widgets::button_width(ui, text) + 8.0)
        .collect();
    let all = widths.iter().sum::<f32>() + BETWEEN * widths.len().saturating_sub(1) as f32;
    let mut left = row.right() - all;
    let primary = actions.len().saturating_sub(1);
    let row = egui::UiBuilder::new()
        .max_rect(row)
        .scope_id(ui.scope_id().with("buttons"));
    ui.scope_builder(row, |ui| {
        let row = ui.max_rect();
        // From left to right, which is the way the keyboard goes.
        for (index, ((text, action, usable), width)) in actions.into_iter().zip(widths).enumerate()
        {
            let kind = if index == primary && index > 0 {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            };
            let cell = Rect::from_min_size(pos2(left, row.top()), vec2(width, HEIGHT));
            left += width + BETWEEN;
            // In a place of its own: a scope that follows the one before would
            // make the dialog higher with each button.
            let button = place(ui, cell, |ui| {
                if !usable {
                    ui.disable();
                }
                widgets::button(ui, cell, &text, kind)
            });
            if first && index == 0 {
                button.request_focus();
            }
            if button.clicked() {
                decision = Some(action);
            }
        }
    });
    decision
}

/// A horizontal level display, so the user sees that the microphone hears
/// them while measuring.
pub fn live_level(ui: &mut Ui, name: &str, level: &Level) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let label = ui.painter().text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        name,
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

pub fn hint(ui: &mut Ui, color: Color32, text: &str) {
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
    use deinklang_text::Language;

    use super::*;

    #[test]
    fn reductions_stay_short() {
        let german = Texts::new(Language::De);
        assert_eq!(reduction_text(german, 0.0), "0\u{a0}dB");
        assert_eq!(reduction_text(german, 0.04), "0\u{a0}dB");
        assert_eq!(reduction_text(german, 4.56), "\u{2212}4,6\u{a0}dB");
        assert_eq!(reduction_text(german, 3.26), "\u{2212}3,3\u{a0}dB");
        assert_eq!(reduction_text(german, 9.96), "\u{2212}10\u{a0}dB");
        assert_eq!(reduction_text(german, 18.2), "\u{2212}18\u{a0}dB");
        let english = Texts::new(Language::En);
        assert_eq!(reduction_text(english, 0.0), "0\u{a0}dB");
        assert_eq!(reduction_text(english, 4.56), "\u{2212}4.6\u{a0}dB");
        assert_eq!(reduction_text(english, 9.96), "\u{2212}10\u{a0}dB");
    }

    #[test]
    fn gains_stay_short() {
        let german = Texts::new(Language::De);
        assert_eq!(gain_text(german, 0.0), "0\u{a0}dB");
        assert_eq!(gain_text(german, 0.04), "0\u{a0}dB");
        assert_eq!(gain_text(german, 4.56), "+4,6\u{a0}dB");
        assert_eq!(gain_text(german, 9.96), "+10\u{a0}dB");
        assert_eq!(gain_text(german, 14.8), "+15\u{a0}dB");
        let english = Texts::new(Language::En);
        assert_eq!(gain_text(english, 0.0), "0\u{a0}dB");
        assert_eq!(gain_text(english, 4.56), "+4.6\u{a0}dB");
        assert_eq!(gain_text(english, 9.96), "+10\u{a0}dB");
    }

    #[test]
    fn a_text_keeps_its_shape_when_its_digits_are_replaced() {
        assert_eq!(
            with_digits("\u{2212}4,6\u{a0}dB", '0'),
            "\u{2212}0,0\u{a0}dB"
        );
        assert_eq!(with_digits("≤\u{a0}40\u{a0}dB", '8'), "≤\u{a0}88\u{a0}dB");
        assert_eq!(with_digits("EQ", '8'), "EQ");
    }

    #[test]
    fn simple_controls_show_their_amount() {
        for (language, half, off) in [
            (Language::De, "50\u{a0}%", "aus"),
            (Language::En, "50%", "off"),
        ] {
            let texts = Texts::new(language);
            assert_eq!(share_reading(texts, 0.5), half);
            assert_eq!(tone_reading(texts, 0.25), "+25");
            assert_eq!(tone_reading(texts, -1.0), "\u{2212}100");
            assert_eq!(tone_reading(texts, 0.0), "0");
            // The control for levelling reads the limit it stands for, in
            // whole decibels, and says so where that is none.
            assert_eq!(levelling_reading(texts, 0.0), off);
            assert_eq!(levelling_reading(texts, 0.4), off);
            assert_eq!(levelling_reading(texts, 0.6), "+1\ndB");
            assert_eq!(levelling_reading(texts, 14.6), "+15\ndB");
            assert_eq!(levelling_reading(texts, 18.0), "+18\ndB");
        }
    }

    #[test]
    fn a_name_of_two_lines_makes_the_simple_view_higher() {
        // The German name of the control for levelling is broken in two.
        assert_eq!(simple_label_lines(Texts::new(Language::En)), 1);
        assert_eq!(simple_label_lines(Texts::new(Language::De)), 2);
        assert_eq!(simple_extra_height(Texts::new(Language::En)), 0.0);
        assert_eq!(simple_extra_height(Texts::new(Language::De)), 16.0);
    }

    #[test]
    fn a_level_is_a_number_once_there_is_one() {
        let texts = Texts::new(Language::En);
        let mut level = Level::default();
        assert_eq!(level_text(texts, &level), "–");
        level.hold = -7.6;
        assert_eq!(level_text(texts, &level), "\u{2212}8");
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
