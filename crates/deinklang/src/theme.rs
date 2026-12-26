//! Colours, fonts and the style of the stock widgets.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
};

pub const BACKGROUND: Color32 = Color32::from_rgb(0x11, 0x13, 0x17);
/// Surface of the cards.
pub const PANEL: Color32 = Color32::from_rgb(0x19, 0x1C, 0x22);
/// Recessed areas inside a card (plot, meter tracks).
pub const WELL: Color32 = Color32::from_rgb(0x12, 0x14, 0x19);
/// Controls that sit on a card.
pub const RAISED: Color32 = Color32::from_rgb(0x24, 0x28, 0x31);
pub const RAISED_HOVER: Color32 = Color32::from_rgb(0x2E, 0x33, 0x3E);
pub const BORDER: Color32 = Color32::from_rgb(0x2A, 0x2E, 0x38);
pub const TEXT: Color32 = Color32::from_rgb(0xE9, 0xEB, 0xEF);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0xA3, 0xA9, 0xB5);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x69, 0x70, 0x7D);
/// The one colour that marks what the user has set.
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0xA3, 0x4D);
/// Levels and states: fine, getting loud, too loud or broken.
pub const GOOD: Color32 = Color32::from_rgb(0x48, 0xD5, 0x97);
pub const WARN: Color32 = Color32::from_rgb(0xF2, 0xC8, 0x4B);
pub const BAD: Color32 = Color32::from_rgb(0xF2, 0x5F, 0x5C);

const MEDIUM: &str = "inter-medium";
const SEMIBOLD: &str = "inter-semibold";

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// The colour with its opacity scaled by `alpha` (0..1).
pub fn fade(color: Color32, alpha: f32) -> Color32 {
    color.gamma_multiply(alpha)
}

/// Linear blend from `a` to `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

/// Sets up fonts and style; call once at startup.
pub fn install(ctx: &egui::Context) {
    // Inter alone. The fonts egui can bring along are left out of the build
    // (see Cargo.toml); characters Inter lacks come from the system's fonts.
    let mut fonts = FontDefinitions::empty();
    let faces: [(&str, &'static [u8]); 3] = [
        ("inter", include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        (MEDIUM, include_bytes!("../assets/fonts/Inter-Medium.ttf")),
        (
            SEMIBOLD,
            include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
        ),
    ];
    for (name, bytes) in faces {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    for (family, face) in [
        (FontFamily::Proportional, "inter"),
        // Nothing here is set in a monospaced face, but a family without a
        // font would show no text at all.
        (FontFamily::Monospace, "inter"),
        (FontFamily::Name(MEDIUM.into()), MEDIUM),
        (FontFamily::Name(SEMIBOLD.into()), SEMIBOLD),
    ] {
        fonts.families.insert(family, vec![face.to_owned()]);
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, regular(11.5)),
            (TextStyle::Body, regular(13.5)),
            (TextStyle::Button, medium(13.5)),
            (TextStyle::Heading, semibold(18.0)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();

        let spacing = &mut style.spacing;
        spacing.item_spacing = egui::vec2(8.0, 8.0);
        spacing.button_padding = egui::vec2(12.0, 6.0);
        spacing.interact_size.y = 30.0;
        spacing.menu_margin = egui::Margin::same(6);
        spacing.window_margin = egui::Margin::same(20);
        // A slim scroll bar that stays visible, so it is obvious where
        // there is more to see.
        spacing.scroll = egui::style::ScrollStyle {
            bar_width: 8.0,
            floating_width: 4.0,
            dormant_handle_opacity: 0.35,
            active_handle_opacity: 0.6,
            interact_handle_opacity: 0.9,
            ..egui::style::ScrollStyle::floating()
        };

        let visuals = &mut style.visuals;
        visuals.dark_mode = true;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = PANEL;
        visuals.window_stroke = Stroke::new(1.0, BORDER);
        visuals.window_corner_radius = CornerRadius::same(14);
        visuals.menu_corner_radius = CornerRadius::same(10);
        visuals.extreme_bg_color = WELL;
        visuals.faint_bg_color = RAISED;
        visuals.selection.bg_fill = fade(ACCENT, 0.28);
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        visuals.hyperlink_color = ACCENT;
        visuals.warn_fg_color = WARN;
        visuals.error_fg_color = BAD;

        let radius = CornerRadius::same(8);
        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_fill = PANEL;
        widgets.noninteractive.weak_bg_fill = PANEL;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
        widgets.noninteractive.corner_radius = radius;
        for (state, fill, text) in [
            (&mut widgets.inactive, RAISED, TEXT),
            (&mut widgets.hovered, RAISED_HOVER, TEXT),
            (&mut widgets.active, RAISED_HOVER, TEXT),
            (&mut widgets.open, RAISED_HOVER, TEXT),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, BORDER);
            state.fg_stroke = Stroke::new(1.0, text);
            state.corner_radius = radius;
            state.expansion = 0.0;
        }
    });
}
