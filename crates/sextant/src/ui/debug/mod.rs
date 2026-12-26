// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The debug page.

use eframe::egui;

use crate::app::App;

pub(crate) mod log;
pub(crate) mod tools;

/// Draws the page: the event log, and the tools on the right.
pub(crate) fn show(app: &mut App, ui: &mut egui::Ui) {
    egui::Panel::right("debug_tools")
        .resizable(true)
        .default_size(300.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                tools::show(app, ui);
            });
        });
    egui::CentralPanel::default().show(ui, |ui| {
        log::show(app, ui);
    });
}
