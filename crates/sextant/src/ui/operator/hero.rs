// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The large display: who is heard now.

use std::fmt::Write as _;

use eframe::egui;

use crate::app::App;
use crate::session::ConnStatus;
use crate::theme;
use crate::ui::Overlay;
use crate::ui::format::elapsed_mmss;

/// What the large display shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeroState {
    /// There is no link.
    NotLinked,
    /// There is a link, and nobody is heard.
    Listening,
    /// Somebody is heard.
    Receiving,
    /// Audio of the microphone or of a file is sent.
    Transmitting,
}

/// What to show. The own transmission goes before a received one.
const fn derive_state(connected: bool, active_tx: bool, rx_active: bool) -> HeroState {
    if !connected {
        HeroState::NotLinked
    } else if active_tx {
        HeroState::Transmitting
    } else if rx_active {
        HeroState::Receiving
    } else {
        HeroState::Listening
    }
}

/// Draws the display.
pub(crate) fn show(app: &mut App, ui: &mut egui::Ui) {
    let connected = matches!(app.status, ConnStatus::Connected { .. });
    let state = derive_state(connected, app.active_tx, app.rx_active_since.is_some());
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.18);
        match state {
            HeroState::NotLinked => not_linked(app, ui),
            HeroState::Listening => listening(app, ui),
            HeroState::Receiving => receiving(app, ui),
            HeroState::Transmitting => transmitting(app, ui),
        }
    });
}

/// A callsign in the largest letters of the window.
fn big_callsign(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.label(
        egui::RichText::new(text)
            .text_style(theme::hero_text_style())
            .color(color),
    );
}

/// Without a link: a button for the reflectors, and one for each of the first
/// four favorites.
fn not_linked(app: &mut App, ui: &mut egui::Ui) {
    ui.label(theme::section_label("not linked"));
    ui.add_space(8.0);
    ui.label(egui::RichText::new("Choose a reflector to begin").color(theme::TEXT_SECONDARY));
    ui.add_space(8.0);
    if ui.button("⌕ Open directory").clicked() {
        app.overlay = Overlay::ConnectSheet { focus_search: true };
    }
    if !app.favorites.is_empty() {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for saved in app.favorites.clone().iter().take(4) {
                let chip = format!("★ {} {}", saved.callsign(), saved.module().as_char());
                if ui
                    .button(egui::RichText::new(chip).color(theme::LIVE))
                    .clicked()
                {
                    app.apply_saved_host(saved);
                    app.try_connect();
                }
            }
        });
    }
}

/// While nobody is heard: a line that slowly gets brighter and darker, and the
/// last station.
fn listening(app: &App, ui: &mut egui::Ui) {
    ui.label(theme::section_label("listening"));
    // Every six seconds.
    let t = ui.input(|i| i.time);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a brightness from 0 to 1 needs no more precision than f32 has"
    )]
    let phase = (t * std::f64::consts::TAU / 6.0).sin().mul_add(0.5, 0.5) as f32;
    let alpha = phase.mul_add(0.30, 0.25);
    big_callsign(ui, "──", theme::TEXT_TERTIARY.gamma_multiply(alpha + 0.4));
    if let Some(station) = app.heard.recent().first() {
        let ago =
            crate::ui::format::relative_time(crate::ui::format::secs_since(station.last_heard));
        ui.label(
            egui::RichText::new(format!("last: {} · {ago} ago", station.callsign))
                .text_style(egui::TextStyle::Small)
                .color(theme::TEXT_TERTIARY),
        );
    }
}

/// While somebody is heard: callsign, header, text, position, time, lost frames
/// and level.
fn receiving(app: &App, ui: &mut egui::Ui) {
    ui.label(theme::section_label("now receiving"));
    let callsign = app.current_rx_callsign.as_deref().unwrap_or("unknown");
    let resp = ui
        .add(
            egui::Label::new(
                egui::RichText::new(callsign)
                    .text_style(theme::hero_text_style())
                    .color(theme::LIVE),
            )
            .sense(egui::Sense::click()),
        )
        .on_hover_text("Open on QRZ");
    if resp.clicked() {
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab(crate::ui::format::qrz_url(callsign)));
    }
    route_line(app, ui);
    if let Some(message) = &app.last_slow_data {
        ui.label(egui::RichText::new(format!("“{message}”")).color(theme::TEXT_SECONDARY));
    }
    position_line(app, ui);
    ui.add_space(6.0);
    if let Some(since) = app.rx_active_since {
        ui.label(
            egui::RichText::new(elapsed_mmss(since.elapsed().as_secs()))
                .font(egui::FontId::new(12.0, egui::FontFamily::Monospace))
                .color(theme::TEXT_TERTIARY),
        );
    }
    if let Some(s) = app.last_rx_stats {
        let total = s.received.saturating_add(s.lost);
        let pct = if total == 0 {
            0.0
        } else {
            f64::from(s.lost) * 100.0 / f64::from(total)
        };
        ui.label(
            egui::RichText::new(format!(
                "rx {} · loss {pct:.1}% · late {}",
                s.received, s.late
            ))
            .font(egui::FontId::new(10.0, egui::FontFamily::Monospace))
            .color(theme::TEXT_TERTIARY),
        );
    }
    ui.add_space(4.0);
    ui.scope(|ui| {
        ui.set_max_width(200.0);
        theme::level_meter(ui, app.audio_state.rx_level, theme::OK);
    });
}

/// The other fields of the header: suffix, destination and repeaters.
fn route_line(app: &App, ui: &mut egui::Ui) {
    let Some(route) = &app.rx_route else {
        return;
    };
    let mut parts = Vec::new();
    if !route.suffix.is_empty() {
        parts.push(format!("/{}", route.suffix));
    }
    if !route.to.is_empty() {
        parts.push(format!("→ {}", route.to));
    }
    if !route.rpt1.is_empty() || !route.rpt2.is_empty() {
        parts.push(format!("{} › {}", route.rpt1, route.rpt2));
    }
    if parts.is_empty() {
        return;
    }
    ui.label(
        egui::RichText::new(parts.join("  ·  "))
            .font(egui::FontId::new(10.0, egui::FontFamily::Monospace))
            .color(theme::TEXT_TERTIARY),
    );
}

/// The position, with distance and direction from that of the beacon form if
/// the form is valid.
fn position_line(app: &App, ui: &mut egui::Ui) {
    let Some(position) = app.last_gps else {
        return;
    };
    let mut line = format!(
        "⌖ {:.4}°  {:.4}°",
        position.latitude.degrees(),
        position.longitude.degrees()
    );
    if let Some(me) = app.parse_tx_gps() {
        let from = me.position;
        let km = from.distance_km(position);
        let _written = write!(line, "  ·  {km:.0} km");
        if let Some(bearing) = from.bearing_degrees(position) {
            let _written = write!(line, " @ {bearing:.0}°");
        }
    }
    ui.label(
        egui::RichText::new(line)
            .text_style(egui::TextStyle::Small)
            .color(theme::TEXT_TERTIARY),
    );
}

/// While audio is sent: the own callsign and the time.
fn transmitting(app: &App, ui: &mut egui::Ui) {
    ui.label(
        egui::RichText::new("● TX ACTIVE")
            .text_style(egui::TextStyle::Small)
            .color(theme::TX),
    );
    big_callsign(ui, app.callsign.trim(), theme::TEXT_PRIMARY);
    if let Some(since) = app.tx_active_since {
        ui.label(
            egui::RichText::new(format!(
                "{} · release SPACE or click to end",
                elapsed_mmss(since.elapsed().as_secs())
            ))
            .text_style(egui::TextStyle::Small)
            .color(theme::TEXT_SECONDARY),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{HeroState, derive_state};

    #[test]
    fn the_link_goes_first_and_the_own_transmission_second() {
        for (connected, sending, receiving, shown) in [
            (false, false, false, HeroState::NotLinked),
            (false, true, true, HeroState::NotLinked),
            (true, false, false, HeroState::Listening),
            (true, false, true, HeroState::Receiving),
            (true, true, false, HeroState::Transmitting),
            (true, true, true, HeroState::Transmitting),
        ] {
            assert_eq!(
                derive_state(connected, sending, receiving),
                shown,
                "linked: {connected}, sending: {sending}, receiving: {receiving}"
            );
        }
    }
}
