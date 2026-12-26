//! The first page: the radio, the packets of APRS and the connection.

use std::fmt::Display;
use std::time::Instant;

use kenwood_thd75::types::{Band, BatteryLevel, GpsSettings};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use crate::app::{App, AprsMode, McpState, Pane};

const MISSING: &str = "Unavailable";

#[cfg(test)]
mod tests;

pub(super) fn render(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let [overview, health] =
        Layout::vertical([Constraint::Min(5), Constraint::Length(4)]).areas(area);
    let [radio, packets] = Layout::horizontal([Constraint::Ratio(1, 2); 2]).areas(overview);
    let now = Instant::now();
    frame.render_widget(
        Paragraph::new(radio_lines(app, now)).block(
            Block::bordered()
                .title(" Radio ")
                .border_style(super::border_style(app, Pane::Main)),
        ),
        radio,
    );
    frame.render_widget(
        Paragraph::new(packet_lines(app, now)).block(
            Block::bordered()
                .title(" APRS activity ")
                .border_style(super::border_style(app, Pane::Detail)),
        ),
        packets,
    );
    connection(app, frame, health);
}

fn field(label: &str, value: impl Into<String>, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {label:<11}"), Style::default().fg(Color::Gray)),
        Span::styled(value.into(), Style::default().fg(color)),
    ])
}

fn observed(label: &str, value: Option<impl Display>) -> Line<'static> {
    value.map_or_else(
        || field(label, MISSING, Color::DarkGray),
        |value| field(label, value.to_string(), Color::White),
    )
}

fn switch(label: &str, value: Option<bool>) -> Line<'static> {
    match value {
        Some(true) => field(label, "On", Color::Green),
        Some(false) => field(label, "Off", Color::White),
        None => field(label, MISSING, Color::DarkGray),
    }
}

fn age(now: Instant, observed: Instant) -> String {
    let seconds = now.saturating_duration_since(observed).as_secs();
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m {}s ago", seconds / 60, seconds % 60),
        _ => format!("{}h {}m ago", seconds / 3600, (seconds / 60) % 60),
    }
}

fn battery(level: Option<BatteryLevel>) -> Line<'static> {
    let Some(level) = level else {
        return field("Battery", MISSING, Color::DarkGray);
    };
    let (bar, color) = match level {
        BatteryLevel::Empty => ("░░░", Color::Red),
        BatteryLevel::OneThird => ("▓░░", Color::Yellow),
        BatteryLevel::TwoThirds => ("▓▓░", Color::Green),
        BatteryLevel::Full => ("▓▓▓", Color::Green),
        BatteryLevel::Charging => return field("Battery", level.to_string(), Color::Cyan),
        BatteryLevel::Unidentified5 => return field("Battery", level.to_string(), Color::White),
    };
    field("Battery", format!("{bar}  {level}"), color)
}

fn radio_lines(app: &App, now: Instant) -> Vec<Line<'static>> {
    let state = &app.state;
    let target = match app.target_band {
        Band::A => "Band A",
        Band::B => "Band B",
    };
    vec![
        battery(state.battery_level),
        switch("GPS", state.gps_settings.map(GpsSettings::enabled)),
        switch("PC output", state.gps_settings.map(GpsSettings::pc_output)),
        observed(
            "Local fix",
            app.positions.fresh().map(|live| {
                let position = live.fix().position();
                format!(
                    "{:.4}, {:.4}",
                    position.latitude.degrees(),
                    position.longitude.degrees()
                )
            }),
        ),
        observed("Last poll", app.last_poll.map(|time| age(now, time))),
        observed("GPS mode", state.gps_mode),
        observed("Display", state.band_mode),
        field("Target", target, Color::Cyan),
        observed("Firmware", state.firmware_version.as_ref()),
        observed(
            "Hardware",
            (!state.radio_type.is_empty()).then_some(&state.radio_type),
        ),
    ]
}

fn packet_lines(app: &App, now: Instant) -> Vec<Line<'static>> {
    let active = app.aprs_mode == AprsMode::Active;
    let session = app.packet_activity.as_ref();
    let radio = app.state.tnc;
    let host = match session {
        Some(session) if active => field(
            "Host KISS",
            format!("Active · {}", session.band),
            Color::Green,
        ),
        _ => field("Host KISS", "Inactive", Color::White),
    };
    let tnc = if active {
        field("Radio TNC", "KISS", Color::Green)
    } else {
        observed(
            "Radio TNC",
            radio.map(|tnc| format!("{} · {}", tnc.mode, tnc.data_band)),
        )
    };
    let last = session.and_then(|activity| activity.latest.as_ref());
    let local = if active {
        session.map(|activity| &activity.local)
    } else {
        app.state
            .aprs_callsign
            .as_ref()
            .map(kenwood_thd75::types::AprsCallsign::address)
    };
    let prior = !active && session.is_some();
    vec![
        host,
        tnc,
        observed(
            if prior { "Prior RX" } else { "Packets RX" },
            session.map(|activity| activity.received),
        ),
        observed("Source", last.map(|(source, _)| source)),
        observed("Heard", last.map(|(_, time)| age(now, *time))),
        observed("Callsign", local),
        observed("Beacon", app.state.beacon_mode),
        Line::from(""),
        match (active, prior) {
            (true, _) => field("RX scope", "Current KISS session", Color::Cyan),
            (false, true) => field("RX scope", "Previous KISS session", Color::Gray),
            (false, false) => field("RX scope", "No KISS session", Color::Gray),
        },
    ]
}

fn connection(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let (state, color) = if !app.connected {
        ("Disconnected", Color::Red)
    } else if app.aprs_mode == AprsMode::Active {
        ("KISS active · CAT paused", Color::Yellow)
    } else if matches!(app.mcp, McpState::Reading { .. } | McpState::Writing { .. }) {
        ("Memory operation · CAT paused", Color::Yellow)
    } else {
        ("CAT connected", Color::Green)
    };
    let title = Line::from(vec![
        Span::styled(
            format!(" {state} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "· replacements {} · {} ",
                app.replacements,
                app.port_path.escape_default()
            ),
            Style::default().fg(Color::Gray),
        ),
    ]);
    let block = Block::bordered()
        .title(title)
        .border_style(Style::default().fg(Color::DarkGray));
    let text = super::status_bar::health_text(app.link_health, "\n ");
    frame.render_widget(Paragraph::new(text).block(block), area);
}
