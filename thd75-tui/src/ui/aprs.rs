//! The page with the stations and messages of APRS.

use std::time::Instant;

use aprs::AprsPosition;
use nmea_codec::Position;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, AprsMessageState, AprsMode, Pane};
use crate::position::range;

/// How long ago `then` was, in one unit.
fn ago(then: Instant) -> String {
    let secs = then.elapsed().as_secs();
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

/// A position with as many digits as the list has room for.
fn short_position(position: Position) -> String {
    let (latitude, longitude) = (position.latitude.degrees(), position.longitude.degrees());
    let ns = if latitude >= 0.0 { 'N' } else { 'S' };
    let ew = if longitude >= 0.0 { 'E' } else { 'W' };
    format!(
        "{:.3}\u{00b0}{ns} {:.3}\u{00b0}{ew}",
        latitude.abs(),
        longitude.abs()
    )
}

fn kv_line(label: &str, value: String, value_color: Color) -> Line<'_> {
    Line::from(vec![
        Span::styled(
            format!("  {label:<22}"),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(value, Style::default().fg(value_color)),
    ])
}

pub(crate) fn render(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    match app.aprs_mode {
        AprsMode::Active => render_live(app, frame, list_area, detail_area),
        AprsMode::Inactive => render_inactive(app, frame, list_area, detail_area),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Draws the complete APRS station list with columns and selection state. \
              Ratatui's immediate-mode API means each visible cell is an explicit \
              construction call; splitting would move layout logic away from the \
              constraints that bound it."
)]
fn render_live(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    let station_count = app.aprs_stations.len();
    let title = format!(" APRS   Stations: {station_count}   [z] Map ");

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));

    let mut lines: Vec<Line<'_>> = Vec::new();

    if app.aprs_stations.is_empty() {
        lines.push(Line::from(Span::styled(
            "  Listening...",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        // The two lines of the border show no station.
        let visible_height = list_area.height.saturating_sub(2) as usize;
        let start = if app.aprs_station_index >= visible_height {
            app.aprs_station_index - visible_height + 1
        } else {
            0
        };
        let end = (start + visible_height).min(station_count);

        for (i, station) in app
            .aprs_stations
            .get(start..end)
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let idx = start + i;
            let is_selected = idx == app.aprs_station_index;

            let callsign = station.address().to_string();
            let pos = station
                .position()
                .map_or_else(|| "No position".to_owned(), short_position);
            let time = ago(station.last_heard());

            let style = if is_selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };

            let marker = if is_selected { ">" } else { " " };
            lines.push(Line::from(Span::styled(
                format!(" {marker} {callsign:<10} {pos:<26} {time}"),
                style,
            )));
        }
    }

    if let Some(ref buf) = app.aprs_compose {
        lines.push(Line::from(""));
        let target = app
            .aprs_stations
            .get(app.aprs_station_index)
            .map_or_else(|| "?".to_owned(), |station| station.address().to_string());
        lines.push(Line::from(vec![
            Span::styled(
                format!("  Message to {target}: "),
                Style::default().fg(Color::Yellow),
            ),
            Span::styled(format!("{buf}_"), Style::default().fg(Color::White)),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " [M] Message  [b] Position  [a] End",
        Style::default().fg(Color::DarkGray),
    )));

    frame.render_widget(Paragraph::new(lines).block(block), list_area);

    let detail_block = Block::default()
        .title(" Station ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail));

    let mut detail_lines: Vec<Line<'_>> = Vec::new();

    if let Some(station) = app.aprs_stations.get(app.aprs_station_index) {
        detail_lines.push(Line::from(Span::styled(
            format!(" {}", station.address()),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        detail_lines.push(Line::from(""));

        if let Some(position) = station.position() {
            detail_lines.push(kv_line("Position", short_position(position), Color::White));
            if let Some(origin) = app.positions.local.front() {
                let label = if app.positions.fresh().is_some() {
                    "From GPS"
                } else {
                    "From last fix"
                };
                detail_lines.push(kv_line(
                    label,
                    range(origin.position, position),
                    Color::Cyan,
                ));
            }
        } else {
            detail_lines.push(kv_line("Position", "Unknown".into(), Color::DarkGray));
        }

        let report = station.last_position_report();
        if let Some(speed) = report.and_then(AprsPosition::speed) {
            let course = report
                .and_then(AprsPosition::course)
                .map_or_else(String::new, |course| {
                    format!(" heading {}\u{00b0}", course.as_degrees())
                });
            detail_lines.push(kv_line(
                "Speed",
                format!("{:.0} mph{course}", speed.as_mph()),
                Color::White,
            ));
        }

        detail_lines.push(kv_line(
            "Last heard",
            ago(station.last_heard()),
            Color::White,
        ));

        detail_lines.push(kv_line(
            "Packets",
            station.packet_count().to_string(),
            Color::White,
        ));

        if !station.last_path().is_empty() {
            detail_lines.push(kv_line(
                "Path",
                station.last_path().to_string(),
                Color::White,
            ));
        }

        if let Some(report) = report {
            let symbol = report.symbol();
            detail_lines.push(kv_line(
                "Symbol",
                format!("{}{}", symbol.table_char(), symbol.code_char()),
                Color::White,
            ));
            if !report.comment().is_empty() {
                detail_lines.push(kv_line(
                    "Comment",
                    report.comment().to_owned(),
                    Color::White,
                ));
            }
        }

        let pending = app
            .aprs_messages
            .iter()
            .filter(|m| m.state == AprsMessageState::Pending)
            .count();
        let delivered = app
            .aprs_messages
            .iter()
            .filter(|m| m.state == AprsMessageState::Delivered)
            .count();

        if !app.aprs_messages.is_empty() {
            detail_lines.push(Line::from(""));
            detail_lines.push(Line::from(Span::styled(
                format!(" Messages waiting: {pending}, acknowledged: {delivered}"),
                Style::default().fg(Color::Yellow),
            )));

            for msg in app.aprs_messages.iter().rev().take(10) {
                let (status_str, color) = match msg.state {
                    AprsMessageState::Pending => ("...", Color::Yellow),
                    AprsMessageState::Delivered => ("ack", Color::Green),
                    AprsMessageState::Rejected => ("rej", Color::Red),
                    AprsMessageState::Expired => ("exp", Color::Red),
                };
                detail_lines.push(Line::from(vec![
                    Span::styled(
                        format!("  -> {}: ", msg.addressee),
                        Style::default().fg(Color::DarkGray),
                    ),
                    Span::styled(
                        msg.text.as_str().to_owned(),
                        Style::default().fg(Color::White),
                    ),
                    Span::styled(format!(" [{status_str}]"), Style::default().fg(color)),
                ]));
            }
        }
    } else {
        detail_lines.push(Line::from(Span::styled(
            " No station selected",
            Style::default().fg(Color::DarkGray),
        )));
    }

    frame.render_widget(
        Paragraph::new(detail_lines).block(detail_block),
        detail_area,
    );
}

/// Before APRS starts: with which callsign, on which band and what it does.
fn render_inactive(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    let block = Block::default()
        .title(" APRS ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));
    let state = &app.state;
    let observed = |label, value: Option<String>| {
        value.map_or_else(
            || kv_line(label, "Unavailable".to_owned(), Color::DarkGray),
            |value| kv_line(label, value, Color::White),
        )
    };
    let lines = vec![
        observed(
            "Callsign (Menu 500)",
            state.aprs_callsign.as_ref().map(ToString::to_string),
        ),
        observed(
            "Beacon mode",
            state.beacon_mode.as_ref().map(ToString::to_string),
        ),
        Line::from(""),
        Line::styled(
            format!(" [a] Start APRS on band {}", app.target_band),
            Style::default().fg(Color::Cyan),
        ),
        Line::from(" [z] Map and positions"),
    ];
    frame.render_widget(Paragraph::new(lines).block(block), list_area);

    let detail_block = Block::default()
        .title(" What APRS does ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail));
    let lines = [
        " It receives stations and messages.",
        " The radio takes no other command",
        " until a ends APRS.",
        "",
        " It transmits only after M and Enter,",
        " or after b and Y. It acknowledges",
        " and answers nothing by itself.",
    ]
    .map(Line::from);
    frame.render_widget(
        Paragraph::new(lines.to_vec()).block(detail_block),
        detail_area,
    );
}
