//! The controls and displays, drawn by hand so that they look like audio
//! gear rather than like a form.

use std::f32::consts::PI;
use std::ops::RangeInclusive;

use deinklang_text::{Amount, Message, Texts, Unit};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Pos2, Rect, Response, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::theme;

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
    caption_in(ui, pos, anchor, text, theme::TEXT_MUTED);
}

/// The same in another colour than that of the cards.
pub fn caption_in(ui: &Ui, pos: Pos2, anchor: Align2, text: &str, color: Color32) {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &text.to_uppercase(),
        0.0,
        egui::TextFormat {
            font_id: theme::medium(10.5),
            color,
            extra_letter_spacing: 1.1,
            ..Default::default()
        },
    );
    let galley = ui.painter().layout_job(job);
    let rect = anchor.anchor_size(pos, galley.size());
    ui.painter().galley(rect.min, galley, color);
}

/// The gear behind which the settings are: a button without a body, for
/// what is rarely needed. `name` is what it is for, which screen readers
/// read and a pointer resting on it shows. Takes the space it needs from
/// the layout it is in.
pub fn gear(ui: &mut Ui, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(22.0, 30.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    let color = if open || response.hovered() || response.has_focus() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    // A ring and eight teeth: at this size an outline would be a blur.
    let (painter, center) = (ui.painter(), rect.center());
    painter.circle_stroke(center, 4.4, Stroke::new(2.4, color));
    for tooth in 0..8 {
        let angle = 2.0 * PI * tooth as f32 / 8.0;
        let outwards = vec2(angle.cos(), angle.sin());
        painter.line_segment(
            [center + 5.0 * outwards, center + 7.8 * outwards],
            Stroke::new(2.6, color),
        );
    }
    // While the menu is open the toolkit does not show this: what was opened
    // says what it is, and lies where the name would.
    response.on_hover_text(name)
}

/// Room between the edge of an entry of a menu and what is in it.
pub const ENTRY_PADDING: f32 = 10.0;
/// Where the texts of the entries begin, behind a mark or a sign.
const ENTRY_TEXT: f32 = 36.0;

/// One of several things of which one is chosen, as an entry of a menu.
pub struct Choice<'a> {
    /// What the choice is about, as it stands above the entries.
    pub about: &'a str,
    pub name: &'a str,
    /// What choosing it means, below the name.
    pub detail: Option<&'a str>,
    pub chosen: bool,
}

/// An entry of a menu with a mark that says whether it is the chosen one.
pub fn choice(ui: &mut Ui, width: f32, choice: &Choice<'_>) -> Response {
    let Choice {
        about,
        name,
        detail,
        chosen,
    } = *choice;
    let (rect, first_line, response) = entry(ui, width, name, detail);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, name));
    // By its name alone nobody knows what it is that is chosen here.
    let description =
        detail.map_or_else(|| about.to_owned(), |detail| format!("{about}\n{detail}"));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_description(description);
    });
    mark(
        ui,
        pos2(rect.left() + ENTRY_PADDING + 7.0, first_line),
        chosen,
    );
    response
}

/// The ring in front of something to choose, with a dot in it if it is chosen.
fn mark(ui: &Ui, center: Pos2, chosen: bool) {
    let painter = ui.painter();
    if chosen {
        painter.circle_stroke(center, 6.5, Stroke::new(1.5, theme::ACCENT));
        painter.circle_filled(center, 3.25, theme::ACCENT);
    } else {
        painter.circle_stroke(center, 6.5, Stroke::new(1.5, theme::TEXT_MUTED));
    }
}

/// The height of a [`tile`], and the room between two.
pub const TILE_HEIGHT: f32 = 48.0;
pub const TILE_GAP: f32 = 6.0;

/// One of several devices of which one is chosen, as a surface of its own.
/// `badge` stands at its right, for what sets it apart from the others. All are
/// of one height, and a name that is too long for its line ends in an ellipsis;
/// the pointer resting on it shows all of it.
pub fn tile(ui: &mut Ui, width: f32, choice: &Choice<'_>, badge: Option<&str>) -> Response {
    let Choice {
        about,
        name,
        detail,
        chosen,
    } = *choice;
    let (rect, response) = ui.allocate_exact_size(vec2(width, TILE_HEIGHT), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let whole = detail.map_or_else(|| name.to_owned(), |detail| format!("{name}\n{detail}"));
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, name));
    let more = [Some(about), detail, badge].into_iter().flatten();
    let description = more.collect::<Vec<_>>().join("\n");
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_description(description);
    });
    let (fill, edge) = match (chosen, response.hovered()) {
        (true, _) => (
            theme::fade(theme::ACCENT, 0.10),
            theme::fade(theme::ACCENT, 0.7),
        ),
        (false, true) => (theme::RAISED, theme::BORDER),
        (false, false) => (theme::WELL, theme::BORDER),
    };
    let edge = Stroke::new(1.0, edge);
    ui.painter()
        .rect(rect, 10.0, fill, edge, StrokeKind::Inside);
    if response.has_focus() {
        // Inside: the list cuts off what is beyond it.
        focus_ring(ui, rect.shrink(4.0), 6.0);
    }
    mark(ui, pos2(rect.left() + 19.0, rect.center().y), chosen);

    let mut right = rect.right() - 12.0;
    if let Some(badge) = badge {
        let badge =
            ui.painter()
                .layout_no_wrap(badge.to_owned(), theme::medium(10.5), theme::ACCENT);
        let size = badge.size() + vec2(14.0, 6.0);
        let center = pos2(right - size.x / 2.0, rect.center().y);
        let ground = Rect::from_center_size(center, size);
        ui.painter()
            .rect_filled(ground, size.y / 2.0, theme::fade(theme::ACCENT, 0.16));
        let place = ground.center() - badge.size() / 2.0;
        ui.painter().galley(place, badge, theme::ACCENT);
        right = ground.left() - 10.0;
    }
    let left = rect.left() + 36.0;
    let mut shortened = false;
    let mut line = |text: &str, font: egui::FontId, color: Color32, y: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(right - left);
        let galley = ui.painter().layout_job(job);
        shortened |= galley.elided;
        let place = pos2(left, y - galley.size().y / 2.0);
        ui.painter().galley(place, galley, color);
    };
    let center = rect.center().y;
    let name_at = if detail.is_some() {
        center - 8.5
    } else {
        center
    };
    line(name, theme::medium(13.5), theme::TEXT, name_at);
    if let Some(detail) = detail {
        line(detail, theme::regular(11.5), theme::TEXT_DIM, center + 9.0);
    }
    if shortened {
        response.on_hover_text(whole)
    } else {
        response
    }
}

/// An entry of a menu that opens a folder.
pub fn folder_entry(ui: &mut Ui, width: f32, name: &str) -> Response {
    let (rect, line, response) = entry(ui, width, name, None);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    // A folder, seen from the front, with its tab at the left.
    let at = |x: f32, y: f32| pos2(rect.left() + ENTRY_PADDING + x, line + y);
    let outline = vec![
        at(0.5, 5.0),
        at(0.5, -5.0),
        at(5.0, -5.0),
        at(6.5, -3.0),
        at(13.5, -3.0),
        at(13.5, 5.0),
    ];
    let stroke = Stroke::new(1.3, theme::TEXT_DIM);
    ui.painter().add(Shape::closed_line(outline, stroke));
    response
}

/// An entry of a menu that takes something off a device: a microphone with a line
/// through it.
pub fn removal_entry(ui: &mut Ui, width: f32, name: &str) -> Response {
    let (rect, line, response) = entry(ui, width, name, None);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let at = |x: f32, y: f32| pos2(rect.left() + ENTRY_PADDING + x, line + y);
    let ground = if response.hovered() || response.has_focus() {
        theme::RAISED
    } else {
        ui.visuals().window_fill
    };
    let painter = ui.painter();
    let stroke = Stroke::new(1.3, theme::TEXT_DIM);
    let head = Rect::from_min_max(at(4.8, -6.5), at(9.2, 1.0));
    painter.rect_stroke(head, 2.2, stroke, StrokeKind::Middle);
    painter.add(Shape::line(arc(at(7.0, -0.8), 4.4, 0.0, PI), stroke));
    painter.line_segment([at(7.0, 3.6), at(7.0, 6.2)], stroke);
    // Set off from what it runs through.
    let (from, to) = (at(1.4, -5.6), at(12.6, 5.6));
    painter.line_segment([from, to], Stroke::new(4.0, ground));
    painter.line_segment([from, to], stroke);
    response
}

/// What the entries of a menu have in common: the ground that shows where
/// the pointer is, and the texts. The place of the entry, the height at
/// which its name stands, and what the user did with it.
fn entry(ui: &mut Ui, width: f32, name: &str, detail: Option<&str>) -> (Rect, f32, Response) {
    /// The height of an entry without a sentence below its name.
    const HEIGHT: f32 = 30.0;
    let painter = ui.painter();
    let name = painter.layout_no_wrap(name.to_owned(), theme::medium(13.5), theme::TEXT);
    let detail = detail.map(|detail| {
        let room = width - ENTRY_TEXT - ENTRY_PADDING;
        painter.layout(
            detail.to_owned(),
            theme::regular(11.5),
            theme::TEXT_DIM,
            room,
        )
    });
    let below = detail.as_ref().map_or(0.0, |detail| detail.size().y + 4.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT + below), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, 8.0, theme::RAISED);
    }
    let left = rect.left() + ENTRY_TEXT;
    let first_line = rect.top() + HEIGHT / 2.0;
    let place = pos2(left, first_line - name.size().y / 2.0);
    painter.galley(place, name, theme::TEXT);
    if let Some(detail) = detail {
        let place = pos2(left, rect.top() + HEIGHT - 3.0);
        painter.galley(place, detail, theme::TEXT_DIM);
    }
    (rect, first_line, response)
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

pub struct Knob {
    /// The name as the tables say it: a soft hyphen in it marks where it
    /// is broken, and it then stands under the control in two lines (see
    /// [`label_lines`]).
    pub label: String,
    /// One line below the label that says what the control does.
    pub hint: String,
    pub range: RangeInclusive<f32>,
    pub default: f32,
    /// Whether the value grows from the middle (tone controls) instead of
    /// from the left.
    pub bipolar: bool,
    /// How the value reads in the middle of the control. A reading of
    /// two lines is a number and, smaller below it, its unit: for what is
    /// too wide to stand next to the pointer.
    pub reading: fn(Texts, f32) -> String,
    pub enabled: bool,
    /// How many lines the longest name in the row of this control takes.
    /// The lines below the names stand under that many, in one row.
    pub label_lines: usize,
}

/// Where a name may be broken into two lines, with a hyphen.
const SOFT_HYPHEN: char = '\u{ad}';

/// How many lines a name takes under its control.
pub fn label_lines(label: &str) -> usize {
    1 + label.matches(SOFT_HYPHEN).count()
}

/// Distance between the lines of a name that takes more than one.
const LABEL_LINE_HEIGHT: f32 = 16.0;

/// Size of the line below a name: that of the scales and captions. Seven
/// controls stand side by side in the smallest window, and the longest of
/// these lines ("scharfe S-Laute zähmen") is wider than a seventh of the
/// room; half a point larger, it and its neighbours would read as one.
const HINT_SIZE: f32 = 10.5;

/// The width of a rotary control: its dial and its name. The line below
/// the name may be wider, and with seven controls side by side in the
/// smallest window it then has to end in front of the next control.
const KNOB_WIDTH: f32 = 104.0;

/// The place a rotary control takes with a name of that many lines.
pub fn knob_size(label_lines: usize) -> Vec2 {
    vec2(KNOB_WIDTH, 132.0 + more_lines(label_lines))
}

/// The room that names of `label_lines` lines take beyond a single line.
pub fn more_lines(label_lines: usize) -> f32 {
    LABEL_LINE_HEIGHT * label_lines.saturating_sub(1) as f32
}

/// By how much the pointer has moved a control since it was asked last.
///
/// egui says so only of a drag it knows of, and leaves out how far the pointer
/// went before it took the movement for one, and what lies between the last
/// frame and the release. At sixty frames a second that is nothing. Where the
/// processor draws the window a frame takes a fifth of a second, and a quick
/// turn went by without setting anything.
///
/// What counts is where the button was pressed and let go, not where the pointer
/// is by the time of the frame. That a pull is not over, or has not left the
/// control, by the end of the frame it began in is for
/// [`Strokes`](crate::strokes::Strokes) to see to: egui would not find it.
fn turned(ui: &Ui, response: &Response) -> Option<Vec2> {
    // Where the pointer was when that was last taken into account, and in
    // which frame: what is from before a pause belongs to another turn.
    let place = response.id.with("turned to");
    let frame = ui.ctx().cumulative_pass_nr();
    let before = ui
        .data_mut(|data| data.remove_temp::<(u64, Pos2)>(place))
        .and_then(|(then, before)| (then + 1 == frame).then_some(before));
    // A control that cannot be used any more is still held, and is not to catch
    // up with the pointer when it can be used again.
    let usable = response.enabled() && response.sense.senses_drag();

    // egui ends a drag with the first button that is let go, whichever it is.
    let released = ui.input(|i| {
        i.events.iter().find_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button,
                pressed: false,
                ..
            } => Some((*pos, *button)),
            _ => None,
        })
    });
    if let Some((released_at, button)) = released {
        // What was pressed again since is let go in the next frame, maybe,
        // and egui does not say yet that it is held.
        let again = ui.input(|i| i.pointer.press_origin());
        if let Some(again) = again.filter(|at| response.interact_rect.contains(*at))
            && usable
            && response.contains_pointer()
        {
            ui.data_mut(|data| data.insert_temp(place, (frame, again)));
        }
        // A click is no turn, with whichever button, however little the hand
        // holds still in it.
        let turns = usable && !response.clicked_by(button);
        return before.filter(|_| turns).map(|before| released_at - before);
    }

    let (pressed_at, at, down) = ui.input(|i| {
        let pointer = &i.pointer;
        (
            pointer.press_origin(),
            pointer.interact_pos(),
            pointer.any_down(),
        )
    });
    // While the pointer is outside of the window, egui only says that the
    // control is dragged, and of one that is disabled nothing.
    let held = response.is_pointer_button_down_on()
        || response.dragged()
        || (!usable && before.is_some() && down);
    if !held {
        return None;
    }
    // egui may say that of a control the pointer has only come to since. As it
    // does, a little beside a control counts as on it.
    let beside = ui.style().interaction.interact_radius;
    let on_it = |at: &Pos2| response.interact_rect.expand(beside).contains(*at);
    let before = before.or(pressed_at.filter(on_it))?;
    let at = at.filter(|_| response.dragged() || !usable);
    ui.data_mut(|data| data.insert_temp(place, (frame, at.unwrap_or(before))));
    at.filter(|_| usable).map(|at| at - before)
}

/// A rotary control. Drag up and down to turn (Shift for fine steps),
/// double-click to reset.
pub fn knob(ui: &mut Ui, rect: Rect, value: &mut f32, knob: &Knob, texts: Texts) -> Response {
    let (min, max) = (*knob.range.start(), *knob.range.end());
    let sense = if knob.enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let mut response = ui.allocate_rect(rect, sense);
    if let Some(way) = turned(ui, &response) {
        let fine = if ui.input(|i| i.modifiers.shift) {
            0.2
        } else {
            1.0
        };
        let delta = -way.y / 170.0 * (max - min) * fine;
        if delta != 0.0 {
            *value = (*value + delta).clamp(min, max);
            response.mark_changed();
        }
    }
    if response.double_clicked() {
        *value = knob.default;
        response.mark_changed();
    }
    // Read out, the name is one word.
    let name = knob.label.replace(SOFT_HYPHEN, "");
    response.widget_info(|| WidgetInfo::slider(knob.enabled, f64::from(*value), &name));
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
    let reading = (knob.reading)(texts, *value);
    let reading_color = theme::fade(theme::TEXT, dim.max(0.5));
    match reading.split_once('\n') {
        None => {
            painter.text(
                center,
                Align2::CENTER_CENTER,
                reading,
                theme::semibold(12.5),
                reading_color,
            );
        }
        Some((number, unit)) => {
            let mut job = egui::text::LayoutJob {
                halign: egui::Align::Center,
                ..Default::default()
            };
            job.append(
                &format!("{number}\n"),
                0.0,
                egui::TextFormat {
                    font_id: theme::semibold(12.5),
                    color: reading_color,
                    line_height: Some(14.0),
                    ..Default::default()
                },
            );
            job.append(
                unit,
                0.0,
                egui::TextFormat {
                    font_id: theme::medium(9.5),
                    color: theme::fade(theme::TEXT_DIM, dim.max(0.5)),
                    line_height: Some(11.0),
                    ..Default::default()
                },
            );
            let galley = painter.layout_job(job);
            let top = center.y - galley.size().y / 2.0;
            painter.galley(pos2(center.x, top), galley, reading_color);
        }
    }

    let label_color = theme::fade(theme::TEXT, dim.max(0.5));
    let own_lines = label_lines(&knob.label);
    // A name with fewer lines than its neighbours stands in the middle of
    // the room they take.
    let label_top =
        rect.top() + 91.0 + (more_lines(knob.label_lines) - more_lines(own_lines)) / 2.0;
    if own_lines == 1 {
        painter.text(
            pos2(center.x, label_top),
            Align2::CENTER_TOP,
            &knob.label,
            theme::medium(13.5),
            label_color,
        );
    } else {
        // One text of several lines, each of them centred.
        let mut job = egui::text::LayoutJob::single_section(
            knob.label.replace(SOFT_HYPHEN, "-\n"),
            egui::TextFormat {
                font_id: theme::medium(13.5),
                color: label_color,
                line_height: Some(LABEL_LINE_HEIGHT),
                ..Default::default()
            },
        );
        job.halign = egui::Align::Center;
        let galley = painter.layout_job(job);
        painter.galley(pos2(center.x, label_top), galley, label_color);
    }
    painter.text(
        pos2(center.x, rect.top() + 110.0 + more_lines(knob.label_lines)),
        Align2::CENTER_TOP,
        &knob.hint,
        theme::regular(HINT_SIZE),
        theme::TEXT_MUTED,
    );
    response
}

/// Lowest level the meters show.
pub use deinklang_service::still::METER_FLOOR_DB;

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

/// A thin horizontal bar with a mark that wanders from one end to the other, for
/// something that goes on for nobody knows how long. `way` is how far the mark
/// has come, 0..1: whoever draws moves it, so that a window that is seldom
/// drawn is not drawn more often for this.
pub fn wandering_bar(ui: &Ui, rect: Rect, way: f32, color: Color32) {
    const SHARE: f32 = 0.28;
    let round = rect.height() / 2.0;
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, round, theme::WELL);
    let length = rect.width() * SHARE;
    // At either end half of it is still to be seen.
    let left = rect.left() - length / 2.0 + rect.width() * way.clamp(0.0, 1.0);
    let shown = Rect::from_min_size(pos2(left, rect.top()), vec2(length, rect.height()));
    painter.rect_filled(shown.intersect(rect), round, color);
}

/// A large time that runs down to something one only waits for: `left` is what is
/// left of it, `until` what it is that comes then. A screen reader finds it under
/// these words, but does not read out every change.
pub fn countdown(ui: &mut Ui, rect: Rect, left: &str, until: &str) -> Response {
    let response = ui.allocate_rect(rect, Sense::hover());
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Timer, true, until);
        info.current_text_value = Some(left.to_owned());
        info
    });
    let painter = ui.painter();
    painter.rect(
        rect,
        12.0,
        theme::WELL,
        Stroke::new(1.0, theme::BORDER),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center() - vec2(0.0, 10.0),
        Align2::CENTER_CENTER,
        left,
        theme::semibold(44.0),
        theme::TEXT,
    );
    caption_in(
        ui,
        pos2(rect.center().x, rect.bottom() - 12.0),
        Align2::CENTER_BOTTOM,
        until,
        theme::TEXT_DIM,
    );
    response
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
    // Not as a switch, not even while it is engaged: the text says that, and
    // Windows offers no way to press what is on or off.
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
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
    if response.has_focus() {
        focus_ring(ui, rect, 9.0);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        theme::medium(13.0),
        color,
    );
    response
}

/// A field that shows a value on one line. One that is too long ends in an
/// ellipsis.
pub struct Field<'a> {
    /// What the value is, which is not on display.
    pub about: &'a str,
    pub value: &'a str,
    pub color: Color32,
    /// Whether a click leads to where another one is chosen. It then looks like
    /// a list that can be opened, and is a button; otherwise it can only be read.
    pub opens: bool,
}

pub fn field(ui: &mut Ui, size: Vec2, field: &Field<'_>) -> Response {
    const MARGIN: f32 = 12.0;
    /// The sign of a list, and the room between it and the value.
    const SIGN: Vec2 = Vec2::new(9.8, 6.3);
    const BEFORE_SIGN: f32 = 10.0;
    let Field {
        about,
        value,
        color,
        opens,
    } = *field;
    let sense = if opens {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let fill = match (opens, response.hovered()) {
        (false, _) => Color32::TRANSPARENT,
        (true, false) => theme::RAISED,
        (true, true) => theme::RAISED_HOVER,
    };
    let edge = Stroke::new(1.0, theme::BORDER);
    ui.painter().rect(rect, 8.0, fill, edge, StrokeKind::Inside);
    let mut right = rect.right() - MARGIN;
    if opens {
        let center = pos2(right - SIGN.x / 2.0, rect.center().y);
        let sign = Rect::from_center_size(center, SIGN);
        let corners = vec![sign.left_top(), sign.right_top(), sign.center_bottom()];
        ui.painter()
            .add(Shape::convex_polygon(corners, theme::TEXT, Stroke::NONE));
        right = sign.left() - BEFORE_SIGN;
    }
    let left = rect.left() + MARGIN;
    let font = theme::medium(13.5);
    let mut line = egui::text::LayoutJob::simple_singleline(value.to_owned(), font, color);
    line.wrap = egui::text::TextWrapping::truncate_at_width(right - left);
    let galley = ui.painter().layout_job(line);
    let place = pos2(left, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(place, galley, color);
    if response.has_focus() {
        focus_ring(ui, rect, 8.0);
    }
    // It says what it is about, which a mere label could not.
    response.widget_info(|| {
        let role = if opens { Role::Button } else { Role::TextInput };
        let mut info = WidgetInfo::labeled(role, true, about);
        info.current_text_value = Some(value.to_owned());
        info
    });
    if opens {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_read_only());
        response
    }
}

/// Shows where the keyboard is, around a control with corners of that radius.
fn focus_ring(ui: &Ui, rect: Rect, radius: f32) {
    const GAP: f32 = 2.5;
    let ring = Stroke::new(1.5, theme::mix(theme::ACCENT, Color32::WHITE, 0.35));
    ui.painter()
        .rect_stroke(rect.expand(GAP), radius + GAP, ring, StrokeKind::Middle);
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
    /// by screen readers ("Compressor Threshold").
    pub group: &'a str,
    pub label: &'a str,
    pub range: RangeInclusive<f32>,
    pub default: f32,
    pub unit: Unit,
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
pub fn slider(
    ui: &mut Ui,
    rect: Rect,
    value: &mut f32,
    slider: &Slider<'_>,
    texts: Texts,
) -> Response {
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
    if let Some(way) = turned(ui, &response) {
        let fine = if ui.input(|i| i.modifiers.shift) {
            0.2
        } else {
            1.0
        };
        let delta = way.x / track.width() * fine;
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
            texts.say(Message::ParameterOf {
                group: slider.group,
                name: slider.label,
            }),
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

    let amount = Amount::new(*value, slider.decimals, slider.unit);
    painter.text(
        pos2(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        texts.amount(if slider.from_zero {
            amount.signed()
        } else {
            amount
        }),
        theme::medium(12.5),
        theme::fade(theme::TEXT, dim.max(0.5)),
    );
    response
}

#[cfg(test)]
mod tests {
    use deinklang_text::Language;
    use eframe::egui::{Event, Key, Modifiers, PointerButton, RawInput};

    use super::*;

    /// How long a frame takes where the processor draws it.
    const SLOW_FRAME_S: f64 = 0.2;

    /// The dials of two rotary controls side by side, and the track of a
    /// slider below them.
    const LEFT: Pos2 = pos2(52.0, 42.0);
    const RIGHT: Pos2 = pos2(156.0, 42.0);
    const TRACK: Pos2 = pos2(300.0, 200.0);

    /// Two rotary controls and a slider, all in the middle of their range.
    struct Board {
        ctx: egui::Context,
        values: [f32; 3],
        /// Whether the board as a whole can be used, and whether each
        /// control on it has something to set.
        usable: bool,
        enabled: bool,
        drawn: bool,
        time: f64,
    }

    impl Board {
        fn new() -> Self {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut board = Self {
                ctx,
                values: [0.5; 3],
                usable: true,
                enabled: true,
                drawn: true,
                time: 0.0,
            };
            board.frame(&[]);
            board.frame(&[]);
            board
        }

        /// Draws a frame of all that has happened since the last one.
        fn frame(&mut self, events: &[Event]) -> [f32; 3] {
            self.frame_after(SLOW_FRAME_S, events)
        }

        /// The same if that was `seconds` ago.
        fn frame_after(&mut self, seconds: f64, events: &[Event]) -> [f32; 3] {
            self.time += seconds;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 300.0))),
                time: Some(self.time),
                events: events.to_vec(),
                ..RawInput::default()
            };
            let (ctx, texts) = (self.ctx.clone(), Texts::new(Language::En));
            let mut output = ctx.run_ui(input, |ui| {
                if !self.drawn {
                    return;
                }
                if !self.usable {
                    ui.disable();
                }
                let [left, right, below] = &mut self.values;
                for (at, value) in [(0.0, left), (KNOB_WIDTH, right)] {
                    let dial = Knob {
                        label: "Knob".into(),
                        hint: String::new(),
                        range: 0.0..=1.0,
                        default: 0.5,
                        bipolar: false,
                        reading: |_, _| String::new(),
                        enabled: self.enabled,
                        label_lines: 1,
                    };
                    let rect = Rect::from_min_size(pos2(at, 0.0), knob_size(1));
                    knob(ui, rect, value, &dial, texts);
                }
                let line = Slider {
                    group: "Group",
                    label: "Slider",
                    range: 0.0..=1.0,
                    default: 0.5,
                    unit: Unit::Decibels,
                    decimals: 1,
                    logarithmic: false,
                    from_zero: false,
                    enabled: self.enabled,
                };
                let rect = Rect::from_min_size(pos2(0.0, 187.0), vec2(600.0, SLIDER_HEIGHT));
                slider(ui, rect, below, &line, texts);
            });
            // Nobody paints it.
            output.textures_delta.clear();
            self.values
        }
    }

    fn moved(pos: Pos2) -> Event {
        Event::PointerMoved(pos)
    }

    fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn press(pos: Pos2) -> Event {
        button(pos, PointerButton::Primary, true)
    }

    fn release(pos: Pos2) -> Event {
        button(pos, PointerButton::Primary, false)
    }

    /// What a board shows after these frames, and one more in which nothing
    /// happens.
    fn after(frames: &[&[Event]]) -> [f32; 3] {
        let mut board = Board::new();
        for events in frames {
            board.frame(events);
        }
        board.frame(&[])
    }

    #[track_caller]
    fn assert_shows(shown: [f32; 3], expected: [f32; 3]) {
        let near = |(one, other): (&f32, &f32)| (one - other).abs() < 1e-4;
        let same = shown.iter().zip(&expected).all(near);
        assert!(same, "{shown:?} instead of {expected:?}");
    }

    /// All at rest but the left one, which was turned up by `pixels`.
    fn turned_by(pixels: f32) -> [f32; 3] {
        [0.5 + pixels / 170.0, 0.5, 0.5]
    }

    const UP: Vec2 = vec2(0.0, -34.0);

    /// How long a frame takes with a graphics card, at the rate the displays
    /// have, and where the processor draws it: usually, and at its worst.
    const FRAMES_MS: [usize; 4] = [8, 33, 225, 390];

    /// What `board` shows after `events`, each with the millisecond it comes
    /// at, in frames that take `frame` each and of which the first begins at
    /// `phase`. egui is handed them the way the window does it.
    fn played(mut board: Board, events: &[(usize, Event)], frame: usize, phase: usize) -> [f32; 3] {
        let mut strokes = crate::strokes::Strokes::default();
        let (mut now, mut next) = (phase, 0);
        loop {
            let there = events[next..].partition_point(|(at, _)| *at <= now);
            let new = events[next..next + there].iter();
            let seconds = frame as f64 / 1000.0;
            let mut input = RawInput {
                time: Some(board.time + seconds),
                events: new.map(|(_, event)| event.clone()).collect(),
                ..RawInput::default()
            };
            next += there;
            strokes.portion(&board.ctx, &mut input);
            board.frame_after(seconds, &input.events);
            now += frame;
            if !strokes.drawn() && next == events.len() {
                return board.frame(&[]);
            }
        }
    }

    /// A pull from `from` by `by` that begins at `at` and takes `long`, with
    /// the pointer elsewhere before and right after it. A mouse says some
    /// hundred times a second where it is.
    fn pull(from: Pos2, by: Vec2, at: usize, long: usize) -> Vec<(usize, Event)> {
        const STEP: usize = 9;
        let elsewhere = pos2(400.0, 100.0);
        let mut events = vec![(at, moved(elsewhere)), (at, moved(from)), (at, press(from))];
        events.extend((STEP..long).step_by(STEP).map(|passed| {
            let part = passed as f32 / long as f32;
            (at + passed, moved(from + by * part))
        }));
        let end = from + by;
        events.extend([(at + long, moved(end)), (at + long, release(end))]);
        events.push((at + long + STEP, moved(end + (elsewhere - end) * 0.3)));
        events.push((at + long + 2 * STEP, moved(elsewhere)));
        events
    }

    #[test]
    fn a_quick_pull_counts_in_full_however_long_a_frame_takes() {
        for frame in FRAMES_MS {
            // Wherever in a frame it begins.
            for phase in (0..frame).step_by(frame.div_ceil(40)) {
                for long in [50, 100, 200, 500, 1000] {
                    let case = format!("{long} ms, frames of {frame} ms from {phase} ms on");
                    for by in [34.0, 100.0] {
                        let mut board = Board::new();
                        board.values = [0.2; 3];
                        let up = vec2(0.0, -by);
                        let shown = played(board, &pull(LEFT, up, 0, long), frame, phase);
                        let [left, others @ ..] = shown;
                        assert!(
                            (left - 0.2 - by / 170.0).abs() < 1e-4,
                            "{by}: {left}, {case}"
                        );
                        assert_eq!(others, [0.2; 2], "{by}, {case}");
                    }
                    // Over the neighbour and past it, which stays as it is.
                    let across = vec2(130.0, -34.0);
                    let shown = played(Board::new(), &pull(LEFT, across, 0, long), frame, phase);
                    assert!((shown[0] - 0.7).abs() < 1e-4, "{shown:?}, {case}");
                    assert_eq!(shown[1..], [0.5; 2], "{case}");
                    // A slider goes the same way.
                    let along = vec2(41.6, 0.0);
                    let shown = played(Board::new(), &pull(TRACK, along, 0, long), frame, phase);
                    assert!(
                        (shown[2] - 0.5 - 41.6 / 424.0).abs() < 1e-4,
                        "{shown:?}, {case}"
                    );
                }
                // Two in quick succession, of one control and of two.
                for (second, expected) in [(LEFT, [0.7, 0.5, 0.5]), (RIGHT, [0.6, 0.6, 0.5])] {
                    let up = vec2(0.0, -17.0);
                    let both = [pull(LEFT, up, 0, 100), pull(second, up, 180, 100)].concat();
                    assert_shows(played(Board::new(), &both, frame, phase), expected);
                }
            }
        }
    }

    /// So many clicks on `at`, the first of them at `begin`. Each takes 80 ms,
    /// and the next one comes as soon after it.
    fn clicks(at: Pos2, begin: usize, count: usize) -> Vec<(usize, Event)> {
        let click = |number| {
            let begin = begin + number * 160;
            [
                (begin, moved(at)),
                (begin, press(at)),
                (begin + 80, release(at)),
            ]
        };
        (0..count).flat_map(click).collect()
    }

    #[test]
    fn a_turn_counts_in_full_also_if_the_control_is_clicked_right_after_it() {
        let slid = vec2(41.6, 0.0);
        for frame in FRAMES_MS {
            for phase in (0..frame).step_by(frame.div_ceil(40)) {
                for (long, gap) in [(50, 30), (200, 90), (470, 90), (1000, 300)] {
                    let after = format!("{gap} ms after {long} ms");
                    let case = format!("{after}, frames of {frame} ms from {phase} ms on");
                    for (number, from, by, turned) in [
                        (0, LEFT, UP, 0.2 + 34.0 / 170.0),
                        (2, TRACK, slid, 0.2 + 41.6 / 424.0),
                    ] {
                        let shown = |count| {
                            let mut board = Board::new();
                            board.values = [0.2; 3];
                            let mut events = pull(from, by, 0, long);
                            events.extend(clicks(from, long + gap, count));
                            played(board, &events, frame, phase)[number]
                        };
                        let near = |one: f32, other: f32| (one - other).abs() < 1e-4;
                        let one = shown(1);
                        assert!(near(one, turned), "{one}, {case}");
                        // Two of three clicks are a double one, which resets it.
                        // If a frame takes longer than the pause egui allows
                        // between them, it depends on how they fall.
                        let three = shown(3);
                        let missed = frame > 300 && near(three, turned);
                        assert!(near(three, 0.5) || missed, "{three}, {case}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_control_held_for_long_counts_a_few_pixels_also_if_it_is_clicked_right_after() {
        // Too short a way for a drag, but held too long for a click.
        let (long, up) = (1300, vec2(0.0, -5.0));
        for frame in FRAMES_MS {
            for phase in (0..frame).step_by(frame.div_ceil(40)) {
                let mut events = pull(LEFT, up, 0, long);
                events.extend(clicks(LEFT, long + 30, 1));
                assert_shows(played(Board::new(), &events, frame, phase), turned_by(5.0));
            }
        }
    }

    #[test]
    fn a_control_ends_up_the_same_in_few_frames_and_in_many() {
        let end = LEFT + UP;
        let many: Vec<_> = (1..=20)
            .map(|step| moved(LEFT + UP * (step as f32 / 20.0)))
            .collect();
        let mut frames = vec![vec![moved(LEFT), press(LEFT)]];
        frames.extend(many.iter().map(|event| vec![event.clone()]));
        frames.push(vec![release(end)]);
        let frames: Vec<_> = frames.iter().map(Vec::as_slice).collect();
        assert_shows(after(&frames), turned_by(34.0));

        let few: [&[&[Event]]; 4] = [
            &[&[press(LEFT)], &[moved(end)], &[release(end)]],
            &[&[press(LEFT)], &[moved(end), release(end)]],
            &[&[press(LEFT), moved(end)], &[release(end)]],
            &[&[press(LEFT), moved(LEFT + UP / 2.0)], &[release(end)]],
        ];
        for frames in few {
            assert_shows(after(frames), turned_by(34.0));
        }
        // egui takes a press a little below a control for one on it.
        let below = pos2(LEFT.x, knob_size(1).y + 3.0);
        let beside: &[&[Event]] = &[&[press(below), moved(end)], &[release(below + UP)]];
        assert_shows(after(beside), turned_by(34.0));
        // Back to where it began is no turn.
        let there_and_back: &[&[Event]] =
            &[&[press(LEFT)], &[moved(end)], &[moved(LEFT), release(LEFT)]];
        assert_shows(after(there_and_back), turned_by(0.0));
    }

    #[test]
    fn what_the_pointer_does_after_the_release_turns_nothing() {
        let (end, away) = (LEFT + UP, pos2(400.0, 290.0));
        for frames in [
            [
                &[press(LEFT)][..],
                &[moved(end)],
                &[release(end), moved(away)],
            ],
            [
                &[press(LEFT)],
                &[],
                &[moved(end), release(end), moved(away)],
            ],
            // And if it presses something else, or the same again, at once.
            [&[press(LEFT)], &[moved(end)], &[release(end), press(away)]],
            [&[press(LEFT)], &[moved(end)], &[release(end), press(LEFT)]],
        ] {
            assert_shows(after(&frames), turned_by(34.0));
        }
        // A finger is gone with the release.
        let gone: &[&[Event]] = &[
            &[moved(LEFT), press(LEFT)],
            &[moved(end), release(end), Event::PointerGone],
        ];
        assert_shows(after(gone), turned_by(34.0));

        let (end, away) = (TRACK + vec2(41.6, 0.0), pos2(590.0, 10.0));
        let slid: &[&[Event]] = &[&[press(TRACK)], &[moved(end), release(end), moved(away)]];
        // The track is 600 - 98 - 58 - 2 * 10 pixels long.
        assert_shows(after(slid), [0.5, 0.5, 0.5 + 41.6 / 424.0]);
    }

    #[test]
    fn a_second_turn_that_begins_in_the_frame_the_first_one_ends_in_counts_too() {
        let end = LEFT + UP;
        let frames: &[&[Event]] = &[
            &[press(LEFT)],
            &[moved(end), release(end), moved(LEFT), press(LEFT)],
            &[moved(end)],
            &[release(end)],
        ];
        assert_shows(after(frames), turned_by(68.0));

        // Also if it is over by the next frame, and after a click.
        let again = [moved(end), release(end), moved(LEFT), press(LEFT)];
        let at_once: &[&[Event]] = &[&[press(LEFT)], &again, &[moved(end), release(end)]];
        assert_shows(after(at_once), turned_by(68.0));
        let clicked: &[&[Event]] = &[
            &[press(LEFT)],
            &[release(LEFT), press(LEFT)],
            &[moved(end), release(end)],
        ];
        assert_shows(after(clicked), turned_by(34.0));
        // And of two controls each gets its own.
        let mut elsewhere = again.clone();
        elsewhere[2..].clone_from_slice(&[moved(RIGHT), press(RIGHT)]);
        let end = RIGHT + UP;
        let other: &[&[Event]] = &[&[press(LEFT)], &elsewhere, &[moved(end), release(end)]];
        let [left, _, below] = turned_by(34.0);
        assert_shows(after(other), [left, left, below]);
        // Nor does one get what was pressed beside it, or left at once.
        let beside = pos2(400.0, 100.0);
        for (pressed, then) in [(beside, LEFT), (LEFT, beside)] {
            let second = [release(LEFT), press(pressed), moved(then)];
            let last = [moved(LEFT + UP), release(LEFT + UP)];
            assert_shows(after(&[&[press(LEFT)], &second, &last]), turned_by(0.0));
        }
    }

    #[test]
    fn a_control_that_was_not_pressed_is_not_turned() {
        // The pointer has left the pressed one before the frame was drawn,
        // and egui takes the one it is on by then for pressed.
        let over = RIGHT + vec2(0.0, -20.0);
        let end = over + UP;
        for frames in [
            &[
                &[press(LEFT), moved(over)][..],
                &[moved(end)],
                &[release(end)],
            ][..],
            &[&[press(LEFT), moved(over)], &[moved(end), release(end)]],
            &[
                &[press(pos2(400.0, 100.0)), moved(over)],
                &[moved(end)],
                &[release(end)],
            ],
        ] {
            assert_shows(after(frames), turned_by(0.0));
        }
        // Once pressed, one is turned from anywhere, and nothing else is.
        let frames: &[&[Event]] = &[
            &[press(LEFT)],
            &[moved(LEFT + UP)],
            &[moved(RIGHT + UP / 2.0)],
            &[release(RIGHT + UP)],
        ];
        assert_shows(after(frames), turned_by(34.0));
    }

    #[test]
    fn what_begins_and_ends_within_one_frame_turns_nothing_then_or_later() {
        let end = LEFT + UP;
        let frames: &[&[Event]] = &[
            &[press(LEFT), moved(end), release(end)],
            &[moved(RIGHT)],
            &[press(RIGHT), release(RIGHT), moved(end)],
        ];
        assert_shows(after(frames), turned_by(0.0));
    }

    #[test]
    fn a_control_that_is_disabled_in_the_middle_of_a_drag_stays_where_it_is() {
        // The board as a whole, or only what the control is for.
        let ways: [fn(&mut Board, bool); 2] = [
            |board, on| board.usable = on,
            |board, on| board.enabled = on,
        ];
        for switch in ways {
            let mut board = Board::new();
            board.frame(&[press(LEFT)]);
            board.frame(&[moved(LEFT + UP)]);
            switch(&mut board, false);
            assert_shows(board.frame(&[moved(LEFT + UP * 2.0)]), turned_by(34.0));
            board.frame(&[release(LEFT + UP * 3.0)]);
            switch(&mut board, true);
            assert_shows(board.frame(&[]), turned_by(34.0));

            // Nor does it take what was pressed while it was disabled.
            switch(&mut board, false);
            board.frame(&[press(LEFT), release(LEFT), press(LEFT)]);
            switch(&mut board, true);
            let pulled = [moved(LEFT + UP), release(LEFT + UP)];
            assert_shows(board.frame(&pulled), turned_by(34.0));

            // Enabled again before the release, it goes on from there, also
            // if the pointer was outside of the window meanwhile.
            for gone in [&[][..], &[Event::PointerGone]] {
                let mut board = Board::new();
                board.frame(&[press(LEFT)]);
                board.frame(&[moved(LEFT + UP)]);
                switch(&mut board, false);
                board.frame(&[moved(LEFT + UP * 2.0)]);
                board.frame(gone);
                switch(&mut board, true);
                assert_shows(board.frame(&[]), turned_by(34.0));
                board.frame(&[moved(LEFT + UP * 2.5)]);
                assert_shows(board.frame(&[release(LEFT + UP * 2.5)]), turned_by(51.0));
            }
        }
    }

    #[test]
    fn a_pointer_that_leaves_the_window_and_comes_back_still_holds_the_control() {
        let end = LEFT + UP;
        let mut board = Board::new();
        board.frame(&[press(LEFT)]);
        board.frame(&[moved(LEFT + UP / 2.0), Event::PointerGone]);
        assert_shows(board.frame(&[]), turned_by(17.0));
        board.frame(&[moved(end)]);
        assert_shows(board.values, turned_by(34.0));
        board.frame(&[release(end)]);
        // Let go of, it is.
        assert_shows(board.frame(&[moved(LEFT)]), turned_by(34.0));
    }

    #[test]
    fn a_turn_that_was_broken_off_is_not_finished_by_a_later_release() {
        let end = LEFT + UP;
        let escape = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut board = Board::new();
        board.frame(&[press(LEFT)]);
        board.frame(&[moved(end)]);
        board.frame(&[escape]);
        board.frame(&[moved(LEFT)]);
        assert_shows(board.frame(&[release(LEFT)]), turned_by(34.0));

        // Nor by one long after another view took the place of this one.
        let mut board = Board::new();
        board.frame(&[press(LEFT)]);
        board.frame(&[moved(end)]);
        board.drawn = false;
        board.frame(&[release(end)]);
        board.frame(&[press(TRACK)]);
        board.drawn = true;
        assert_shows(board.frame(&[release(TRACK)]), turned_by(34.0));
    }

    #[test]
    fn a_click_turns_nothing_also_if_the_pointer_leaves_right_after_it() {
        let shaken = LEFT + vec2(0.0, 3.0);
        let away = pos2(400.0, 290.0);
        for with in [
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Extra1,
            PointerButton::Extra2,
        ] {
            let press = |pos| button(pos, with, true);
            let release = |pos| button(pos, with, false);
            for frames in [
                &[&[press(LEFT)][..], &[moved(shaken)], &[release(shaken)]][..],
                &[&[press(LEFT)], &[moved(shaken), release(shaken)]],
                &[&[press(LEFT)], &[release(shaken), moved(away)]],
                &[&[press(LEFT), release(LEFT)]],
            ] {
                // Not even the few pixels the hand moved.
                assert_eq!(after(frames), [0.5; 3], "{with:?}");
            }
            // Pulled, a control follows any of them.
            let pulled: &[&[Event]] = &[&[press(LEFT)], &[moved(LEFT + UP), release(LEFT + UP)]];
            assert_shows(after(pulled), turned_by(34.0));
        }
    }
}
