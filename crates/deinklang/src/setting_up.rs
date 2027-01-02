//! What setting a microphone up looks like: the card of the first start, and the
//! dialog around everything the setup does. What they say and offer is decided in
//! [`attach`](crate::attach).

use deinklang_engine::InputDevice;
use deinklang_engine::identity::NAME;
use deinklang_service::attach::Warning;
use deinklang_service::attach::offer::Remedy;
use deinklang_text::{Amount, Message, Texts, Unit};
use eframe::egui::{
    self, Align2, Color32, FontId, Rect, RichText, ScrollArea, Sense, Ui, pos2, vec2,
};

use crate::app::{App, Level, place};
use crate::attach::{Line, Listed, Press, SettingUp, Tone, label_of};
use crate::explain;
use crate::panels::{body, buttons_with_keyboard, hint, live_level, title};
use crate::widgets::{self, ButtonKind, Choice};
use crate::{panels, theme};

/// How wide the card's contents are at the most, and how high.
const SIZE: egui::Vec2 = vec2(816.0, 432.0);
/// Between the contents and the edge of the card, at the least.
const MARGIN: egui::Vec2 = vec2(30.0, 20.0);
const BETWEEN_COLUMNS: f32 = 44.0;
/// The room for the caption of a column.
const CAPTION: f32 = 26.0;
/// How many microphones are on display at once. The list scrolls then, and the
/// card does not.
const MOST_ROWS: usize = 4;
/// The same in the dialog, which says more around the list.
const MOST_ROWS_IN_DIALOG: usize = 3;

fn words(ui: &mut Ui, text: String, size: f32, color: Color32) {
    ui.label(RichText::new(text).font(theme::regular(size)).color(color));
}

/// What stands in place of everything that works on the voice while no
/// microphone is set up: the choice of one, and what setting it up costs. So the
/// card is the only page that is read before the first job.
pub fn card(app: &mut App, ui: &mut Ui) {
    let rect = ui.max_rect();
    widgets::card(ui, rect);
    let texts = app.texts;
    let part_missing = |it: &SettingUp| it.warning() == Some(Warning::PartMissing);
    let Some(setting_up) = app.setting_up.as_ref().filter(|it| !part_missing(it)) else {
        return without_the_setup(ui, rect, texts);
    };

    let content = Rect::from_center_size(rect.center(), SIZE.min(rect.size() - 2.0 * MARGIN));
    let mut pressed = None;
    place(ui, content, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        heading(ui, texts.say(Message::SetUpTitle));
        let about = texts.say(Message::SetUpAbout { name: NAME });
        words(ui, about, 13.5, theme::TEXT_DIM);
        if setting_up.warning() == Some(Warning::BlocksUnsigned) {
            ui.add_space(6.0);
            let warning = texts.say(Message::SetUpBlocksUnsigned { name: NAME });
            hint(ui, theme::WARN, &warning);
        }
        ui.add_space(8.0);
        let below = Rect::from_min_max(pos2(content.left(), ui.cursor().top()), content.max);
        let width = (content.width() - BETWEEN_COLUMNS) / 2.0;
        let left = Rect::from_min_max(below.min, pos2(below.left() + width, below.bottom()));
        let right = Rect::from_min_max(pos2(below.right() - width, below.top()), below.max);
        pressed = microphones(ui, left, setting_up, texts);
        before_you_start(ui, right, texts);
        // Without a microphone there is nothing to press it for.
        let text = texts.say(setting_up.label(&Press::SetUp));
        let size = vec2(widgets::button_width(ui, &text).max(150.0), 38.0);
        let button = Rect::from_min_size(right.max - size, size);
        let clicked = place(ui, button, |ui| {
            if setting_up.chosen().is_none() {
                ui.disable();
            }
            widgets::button(ui, button, &text, ButtonKind::Primary).clicked()
        });
        if clicked {
            pressed = Some(Press::SetUp);
        }
    });
    if let Some(press) = pressed {
        app.press(ui.ctx(), press);
    }
}

fn heading(ui: &mut Ui, text: String) {
    let font = theme::semibold(22.0);
    ui.label(RichText::new(text).font(font).color(theme::TEXT));
}

/// The card where the program was started without the setup next to it.
fn without_the_setup(ui: &mut Ui, rect: Rect, texts: Texts) {
    let content = Rect::from_center_size(rect.center(), vec2(520.0, 120.0));
    place(ui, content, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        heading(ui, texts.say(Message::SetUpUnpackTitle));
        let setup = explain::SETUP_FILE;
        let unpack = Message::SetUpUnpack { name: NAME, setup };
        words(ui, texts.say(unpack), 13.5, theme::TEXT_DIM);
    });
}

fn caption(ui: &Ui, column: Rect, text: &str) {
    widgets::caption_in(ui, column.min, Align2::LEFT_TOP, text, theme::TEXT_DIM);
}

/// What a microphone is called, and what it is on: Windows puts the second in
/// brackets behind the first, and there it stands apart.
pub fn name_and_device(microphone: &InputDevice) -> (&str, Option<&str>) {
    let name = microphone.name.trim();
    let device = || {
        let within = name.strip_suffix(')')?;
        // The bracket that belongs to the last one: the device may have some of
        // its own.
        let mut open = 1;
        let (at, _) = within.char_indices().rev().find(|(_, c)| {
            open += match c {
                ')' => 1,
                '(' => -1,
                _ => 0,
            };
            open == 0
        })?;
        let (name, device) = (within[..at].trim(), within[at + 1..].trim());
        (!name.is_empty() && !device.is_empty()).then_some((name, Some(device)))
    };
    device().unwrap_or((name, None))
}

/// The microphones there are, in `column`.
fn microphones(ui: &mut Ui, column: Rect, it: &SettingUp, texts: Texts) -> Option<Press> {
    let about = texts.say(Message::SetUpWhich);
    caption(ui, column, &about);
    let top = pos2(column.left(), column.top() + CAPTION);
    if it.microphones().is_empty() {
        return no_microphone(ui, Rect::from_min_max(top, column.max), texts);
    }

    let note = ui.painter().layout(
        texts.say(Message::SetUpPick { name: NAME }),
        theme::regular(12.5),
        theme::TEXT_DIM,
        column.width(),
    );
    let row = widgets::TILE_HEIGHT + widgets::TILE_GAP;
    let room = column.bottom() - top.y - note.size().y - 6.0;
    let fit = (room / row).floor().max(1.0) as usize;
    let listed = Listed {
        there: it.microphones().to_vec(),
        chosen: it.chosen().map(|it| it.id.clone()),
        default: it.default().map(str::to_owned),
    };
    let size = vec2(column.width(), list_height(&listed, MOST_ROWS.min(fit)));
    let area = Rect::from_min_size(top, size);
    let pressed = list(ui, area, "microphones", &listed, texts);
    let below = pos2(column.left(), area.bottom() + 10.0);
    ui.painter().galley(below, note, theme::TEXT_DIM);
    pressed
}

/// How high a [`list`] is that has no more than `rows` on display at once.
fn list_height(listed: &Listed, rows: usize) -> f32 {
    let row = widgets::TILE_HEIGHT + widgets::TILE_GAP;
    listed.there.len().min(rows) as f32 * row - widgets::TILE_GAP
}

/// The microphones to choose one from, in `area`. They scroll if it is not high
/// enough for all. `salt` tells this list from others.
fn list(
    ui: &mut Ui,
    area: Rect,
    salt: impl egui::AsIdSalt,
    listed: &Listed,
    texts: Texts,
) -> Option<Press> {
    let about = texts.say(Message::SetUpWhich);
    let all = listed.there.len();
    let mut pressed = None;
    place(ui, area, |ui| {
        ScrollArea::vertical()
            .id_salt(salt)
            .max_height(area.height())
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = widgets::TILE_GAP;
                let moved = is_new(ui, &(listed.chosen.clone(), all));
                // Room for the scroll bar.
                let scrolls = list_height(listed, all) > area.height() + 0.5;
                let bar = if scrolls { 14.0 } else { 0.0 };
                let badge = texts.say(Message::SetUpDefault);
                for microphone in &listed.there {
                    let (name, detail) = name_and_device(microphone);
                    let choice = Choice {
                        about: &about,
                        name,
                        detail,
                        chosen: listed.chosen.as_ref() == Some(&microphone.id),
                    };
                    let default = listed.default.as_ref() == Some(&microphone.id);
                    let badge = default.then_some(badge.as_str());
                    let tile = widgets::tile(ui, area.width() - bar, &choice, badge);
                    // The mark is what the button goes by. It can be on one
                    // further down from the beginning, or go there by itself.
                    if tile.gained_focus() || (moved && choice.chosen) {
                        tile.scroll_to_me(None);
                    }
                    if tile.clicked() {
                        pressed = Some(Press::Pick(microphone.id.clone()));
                    }
                }
            });
    });
    pressed
}

/// Whether `now` is not what this was asked with in the frame before.
fn is_new<T: Clone + PartialEq + Send + Sync + 'static>(ui: &Ui, now: &T) -> bool {
    let id = ui.scope_id().with("before");
    ui.data_mut(|data| {
        let before = data.get_temp::<T>(id);
        data.insert_temp(id, now.clone());
        before.as_ref() != Some(now)
    })
}

/// In place of the list while it is empty. A new microphone turns up by itself.
fn no_microphone(ui: &mut Ui, area: Rect, texts: Texts) -> Option<Press> {
    let mut pressed = None;
    place(ui, area, |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        hint(ui, theme::WARN, &texts.say(Message::SetUpNoMicrophone));
        let text = texts.say(label_of(Remedy::SoundSettings));
        let size = vec2(widgets::button_width(ui, &text), 32.0);
        let (button, _) = ui.allocate_exact_size(size, Sense::hover());
        if widgets::button(ui, button, &text, ButtonKind::Secondary).clicked() {
            pressed = Some(Press::Remedy(Remedy::SoundSettings));
        }
    });
    pressed
}

/// What to know and to do first, in `column`.
fn before_you_start(ui: &mut Ui, column: Rect, texts: Texts) {
    /// Where the points begin, behind their numbers.
    const INDENT: f32 = 38.0;
    const RADIUS: f32 = 12.0;
    caption(ui, column, &texts.say(Message::SetUpBefore));
    let setup = explain::SETUP_FILE;
    let points = [
        Message::SetUpBeforeCalls,
        Message::SetUpBeforeAsking { name: NAME, setup },
        Message::SetUpBeforeTime,
    ];
    let mut top = column.top() + CAPTION;
    for (index, point) in points.into_iter().enumerate() {
        let badge = pos2(column.left() + RADIUS, top + RADIUS);
        let ground = theme::fade(theme::ACCENT, 0.16);
        ui.painter().circle_filled(badge, RADIUS, ground);
        ui.painter().text(
            badge,
            Align2::CENTER_CENTER,
            texts.amount(Amount::new(index as f32 + 1.0, 0, Unit::None)),
            theme::semibold(12.5),
            theme::ACCENT,
        );
        let step = Rect::from_min_max(pos2(column.left() + INDENT, top + 4.0), column.max);
        let text = place(ui, step, |ui| {
            let text = RichText::new(texts.say(point)).font(theme::regular(13.0));
            ui.label(text.color(theme::TEXT)).rect
        });
        top = text.bottom().max(top + 2.0 * RADIUS) + 10.0;
    }
}

/// The dialog around everything the setup does, if there is a page of it.
pub fn dialog(app: &mut App, ctx: &egui::Context) {
    let Some(view) = app.page() else {
        return;
    };
    let texts = app.texts;
    let input = app.meters.input;
    let not_shown = app.not_shown();
    // A page gets the keyboard when it comes up, and not again.
    let known = egui::Id::unique("page of setting up");
    let new = ctx.data_mut(|data| {
        let last = data.get_temp::<u64>(known);
        data.insert_temp(known, view.page);
        last != Some(view.page)
    });
    let mut pressed = None;
    let put_away = panels::dialog("setting up", ctx, |ui| {
        title(ui, &view.title);
        for line in &view.lines {
            let press = draw_line(ui, line, view.page, &input, texts);
            pressed = pressed.take().or(press);
        }
        // The banner is out of sight behind this.
        if let Some(words) = &not_shown {
            hint(ui, theme::BAD, words);
        }
        if !view.buttons.is_empty() {
            ui.add_space(8.0);
            let buttons = view.buttons.into_iter();
            let buttons = buttons.map(|it| (it.label, it.press, it.enabled)).collect();
            pressed = buttons_with_keyboard(ui, buttons, new).or(pressed.take());
        }
    });
    // While a setup works, this comes to nothing like any other press.
    if put_away && pressed.is_none() {
        pressed = Some(Press::Close);
    }
    if let Some(press) = pressed {
        app.press(ctx, press);
    }
}

/// Draws a line of the page with that number, and says what was pressed on it.
fn draw_line(ui: &mut Ui, line: &Line, page: u64, input: &Level, texts: Texts) -> Option<Press> {
    let label = |ui: &mut Ui, text: &str, font: FontId, color: Color32| {
        ui.label(RichText::new(text).font(font).color(color));
    };
    match line {
        Line::Words(text) => body(ui, text),
        Line::Stage(text) => label(ui, text, theme::medium(14.0), theme::TEXT),
        Line::Aside(text) => label(ui, text, theme::regular(12.0), theme::TEXT_DIM),
        Line::Note(Tone::Careful, text) => hint(ui, theme::WARN, text),
        Line::Note(Tone::Wrong, text) => hint(ui, theme::BAD, text),
        Line::Moving(way) => {
            let size = vec2(ui.available_width(), 6.0);
            let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
            widgets::wandering_bar(ui, bar, *way, theme::ACCENT);
        }
        Line::Level => live_level(ui, &texts.say(Message::Microphone), input),
        Line::Microphones(listed) => {
            let height = list_height(listed, MOST_ROWS_IN_DIALOG);
            let size = vec2(ui.available_width(), height);
            let (area, _) = ui.allocate_exact_size(size, Sense::hover());
            // With the page, so that one that comes up begins at the top.
            return list(ui, area, ("microphones", page), listed, texts);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_microphone_is_on_stands_apart_from_its_name() {
        for (whole, name, device) in [
            (
                "Mikrofon (Scarlett 2i2 USB)",
                "Mikrofon",
                Some("Scarlett 2i2 USB"),
            ),
            (
                "Headset (2- Cloud (III) Wireless)",
                "Headset",
                Some("2- Cloud (III) Wireless"),
            ),
            ("Line (A) in (B)", "Line (A) in", Some("B")),
            ("Webcam", "Webcam", None),
            ("(Scarlett)", "(Scarlett)", None),
            ("Mic ()", "Mic ()", None),
            ("Mic (open", "Mic (open", None),
            ("", "", None),
        ] {
            let microphone = InputDevice {
                id: String::new(),
                name: whole.to_owned(),
            };
            assert_eq!(name_and_device(&microphone), (name, device), "{whole}");
        }
    }
}
