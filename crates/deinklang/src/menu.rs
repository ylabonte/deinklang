//! The settings behind the gear at the end of the top bar: what is set
//! once, if ever, and is no part of the sound.
//!
//! The menu stays open while something is chosen in it, so that the mark is
//! seen to move and a second setting takes no second way there. Escape, a
//! click anywhere else and the gear itself close it.
//!
//! Without a service nothing can be set. Where there are logs the menu opens
//! all the same, for the way to them, and what sets something is dimmed.

use deinklang_service::config::OnClose;
use deinklang_service::proto::Delivery;
use deinklang_text::{Language, Message, Preference, Texts};
use eframe::egui::{self, PopupCloseBehavior, Sense, Ui, vec2};

use crate::app::App;
use crate::attach::Press;
use crate::native::Logs;
use crate::{theme, widgets};

/// How wide the entries are. The sentences below some of them take no more
/// than two lines at this width.
const WIDTH: f32 = 308.0;

/// The gear, and the settings if it was clicked.
pub fn settings(app: &mut App, ui: &mut Ui) {
    let texts = app.texts;
    let gear = widgets::gear(ui, &texts.say(Message::Settings));
    egui::Popup::menu(&gear)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(4.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        // The theme's look, not the tight rows of a menu.
        .style(egui::style::StyleModifier::default())
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            // A menu is a surface of its own: that the gear can be used says
            // nothing about what is in here.
            ui.scope(|ui| {
                app.withhold(ui);
                languages(app, ui, texts);
            });
            // Without an icon in the tray, what a window started ends with
            // it, whatever is set. The choice would then only be about a
            // service that somebody started to stay, and "keep running"
            // would promise an icon that is not there. So it is offered
            // only with one. Until then the file has it (README, "What
            // closing the window does").
            if app.tray {
                rule(ui);
                ui.scope(|ui| {
                    app.withhold(ui);
                    closing(app, ui, texts);
                });
            }
            if let Some(logs) = &app.logs {
                rule(ui);
                log_folder(logs, ui, texts);
            }
            if let Some(name) = app.removal() {
                rule(ui);
                removal(app, ui, &texts.say(name));
            }
        });
}

fn languages(app: &mut App, ui: &mut Ui, texts: Texts) {
    let about = texts.say(Message::LanguageSetting);
    heading(ui, &about);
    // What the system chooses, so that its entry says what it stands for
    // while another language is set.
    let system = texts.say(name_of(app.language_of_the_system()));
    for preference in Preference::all() {
        let name = match preference.language() {
            None => texts.say(Message::SystemLanguage { language: &system }),
            Some(language) => texts.say(name_of(language)),
        };
        let choice = widgets::Choice {
            about: &about,
            name: &name,
            detail: None,
            chosen: app.config.language == preference,
        };
        if widgets::choice(ui, WIDTH, &choice).clicked() {
            app.config.language = preference;
        }
    }
}

fn closing(app: &mut App, ui: &mut Ui, texts: Texts) {
    let about = texts.say(Message::OnCloseSetting);
    heading(ui, &about);
    // What others hear then depends on where they get the voice from.
    let without = match app.delivery {
        Delivery::Virtual { .. } => Message::OnCloseQuitVirtual,
        Delivery::Direct => Message::OnCloseQuitInPlace,
    };
    for (on_close, name, detail) in [
        (
            OnClose::Background,
            Message::OnCloseBackground,
            Message::OnCloseBackgroundAbout,
        ),
        (OnClose::Quit, Message::OnCloseQuit, without),
    ] {
        let choice = widgets::Choice {
            about: &about,
            name: &texts.say(name),
            detail: Some(&texts.say(detail)),
            chosen: app.config.on_close == on_close,
        };
        if widgets::choice(ui, WIDTH, &choice).clicked() {
            app.config.on_close = on_close;
        }
    }
}

/// The way to the logs, for a report about a problem.
fn log_folder(logs: &Logs, ui: &mut Ui, texts: Texts) {
    let entry = widgets::folder_entry(ui, WIDTH, &texts.say(Message::OpenLogFolder));
    if entry.clicked() {
        // Should the system not show it, the banner says so.
        logs.open(ui.ctx());
        ui.close();
    }
    entry.on_hover_text(logs.folder().display().to_string());
}

/// The way to take the processing off the microphone. What it means is asked
/// before anything happens.
fn removal(app: &mut App, ui: &mut Ui, name: &str) {
    if widgets::removal_entry(ui, WIDTH, name).clicked() {
        ui.close();
        app.press(ui.ctx(), Press::Remove);
    }
}

/// Names the entries below it. Brighter than the captions of the cards:
/// what is chosen here is only clear with it, also while it is dimmed.
fn heading(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, 26.0), Sense::hover());
    let left = rect.left_center() + vec2(widgets::ENTRY_PADDING, 0.0);
    widgets::caption_in(ui, left, egui::Align2::LEFT_CENTER, text, theme::TEXT_DIM);
}

/// Sets what follows apart from what came before.
fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, 11.0), Sense::hover());
    let stroke = egui::Stroke::new(1.0, theme::BORDER);
    ui.painter()
        .hline(rect.x_range().shrink(4.0), rect.center().y, stroke);
}

/// What a language is called in the list of languages: each in its own
/// words, whoever reads.
const fn name_of(language: Language) -> Message<'static> {
    match language {
        Language::En => Message::English,
        Language::De => Message::German,
    }
}
