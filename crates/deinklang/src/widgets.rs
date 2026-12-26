//! The controls and displays, drawn by hand so that they look like audio
//! gear rather than like a form.

use std::f32::consts::PI;
use std::ops::RangeInclusive;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Pos2, Rect, Response, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

use crate::theme;

/// A proper minus sign instead of a hyphen.
pub const MINUS: &str = "\u{2212}";

/// Formats a number with a sign and the given number of decimals, with a
/// decimal comma and a typographic minus.
pub fn signed(value: f32, decimals: usize) -> String {
    let rounded = format!("{:.*}", decimals, value.abs());
    let is_zero = rounded.chars().all(|c| c == '0' || c == '.');
    let text = rounded.replace('.', ",");
    if is_zero {
        text
    } else if value < 0.0 {
        format!("{MINUS}{text}")
    } else {
        format!("+{text}")
    }
}

/// Like [`signed`], without a plus for positive numbers.
pub fn number(value: f32, decimals: usize) -> String {
    let text = signed(value, decimals);
    text.strip_prefix('+').map(str::to_owned).unwrap_or(text)
}

/// A delay for reading: milliseconds with one decimal, which is left out
/// when it is zero. That way the delays of the stages add up to the total
/// shown.
pub fn milliseconds(ms: f32) -> String {
    let text = number(ms.max(0.0), 1);
    format!("{} ms", text.strip_suffix(",0").unwrap_or(&text))
}

/// The background of a group of controls.
pub fn card(ui: &Ui, rect: Rect) {
    ui.painter().rect(
        rect,
        14.0,
        theme::PANEL,
        Stroke::new(1.0, theme::BORDER),
        StrokeKind::Inside,
    );
}

/// Small spaced-out capitals that name a card or a group.
pub fn caption(ui: &Ui, pos: Pos2, anchor: Align2, text: &str) {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &text.to_uppercase(),
        0.0,
        egui::TextFormat {
            font_id: theme::medium(10.5),
            color: theme::TEXT_MUTED,
            extra_letter_spacing: 1.1,
            ..Default::default()
        },
    );
    let galley = ui.painter().layout_job(job);
    let rect = anchor.anchor_size(pos, galley.size());
    ui.painter().galley(rect.min, galley, theme::TEXT_MUTED);
}

fn arc(center: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    let steps = ((to - from).abs() / 0.06).ceil().max(1.0) as usize;
    (0..=steps)
        .map(|i| {
            let angle = from + (to - from) * i as f32 / steps as f32;
            center + radius * vec2(angle.cos(), angle.sin())
        })
        .collect()
}

pub struct Knob<'a> {
    pub label: &'a str,
    /// One line below the label that says what the control does.
    pub hint: &'a str,
    pub range: RangeInclusive<f32>,
    pub default: f32,
    /// Whether the value grows from the middle (tone controls) instead of
    /// from the left.
    pub bipolar: bool,
    pub format: fn(f32) -> String,
    pub enabled: bool,
}

pub const KNOB_SIZE: egui::Vec2 = egui::Vec2::new(112.0, 132.0);

/// A rotary control. Drag up and down to turn (Shift for fine steps),
/// double-click to reset.
pub fn knob(ui: &mut Ui, rect: Rect, value: &mut f32, knob: &Knob<'_>) -> Response {
    let (min, max) = (*knob.range.start(), *knob.range.end());
    let sense = if knob.enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let mut response = ui.allocate_rect(rect, sense);
    if response.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) {
            0.2
        } else {
            1.0
        };
        let delta = -response.drag_delta().y / 170.0 * (max - min) * fine;
        if delta != 0.0 {
            *value = (*value + delta).clamp(min, max);
            response.mark_changed();
        }
    }
    if response.double_clicked() {
        *value = knob.default;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::slider(knob.enabled, f64::from(*value), knob.label));
    if knob.enabled {
        response = response.on_hover_cursor(CursorIcon::ResizeVertical);
    }

    let painter = ui.painter();
    let active = response.hovered() || response.dragged();
    let dim: f32 = if knob.enabled { 1.0 } else { 0.35 };
    let center = pos2(rect.center().x, rect.top() + 42.0);
    let (arc_radius, body_radius) = (36.0, 26.0);
    // The dial covers three quarters of a circle, open at the bottom.
    let (start, end) = (0.75 * PI, 2.25 * PI);
    let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let angle = start + (end - start) * t;
    let origin = if knob.bipolar { 1.5 * PI } else { start };

    painter.add(Shape::line(
        arc(center, arc_radius, start, end),
        Stroke::new(4.0, theme::fade(theme::RAISED_HOVER, dim)),
    ));
    let accent = theme::fade(theme::ACCENT, dim);
    if (angle - origin).abs() > 0.01 {
        let (from, to) = (origin.min(angle), origin.max(angle));
        painter.add(Shape::line(
            arc(center, arc_radius, from, to),
            Stroke::new(4.0, accent),
        ));
        // Round the ends of the arc.
        for a in [from, to] {
            painter.circle_filled(center + arc_radius * vec2(a.cos(), a.sin()), 2.0, accent);
        }
    } else if knob.bipolar {
        // A tick at the neutral position.
        painter.circle_filled(center - vec2(0.0, arc_radius), 2.0, theme::TEXT_MUTED);
    }

    let body = if active {
        theme::RAISED_HOVER
    } else {
        theme::RAISED
    };
    painter.circle_filled(
        center + vec2(0.0, 1.5),
        body_radius,
        theme::fade(Color32::BLACK, 0.35),
    );
    painter.circle_filled(center, body_radius, body);
    painter.circle_stroke(
        center,
        body_radius,
        Stroke::new(1.0, theme::mix(body, Color32::WHITE, 0.08)),
    );
    let direction = vec2(angle.cos(), angle.sin());
    painter.circle_filled(
        center + direction * (body_radius - 6.5),
        2.5,
        if knob.enabled {
            theme::TEXT
        } else {
            theme::TEXT_MUTED
        },
    );
    painter.text(
        center,
        Align2::CENTER_CENTER,
        (knob.format)(*value),
        theme::semibold(12.5),
        theme::fade(theme::TEXT, dim.max(0.5)),
    );

    painter.text(
        pos2(center.x, rect.top() + 91.0),
        Align2::CENTER_TOP,
        knob.label,
        theme::medium(13.5),
        theme::fade(theme::TEXT, dim.max(0.5)),
    );
    painter.text(
        pos2(center.x, rect.top() + 110.0),
        Align2::CENTER_TOP,
        knob.hint,
        theme::regular(11.0),
        theme::TEXT_MUTED,
    );
    response
}

/// Lowest level the meters show.
pub const METER_FLOOR_DB: f32 = -60.0;

/// Colour zones of a level meter: plenty of room, getting loud, close to
/// clipping.
const METER_ZONES: [(f32, f32, Color32); 3] = [
    (METER_FLOOR_DB, -12.0, theme::GOOD),
    (-12.0, -3.0, theme::WARN),
    (-3.0, 0.0, theme::BAD),
];

/// A vertical level meter: a solid bar for the average level, a faint one
/// for the current peaks and a line for the highest recent peak.
pub fn level_meter(ui: &Ui, rect: Rect, rms_db: f32, peak_db: f32, hold_db: f32) {
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, theme::WELL);
    let y = |db: f32| {
        let t = ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0);
        rect.bottom() - t * rect.height()
    };
    let clipped = painter.with_clip_rect(rect);
    for (low, high, color) in METER_ZONES {
        for (level, alpha) in [(peak_db, 0.32), (rms_db, 1.0)] {
            if level > low {
                let top = y(level.min(high));
                clipped.rect_filled(
                    Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), y(low))),
                    0.0,
                    theme::fade(color, alpha),
                );
            }
        }
    }
    if hold_db > METER_FLOOR_DB {
        let color = METER_ZONES
            .iter()
            .find(|(_, high, _)| hold_db <= *high)
            .map_or(theme::BAD, |zone| zone.2);
        let line = y(hold_db);
        clipped.rect_filled(
            Rect::from_min_max(
                pos2(rect.left(), line - 1.0),
                pos2(rect.right(), line + 1.0),
            ),
            0.0,
            theme::mix(color, Color32::WHITE, 0.35),
        );
    }
    // Rounded corners over the square fill.
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, theme::BORDER),
        StrokeKind::Outside,
    );
}

/// A thin horizontal bar that shows how hard a stage is working, 0..1.
pub fn activity_bar(ui: &Ui, rect: Rect, amount: f32, color: Color32) {
    let painter = ui.painter();
    painter.rect_filled(rect, rect.height() / 2.0, theme::WELL);
    let amount = amount.clamp(0.0, 1.0);
    if amount > 0.005 {
        let width = (rect.width() * amount).max(rect.height());
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(width, rect.height())),
            rect.height() / 2.0,
            color,
        );
    }
}

/// Buttons side by side of which exactly one is selected. Returns whether
/// the selection changed.
pub fn segmented(ui: &mut Ui, rect: Rect, selected: &mut usize, labels: &[&str]) -> bool {
    ui.painter().rect_filled(rect, 9.0, theme::WELL);
    let width = rect.width() / labels.len() as f32;
    let mut changed = false;
    for (index, label) in labels.iter().enumerate() {
        let cell = Rect::from_min_size(
            pos2(rect.left() + width * index as f32, rect.top()),
            vec2(width, rect.height()),
        )
        .shrink(3.0);
        let response = ui
            .allocate_rect(cell, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if response.clicked() && *selected != index {
            *selected = index;
            changed = true;
        }
        let is_selected = *selected == index;
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, is_selected, label));
        if is_selected {
            ui.painter().rect_filled(cell, 7.0, theme::RAISED_HOVER);
        }
        let color = if is_selected {
            theme::TEXT
        } else if response.hovered() {
            theme::TEXT_DIM
        } else {
            theme::TEXT_MUTED
        };
        ui.painter().text(
            cell.center(),
            Align2::CENTER_CENTER,
            label,
            theme::medium(12.5),
            color,
        );
    }
    changed
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one action a view is about.
    Primary,
    Secondary,
    /// A switch that is currently on.
    Engaged,
}

/// A button filling `rect`.
pub fn button(ui: &mut Ui, rect: Rect, text: &str, kind: ButtonKind) -> Response {
    let response = ui
        .allocate_rect(rect, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, kind == ButtonKind::Engaged, text)
    });
    let hovered = response.hovered();
    let (fill, stroke, color) = match kind {
        ButtonKind::Primary => (
            if hovered {
                theme::mix(theme::ACCENT, Color32::WHITE, 0.12)
            } else {
                theme::ACCENT
            },
            Stroke::NONE,
            Color32::from_rgb(0x24, 0x16, 0x06),
        ),
        ButtonKind::Secondary => (
            if hovered {
                theme::RAISED_HOVER
            } else {
                theme::RAISED
            },
            Stroke::new(1.0, theme::BORDER),
            theme::TEXT,
        ),
        ButtonKind::Engaged => (
            theme::fade(theme::ACCENT, if hovered { 0.26 } else { 0.18 }),
            Stroke::new(1.0, theme::fade(theme::ACCENT, 0.7)),
            theme::ACCENT,
        ),
    };
    ui.painter()
        .rect(rect, 9.0, fill, stroke, StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        theme::medium(13.0),
        color,
    );
    response
}

/// Width a [`button`] needs for its text.
pub fn button_width(ui: &Ui, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), theme::medium(13.0), theme::TEXT)
        .size()
        .x
        + 30.0
}

pub const SWITCH_SIZE: egui::Vec2 = egui::Vec2::new(32.0, 18.0);

/// An on/off switch; `label` names what it switches for screen readers.
pub fn switch(ui: &mut Ui, rect: Rect, on: &mut bool, label: &str) -> Response {
    let mut response = ui
        .allocate_rect(rect, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, true, *on, label));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let radius = rect.height() / 2.0;
    ui.painter().rect_filled(
        rect,
        radius,
        theme::mix(theme::RAISED_HOVER, theme::ACCENT, t),
    );
    let x = rect.left() + radius + (rect.width() - 2.0 * radius) * t;
    ui.painter().circle_filled(
        pos2(x, rect.center().y),
        radius - 3.0,
        theme::mix(theme::TEXT_DIM, Color32::from_rgb(0x24, 0x16, 0x06), t),
    );
    response
}

pub struct Slider<'a> {
    /// What the parameter belongs to; with the label it forms the name read
    /// by screen readers ("Kompressor Schwelle").
    pub group: &'a str,
    pub label: &'a str,
    pub range: RangeInclusive<f32>,
    pub default: f32,
    pub unit: &'a str,
    pub decimals: usize,
    /// Frequencies and times feel right on a logarithmic scale.
    pub logarithmic: bool,
    /// Whether the fill grows from zero (gains) instead of from the left.
    pub from_zero: bool,
    pub enabled: bool,
}

pub const SLIDER_HEIGHT: f32 = 26.0;

/// One labelled parameter: name, track, value. Drag to change (Shift for
/// fine steps), double-click to reset.
pub fn slider(ui: &mut Ui, rect: Rect, value: &mut f32, slider: &Slider<'_>) -> Response {
    let (min, max) = (*slider.range.start(), *slider.range.end());
    let to_t = |v: f32| {
        if slider.logarithmic {
            (v.max(min) / min).ln() / (max / min).ln()
        } else {
            (v - min) / (max - min)
        }
        .clamp(0.0, 1.0)
    };
    let from_t = |t: f32| {
        if slider.logarithmic {
            min * (max / min).powf(t)
        } else {
            min + (max - min) * t
        }
    };

    // Room for the longest label and value, and air around the track.
    let (label_width, value_width, gap) = (98.0, 58.0, 10.0);
    let track = Rect::from_min_max(
        pos2(rect.left() + label_width + gap, rect.top()),
        pos2(rect.right() - value_width - gap, rect.bottom()),
    );
    let sense = if slider.enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let mut response = ui.allocate_rect(track.expand2(vec2(6.0, 0.0)), sense);
    if response.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) {
            0.2
        } else {
            1.0
        };
        let delta = response.drag_delta().x / track.width() * fine;
        // Without a movement along the track the value stays exactly what
        // it is: going to its place on the track and back rounds it.
        if delta != 0.0 {
            *value = from_t((to_t(*value) + delta).clamp(0.0, 1.0));
            response.mark_changed();
        }
    }
    if response.double_clicked() {
        *value = slider.default;
        response.mark_changed();
    }
    response.widget_info(|| {
        WidgetInfo::slider(
            slider.enabled,
            f64::from(*value),
            format!("{} {}", slider.group, slider.label),
        )
    });
    if slider.enabled {
        response = response.on_hover_cursor(CursorIcon::ResizeHorizontal);
    }

    let painter = ui.painter();
    let dim: f32 = if slider.enabled { 1.0 } else { 0.4 };
    painter.text(
        pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        slider.label,
        theme::regular(12.5),
        theme::fade(theme::TEXT_DIM, dim.max(0.6)),
    );

    let rail = Rect::from_center_size(track.center(), vec2(track.width(), 4.0));
    painter.rect_filled(rail, 2.0, theme::RAISED_HOVER);
    let x = |t: f32| rail.left() + rail.width() * t;
    let handle = x(to_t(*value));
    let origin = if slider.from_zero && min < 0.0 && max > 0.0 {
        x(to_t(0.0))
    } else {
        rail.left()
    };
    painter.rect_filled(
        Rect::from_min_max(
            pos2(origin.min(handle), rail.top()),
            pos2(origin.max(handle), rail.bottom()),
        ),
        2.0,
        theme::fade(theme::ACCENT, dim),
    );
    let active = response.hovered() || response.dragged();
    painter.circle_filled(
        pos2(handle, rail.center().y),
        if active { 7.0 } else { 6.0 },
        if slider.enabled {
            theme::TEXT
        } else {
            theme::TEXT_MUTED
        },
    );

    let text = if slider.from_zero {
        signed(*value, slider.decimals)
    } else {
        number(*value, slider.decimals)
    };
    painter.text(
        pos2(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        format!("{text} {}", slider.unit),
        theme::medium(12.5),
        theme::fade(theme::TEXT, dim.max(0.5)),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_formatted_for_reading() {
        assert_eq!(signed(3.0, 1), "+3,0");
        assert_eq!(signed(-3.26, 1), format!("{MINUS}3,3"));
        assert_eq!(signed(0.0, 1), "0,0");
        // No "minus zero" for values that round to nothing.
        assert_eq!(signed(-0.04, 1), "0,0");
        assert_eq!(number(12.0, 0), "12");
        assert_eq!(milliseconds(0.0), "0 ms");
        assert_eq!(milliseconds(2.479), "2,5 ms");
        assert_eq!(milliseconds(20.0), "20 ms");
        assert_eq!(milliseconds(22.479), "22,5 ms");
        assert_eq!(milliseconds(0.04), "0 ms");
        assert_eq!(number(-12.5, 1), format!("{MINUS}12,5"));
    }
}
