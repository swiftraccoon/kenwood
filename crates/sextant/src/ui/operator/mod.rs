// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The page of the operator.

pub(crate) mod connect_sheet;
pub(crate) mod heard;
pub(crate) mod hero;
pub(crate) mod tx_strip;

use eframe::egui;

use crate::app::App;

/// Draws the station that is heard now, and the list of the others on its
/// right.
///
/// Both get the full height, because a row of egui is only as high as a button
/// at first, and the list could show no more than that.
pub(crate) fn show_deck(app: &mut App, ui: &mut egui::Ui) {
    let hero_width = ui.available_width() * 0.55;
    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(hero_width, height),
            egui::Layout::top_down(egui::Align::Center),
            |ui| hero::show(app, ui),
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| heard::show(app, ui),
        );
    });
}
