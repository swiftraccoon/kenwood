// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The look of the window: its colors, its fonts and its spacing.
//!
//! Three colors have a meaning. [`LIVE`], amber, marks what is received, and
//! the page and the favorites that are chosen. [`TX`], red, marks audio that is
//! sent. [`OK`], green, marks a link and the level meters.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle, Vec2,
};

/// Background of the window.
pub(crate) const BG_WINDOW: Color32 = Color32::from_rgb(0x13, 0x14, 0x17);
/// Background of the strip at the bottom and of text fields.
pub(crate) const BG_INSET: Color32 = Color32::from_rgb(0x10, 0x11, 0x14);
/// Background of buttons.
pub(crate) const BG_CONTROL: Color32 = Color32::from_rgb(0x23, 0x25, 0x29);
/// Background of a button under the pointer.
pub(crate) const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(0x2A, 0x2C, 0x31);
/// Lines between parts of the window.
pub(crate) const HAIRLINE: Color32 = Color32::from_rgb(0x26, 0x27, 0x2C);
/// Outlines of buttons and popups.
pub(crate) const BORDER: Color32 = Color32::from_rgb(0x2F, 0x31, 0x37);
/// Headings, and callsigns that are not received now.
pub(crate) const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xE8, 0xE8, 0xEA);
/// Labels and details.
pub(crate) const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x9A, 0x9B, 0xA3);
/// Hints and times.
pub(crate) const TEXT_TERTIARY: Color32 = Color32::from_rgb(0x63, 0x66, 0x6E);
/// Amber: the station that is received, the page and the favorites that are
/// chosen.
pub(crate) const LIVE: Color32 = Color32::from_rgb(0xFF, 0xB3, 0x40);
/// Green: the dot of a link, the level meters.
pub(crate) const OK: Color32 = Color32::from_rgb(0x34, 0xC7, 0x59);
/// Red: audio is sent.
pub(crate) const TX: Color32 = Color32::from_rgb(0xFF, 0x45, 0x3A);
/// Light red: errors in the log and in the error strip.
pub(crate) const ERR: Color32 = Color32::from_rgb(0xFF, 0x5F, 0x57);
/// Background of the error strip: [`ERR`], mostly transparent.
pub(crate) fn err_strip_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(ERR.r(), ERR.g(), ERR.b(), 0x22)
}
/// Blue: events in the log, and links.
pub(crate) const INFO: Color32 = Color32::from_rgb(0x64, 0xA7, 0xFF);

/// Inter in medium weight, for headings.
pub(crate) fn family_medium() -> FontFamily {
    FontFamily::Name("inter-medium".into())
}

/// `JetBrains Mono` in medium weight, for the large callsign and the header.
pub(crate) fn family_mono_medium() -> FontFamily {
    FontFamily::Name("mono-medium".into())
}

/// Sets the fonts and the style of the program.
pub(crate) fn apply(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
    ctx.set_global_style(style());
}

/// The label of a part of the window, in small capitals: "HEARD".
pub(crate) fn section_label(text: &str) -> egui::RichText {
    egui::RichText::new(text.to_uppercase())
        .text_style(TextStyle::Small)
        .color(TEXT_TERTIARY)
}

/// A thin bar that is filled with `color` up to `fraction` of its width, from
/// 0 to 1.
pub(crate) fn level_meter(ui: &mut egui::Ui, fraction: f32, color: Color32) {
    let desired = Vec2::new(ui.available_width().max(40.0), 4.0);
    let (rect, _response) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let painter = ui.painter();
    let _track = painter.rect_filled(rect, CornerRadius::same(2), HAIRLINE);
    let mut fill = rect;
    fill.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    let _fill = painter.rect_filled(fill, CornerRadius::same(2), color);
}

/// `Inter` for text and `JetBrains Mono` for data. What they lack, such as
/// symbols, comes from the fonts of egui.
fn font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let prop_fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mono_fallback = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let faces: [(&str, &'static [u8]); 4] = [
        ("inter", include_bytes!("../assets/Inter-Regular.ttf")),
        ("inter-medium", include_bytes!("../assets/Inter-Medium.ttf")),
        (
            "jbmono",
            include_bytes!("../assets/JetBrainsMono-Regular.ttf"),
        ),
        (
            "jbmono-medium",
            include_bytes!("../assets/JetBrainsMono-Medium.ttf"),
        ),
    ];
    for (name, bytes) in faces {
        let _prev = fonts
            .font_data
            .insert((*name).to_owned(), FontData::from_static(bytes).into());
    }

    let stack = |first: &str, fallback: &[String]| -> Vec<String> {
        let mut v = vec![first.to_owned()];
        v.extend(fallback.iter().cloned());
        v
    };
    let _prev = fonts
        .families
        .insert(FontFamily::Proportional, stack("inter", &prop_fallback));
    let _prev = fonts
        .families
        .insert(FontFamily::Monospace, stack("jbmono", &mono_fallback));
    let _prev = fonts.families.insert(
        FontFamily::Name("inter-medium".into()),
        stack("inter-medium", &prop_fallback),
    );
    let _prev = fonts.families.insert(
        FontFamily::Name("mono-medium".into()),
        stack("jbmono-medium", &mono_fallback),
    );
    fonts
}

/// The dark style of egui with the colors, sizes and spacing of this program.
fn style() -> egui::Style {
    let mut style = egui::Style {
        visuals: egui::Visuals::dark(),
        ..egui::Style::default()
    };
    let v = &mut style.visuals;
    v.panel_fill = BG_WINDOW;
    v.window_fill = BG_WINDOW;
    v.extreme_bg_color = BG_INSET;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.window_corner_radius = CornerRadius::same(12);
    v.hyperlink_color = INFO;
    v.error_fg_color = ERR;
    v.warn_fg_color = LIVE;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0xFF, 0xB3, 0x40, 0x30);
    v.selection.stroke = Stroke::new(1.0_f32, LIVE);

    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    v.widgets.inactive.bg_fill = BG_CONTROL;
    v.widgets.inactive.weak_bg_fill = BG_CONTROL;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.hovered.bg_fill = BG_CONTROL_HOVER;
    v.widgets.hovered.weak_bg_fill = BG_CONTROL_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, TEXT_TERTIARY);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.active.bg_fill = BG_CONTROL_HOVER;
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.open.bg_fill = BG_CONTROL_HOVER;
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(8);
    }

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(14.0, 7.0);
    style.spacing.menu_margin = Margin::same(12);
    style.spacing.window_margin = Margin::same(16);

    let _prev = style
        .text_styles
        .insert(TextStyle::Body, FontId::new(12.0, FontFamily::Proportional));
    let _prev = style.text_styles.insert(
        TextStyle::Button,
        FontId::new(12.5, FontFamily::Proportional),
    );
    let _prev = style.text_styles.insert(
        TextStyle::Small,
        FontId::new(10.0, FontFamily::Proportional),
    );
    let _prev = style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(15.0, family_medium()));
    let _prev = style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.0, FontFamily::Monospace),
    );
    let _prev = style.text_styles.insert(
        TextStyle::Name("hero".into()),
        FontId::new(44.0, family_mono_medium()),
    );
    style
}

/// The text style of the large callsign.
pub(crate) fn hero_text_style() -> TextStyle {
    TextStyle::Name("hero".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_program_brings_its_four_fonts() {
        let fonts = font_definitions();
        for name in ["inter", "inter-medium", "jbmono", "jbmono-medium"] {
            assert!(fonts.font_data.contains_key(name), "{name} is missing");
        }
    }

    #[test]
    fn each_family_begins_with_a_font_of_the_program() -> TestResult {
        let fonts = font_definitions();
        let first = |family: &FontFamily| -> Result<String, String> {
            fonts
                .families
                .get(family)
                .and_then(|list| list.first().cloned())
                .ok_or_else(|| format!("{family:?} is missing"))
        };
        assert_eq!(first(&FontFamily::Proportional)?, "inter");
        assert_eq!(first(&FontFamily::Monospace)?, "jbmono");
        assert_eq!(first(&family_medium())?, "inter-medium");
        assert_eq!(first(&family_mono_medium())?, "jbmono-medium");
        Ok(())
    }

    #[test]
    fn the_style_has_the_colors_of_the_program() {
        let style = style();
        assert_eq!(style.visuals.panel_fill, BG_WINDOW);
        assert_eq!(style.visuals.extreme_bg_color, BG_INSET);
    }
}
