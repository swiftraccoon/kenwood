// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The strip at the bottom: transmit, level, text and position.

use eframe::egui;

use crate::app::App;
use crate::session::ConnStatus;
use crate::theme;
use crate::ui::Overlay;

/// Draws the strip, and the form of the position while it is open.
pub(crate) fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        transmit_button(app, ui);
        ui.label(
            egui::RichText::new("hold\nSPACE")
                .text_style(egui::TextStyle::Small)
                .color(theme::TEXT_TERTIARY),
        );
        ui.add_space(8.0);
        ui.label(theme::section_label("mic"));
        // For the text and the button of the position on the right.
        let reserved = 340.0;
        let meter_width = (ui.available_width() - reserved).max(60.0);
        ui.scope(|ui| {
            ui.set_max_width(meter_width);
            theme::level_meter(ui, app.audio_state.tx_level, theme::OK);
        });
        msg_field(app, ui);
        beacon_toggle(app, ui);
    });
    beacon_popup(app, ui);
}

/// The button that begins a transmission, and ends one that the space bar does
/// not hold. It is red while audio is sent, and needs a link.
fn transmit_button(app: &mut App, ui: &mut egui::Ui) {
    let connected = matches!(app.status, ConnStatus::Connected { .. });
    let (label, fill) = if app.active_tx {
        ("TX ACTIVE", theme::TX)
    } else {
        ("TRANSMIT", theme::BG_CONTROL)
    };
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .font(egui::FontId::new(12.5, theme::family_medium()))
            .color(theme::TEXT_PRIMARY),
    )
    .fill(fill)
    .min_size(egui::vec2(150.0, 36.0));
    if ui.add_enabled(connected, btn).clicked() {
        app.click_transmit();
    }
}

/// The text to transmit.
fn msg_field(app: &mut App, ui: &mut egui::Ui) {
    ui.label(theme::section_label("msg"));
    let resp = ui.add(
        egui::TextEdit::singleline(&mut app.tx_slow_text)
            .hint_text("at most 20 characters")
            .desired_width(160.0)
            .font(egui::TextStyle::Monospace),
    );
    if resp.changed() {
        app.push_slow_data();
    }
}

/// The button that opens the form of the position. It tells whether the
/// position is sent.
fn beacon_toggle(app: &mut App, ui: &mut egui::Ui) {
    let label = if app.tx_gps.enabled {
        "⌖ BEACON ON"
    } else {
        "⌖ BEACON OFF"
    };
    let color = if app.tx_gps.enabled {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_TERTIARY
    };
    if ui
        .button(
            egui::RichText::new(label)
                .text_style(egui::TextStyle::Small)
                .color(color),
        )
        .clicked()
    {
        app.overlay = if app.overlay == Overlay::Beacon {
            Overlay::None
        } else {
            Overlay::Beacon
        };
    }
}

/// The form of the position to transmit.
fn beacon_popup(app: &mut App, ui: &egui::Ui) {
    if app.overlay != Overlay::Beacon {
        return;
    }
    let mut changed = false;
    let _window = egui::Window::new("beacon_form")
        .title_bar(false)
        .resizable(false)
        .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -56.0])
        .show(ui.ctx(), |ui| {
            ui.label(theme::section_label("gps beacon"));
            changed |= ui
                .checkbox(&mut app.tx_gps.enabled, "Beacon my position")
                .changed();
            egui::Grid::new("beacon_grid")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Latitude");
                    changed |= ui.text_edit_singleline(&mut app.tx_gps.lat).changed();
                    ui.end_row();
                    ui.label("Longitude");
                    changed |= ui.text_edit_singleline(&mut app.tx_gps.lon).changed();
                    ui.end_row();
                    ui.label("Symbol");
                    changed |= ui.text_edit_singleline(&mut app.tx_gps.symbol).changed();
                    ui.end_row();
                    ui.label("Comment");
                    changed |= ui.text_edit_singleline(&mut app.tx_gps.comment).changed();
                    ui.end_row();
                });
            if ui.button("Done").clicked() {
                app.overlay = Overlay::None;
            }
        });
    if changed {
        app.push_slow_data();
    }
}
