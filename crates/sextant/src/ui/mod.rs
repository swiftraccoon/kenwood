// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

#![expect(
    unused_results,
    reason = "nearly every function of egui that draws something returns a `Response`, which is needed only for buttons and fields"
)]

//! What the window looks like.
//!
//! Each function draws a part of the window from the state in [`App`], and
//! calls a method of it when the user clicks something. None of them waits for
//! a file or the network.
//!
//! There are two pages, [`operator`] and [`debug`], below the same header and
//! error strip. At most one [`Overlay`] is open above them.

use dstar_gateway_core::types::Module;
use eframe::egui;

use crate::app::App;
use crate::session::ConnStatus;

pub(crate) mod debug;
pub(crate) mod format;
pub(crate) mod operator;
pub(crate) mod settings_popup;

/// The page that the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Page {
    /// Who is heard, and the button to transmit.
    #[default]
    Operator,
    /// The event log, audio and WAV files.
    Debug,
}

/// What is open above the page. Opening one closes the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Overlay {
    #[default]
    None,
    /// The reflectors to choose from.
    ConnectSheet {
        /// Put the cursor into the search field, once.
        focus_search: bool,
    },
    /// The settings.
    Settings,
    /// The form of the position to transmit.
    Beacon,
}

/// The dot that tells whether there is a link.
fn link_dot(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _resp) = ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
    let _shape = ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// Draws the header: the reflector and the state of the link on the left, and
/// the end of the link, the pages, the callsign and the settings on the right.
pub(crate) fn header(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let connected = matches!(app.status, ConnStatus::Connected { .. });
        let identity = if app.reflector_callsign.trim().is_empty() {
            "Choose reflector…".to_owned()
        } else {
            format!(
                "{} {}",
                app.reflector_callsign.trim().to_uppercase(),
                app.reflector_module
            )
        };
        let identity_btn = egui::Button::new(
            egui::RichText::new(identity)
                .font(egui::FontId::new(15.0, crate::theme::family_mono_medium()))
                .color(crate::theme::TEXT_PRIMARY),
        )
        .fill(egui::Color32::TRANSPARENT);
        if ui
            .add(identity_btn)
            .on_hover_text("Choose a reflector")
            .clicked()
        {
            app.overlay = Overlay::ConnectSheet { focus_search: true };
        }
        ui.label(
            egui::RichText::new(format!("{:?}", app.protocol).to_uppercase())
                .text_style(egui::TextStyle::Small)
                .color(crate::theme::TEXT_TERTIARY),
        );

        ui.add_space(12.0);
        let dot = if connected {
            crate::theme::OK
        } else {
            crate::theme::TEXT_TERTIARY
        };
        link_dot(ui, dot);
        let heard = app
            .link_last_heard_secs
            .map_or_else(String::new, |s| format!(" · heard {s:.0}s ago"));
        ui.label(
            egui::RichText::new(format!("{}{heard}", app.status).to_uppercase())
                .text_style(egui::TextStyle::Small)
                .color(crate::theme::TEXT_SECONDARY),
        );
        if app.active_tx {
            ui.label(
                egui::RichText::new("● TX ACTIVE")
                    .text_style(egui::TextStyle::Small)
                    .color(crate::theme::TX),
            );
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("⚙").on_hover_text("Settings").clicked() {
                app.overlay = if app.overlay == Overlay::Settings {
                    Overlay::None
                } else {
                    Overlay::Settings
                };
            }
            mycall_indicator(app, ui);
            page_toggle(app, ui, Page::Debug, "DEBUG");
            page_toggle(app, ui, Page::Operator, "OPERATOR");
            if let Some(word) = end_link_word(&app.status)
                && ui.button(word).clicked()
            {
                app.try_disconnect();
            }
        });
    });
}

/// What the button says that ends the link, or the attempts to make one. `None`
/// if there is nothing to end.
const fn end_link_word(status: &ConnStatus) -> Option<&'static str> {
    match status {
        ConnStatus::Connecting { .. } => Some("Cancel"),
        ConnStatus::Connected { .. } => Some("Unlink"),
        ConnStatus::Disconnected | ConnStatus::Disconnecting => None,
    }
}

/// The own callsign, which a click opens in the settings. It is always there,
/// since reflectors and the login server get to know it.
fn mycall_indicator(app: &mut App, ui: &mut egui::Ui) {
    let mycall = app.callsign.trim().to_uppercase();
    let (text, color) = if mycall.is_empty() {
        ("SET CALLSIGN".to_owned(), crate::theme::ERR)
    } else {
        (mycall, crate::theme::TEXT_TERTIARY)
    };
    let btn = egui::Button::new(
        egui::RichText::new(text)
            .font(egui::FontId::new(12.0, egui::FontFamily::Monospace))
            .color(color),
    )
    .fill(egui::Color32::TRANSPARENT);
    if ui
        .add(btn)
        .on_hover_text("Operator callsign, click to edit")
        .clicked()
    {
        app.overlay = Overlay::Settings;
    }
}

/// The button of a page. That of the present page has an amber line.
fn page_toggle(app: &mut App, ui: &mut egui::Ui, page: Page, label: &str) {
    let selected = app.page == page;
    let color = if selected {
        crate::theme::TEXT_PRIMARY
    } else {
        crate::theme::TEXT_TERTIARY
    };
    let text = egui::RichText::new(label)
        .text_style(egui::TextStyle::Small)
        .color(color);
    let resp = ui.selectable_label(false, text);
    if selected {
        let underline = egui::Rect::from_min_max(
            egui::pos2(resp.rect.left(), resp.rect.bottom()),
            egui::pos2(resp.rect.right(), resp.rect.bottom() + 2.0),
        );
        let _shape = ui.painter().rect_filled(underline, 0.0, crate::theme::LIVE);
    }
    if resp.clicked() {
        app.page = page;
    }
}

/// Draws the last error below the header, until the user closes it.
pub(crate) fn error_strip(app: &mut App, ui: &mut egui::Ui) {
    let Some(err) = app.last_error.clone() else {
        return;
    };
    egui::Frame::NONE
        .fill(crate::theme::err_strip_bg())
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(crate::theme::ERR, &err);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✕").on_hover_text("Dismiss").clicked() {
                        app.last_error = None;
                    }
                });
            });
        });
}

/// A list to choose a module from, A to E.
pub(crate) fn module_picker(ui: &mut egui::Ui, id: &str, value: &mut Module) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.to_string())
        .show_ui(ui, |ui| {
            for module in [Module::A, Module::B, Module::C, Module::D, Module::E] {
                let _unused = ui.selectable_value(value, module, module.to_string());
            }
        });
}
