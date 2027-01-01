//! The page with the stations and messages of APRS.

use std::time::Instant;

use aprs::AprsPosition;
use nmea_codec::Position;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Padding, Paragraph, Wrap};

use crate::app::{App, AprsMessageState, AprsMode, Direction, Draft, ListedMessage, Pane};
use crate::position::range;
use crate::wrap::fill;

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

/// Width of the names beside the values of a station.
const STATION_COLUMN: usize = 14;
/// Lines that the messages get on a small terminal, with their border.
const MESSAGE_ROWS: u16 = 7;

/// A name, in a column of this width, and its value.
fn kv_line(label: &str, column: usize, value: String, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("  {label:<column$}"),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(value, Style::default().fg(color)),
    ])
}

pub(crate) fn render(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    match app.aprs_mode {
        AprsMode::Active => {
            render_stations(app, frame, list_area);
            let (title, lines) = station_details(app);
            render_details(app, frame, detail_area, title, lines);
        }
        AprsMode::Inactive => render_inactive(app, frame, list_area, detail_area),
    }
}

/// The stations, and below them the message that is being typed and the keys.
fn render_stations(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let block = Block::default()
        .title(format!(
            " APRS   Stations: {}   [z] Map ",
            app.aprs_stations.len()
        ))
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let (mut below, keys) = app.aprs_draft.as_ref().map_or_else(
        || (Vec::new(), " [M] Message  [b] Position  [a] End"),
        |draft| (draft_lines(draft, inner), " [Enter] Send  [Esc] Cancel"),
    );
    below.push(Line::styled(keys, Color::DarkGray));
    let height = u16::try_from(below.len()).unwrap_or(u16::MAX);
    let [list, foot] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(height)]).areas(inner);
    frame.render_widget(Paragraph::new(below), foot);

    if app.aprs_stations.is_empty() {
        frame.render_widget(Line::styled("  Listening...", Color::DarkGray), list);
        return;
    }
    // The selected station is always seen: with those before it, or in the last
    // line below the newest ones.
    let selected = app.aprs_station_index;
    let visible = usize::from(list.height);
    let first = (selected + 1).saturating_sub(visible);
    let newest = visible.saturating_sub(1);
    let is_seen = |index: usize| {
        if first == 0 || app.stations_scrolled {
            index >= first
        } else {
            index < newest || index == selected
        }
    };
    let lines: Vec<Line<'_>> = app
        .aprs_stations
        .iter()
        .enumerate()
        .filter(|(index, _)| is_seen(*index))
        .take(visible)
        .map(|(index, station)| {
            let is_selected = index == selected;
            let callsign = station.address().to_string();
            let position = station
                .position()
                .map_or_else(|| "No position".to_owned(), short_position);
            let time = ago(station.last_heard());
            let (marker, style) = if is_selected {
                let style = Style::default().fg(Color::Cyan);
                (">", style.add_modifier(Modifier::BOLD))
            } else {
                (" ", Style::default().fg(Color::White))
            };
            Line::styled(
                format!(" {marker} {callsign:<10} {position:<26} {time}"),
                style,
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), list);
}

/// For whom the typed message is, and its text. Some stations stay above it,
/// and of a text that is too long for the rest the end is seen.
fn draft_lines(draft: &Draft, area: Rect) -> Vec<Line<'static>> {
    let text = fill(
        &format!("{}_", draft.text),
        usize::from(area.width).saturating_sub(2),
    );
    let room = usize::from(area.height).saturating_sub(5).max(1);
    let hidden = text.len().saturating_sub(room);
    let mut lines = vec![Line::styled(
        format!(" Message to {}:", draft.addressee),
        Color::Yellow,
    )];
    lines.extend(
        text.into_iter()
            .skip(hidden)
            .map(|line| Line::styled(format!(" {line}"), Color::White)),
    );
    lines
}

/// Title and lines about the selected station.
fn station_details(app: &App) -> (String, Vec<Line<'static>>) {
    let Some(station) = app.aprs_stations.get(app.aprs_station_index) else {
        let line = Line::styled(" No station selected", Color::DarkGray);
        return (" Station ".to_owned(), vec![line]);
    };
    let detail = |label: &str, value: String| kv_line(label, STATION_COLUMN, value, Color::White);
    let mut lines = Vec::new();
    if let Some(position) = station.position() {
        lines.push(detail("Position", short_position(position)));
        if let Some(origin) = app.positions.local.front() {
            let label = if app.positions.fresh().is_some() {
                "From GPS"
            } else {
                "From last fix"
            };
            let range = range(origin.position, position);
            lines.push(kv_line(label, STATION_COLUMN, range, Color::Cyan));
        }
    } else {
        let unknown = "Unknown".to_owned();
        lines.push(kv_line(
            "Position",
            STATION_COLUMN,
            unknown,
            Color::DarkGray,
        ));
    }
    let report = station.last_position_report();
    if let Some(speed) = report.and_then(AprsPosition::speed) {
        let course = report
            .and_then(AprsPosition::course)
            .map_or_else(String::new, |course| {
                format!(" heading {}\u{00b0}", course.as_degrees())
            });
        lines.push(detail(
            "Speed",
            format!("{:.0} mph{course}", speed.as_mph()),
        ));
    }
    lines.push(detail("Last heard", ago(station.last_heard())));
    lines.push(detail("Packets", station.packet_count().to_string()));
    if !station.last_path().is_empty() {
        lines.push(detail("Path", station.last_path().to_string()));
    }
    if let Some(report) = report {
        let symbol = report.symbol();
        lines.push(detail(
            "Symbol",
            format!("{}{}", symbol.table_char(), symbol.code_char()),
        ));
        if !report.comment().is_empty() {
            lines.push(detail("Comment", report.comment().to_owned()));
        }
    }
    (format!(" Station {} ", station.address()), lines)
}

/// Draw these lines in the right half and, if there are messages, those below
/// them. On a small terminal the messages take the place of the last lines.
fn render_details(
    app: &App,
    frame: &mut Frame<'_>,
    area: Rect,
    title: String,
    lines: Vec<Line<'_>>,
) {
    let rows = if app.aprs_messages.is_empty() {
        0
    } else {
        let needed = u16::try_from(lines.len()).unwrap_or(u16::MAX);
        let left = area.height.saturating_sub(needed.saturating_add(2));
        left.max(MESSAGE_ROWS.min(area.height / 2))
    };
    let [details, messages] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(rows)]).areas(area);
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail));
    frame.render_widget(Paragraph::new(lines).block(block), details);
    if rows > 0 {
        render_messages(app, frame, messages);
    }
}

/// The messages, the newest first.
fn render_messages(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let count = app.aprs_messages.len();
    let waiting = app
        .aprs_messages
        .iter()
        .filter(|message| {
            matches!(
                message.direction,
                Direction::Sent {
                    state: AprsMessageState::Pending,
                    ..
                }
            )
        })
        .count();
    let waiting = match waiting {
        0 => String::new(),
        waiting => format!(" {waiting} waiting "),
    };
    let block = Block::default()
        .title(format!(
            " Messages {}/{count}  PgUp/Dn {waiting}",
            app.message_offset + 1
        ))
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail))
        .padding(Padding::left(1));
    let lines: Vec<Line<'_>> = app
        .aprs_messages
        .iter()
        .rev()
        .skip(app.message_offset)
        .take(usize::from(area.height))
        .map(message_line)
        .collect();
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    frame.render_widget(text.block(block), area);
}

/// Which way a message went and when, its text and, if this program sends it,
/// what has become of it. The help explains the marks.
fn message_line(message: &ListedMessage) -> Line<'_> {
    let (arrow, color, mark) = match &message.direction {
        Direction::Received => ("<-", Color::Cyan, None),
        Direction::Sent { state, .. } => {
            let mark = match state {
                AprsMessageState::Pending => ("...", Color::Yellow),
                AprsMessageState::Delivered => ("ack", Color::Green),
                AprsMessageState::Rejected => ("rej", Color::Red),
                AprsMessageState::Expired => ("exp", Color::Red),
                AprsMessageState::Ended => ("end", Color::Red),
            };
            ("->", Color::DarkGray, Some(mark))
        }
    };
    let head = format!("{arrow} {} {}: ", message.station, ago(message.since));
    let mut line = Line::from(vec![
        Span::styled(head, color),
        Span::styled(message.text.as_str(), Color::White),
    ]);
    if let Some((mark, color)) = mark {
        line.push_span(Span::styled(format!(" [{mark}]"), color));
    }
    line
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
            || kv_line(label, 22, "Unavailable".to_owned(), Color::DarkGray),
            |value| kv_line(label, 22, value, Color::White),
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

    let lines = [
        " It receives stations and messages.",
        " The radio takes no other command",
        " until a ends APRS.",
        " It transmits only after M and Enter,",
        " or after b and Y. It acknowledges",
        " and answers nothing by itself.",
    ]
    .map(Line::from);
    let title = " What APRS does ".to_owned();
    render_details(app, frame, detail_area, title, lines.to_vec());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::help_text::{HelpLine, lines};

    #[test]
    fn the_help_explains_every_mark_of_a_message() -> Result<(), Box<dyn std::error::Error>> {
        let help = lines(false);
        let explained = |mark: &str| {
            help.iter().any(|line| {
                matches!(line, HelpLine::Keys(words, _) if words.split(' ').any(|word| word == mark))
            })
        };
        let sent = [
            AprsMessageState::Pending,
            AprsMessageState::Delivered,
            AprsMessageState::Rejected,
            AprsMessageState::Expired,
            AprsMessageState::Ended,
        ];
        let mut directions = vec![(Direction::Received, 1)];
        for state in sent {
            let id = "1".parse()?;
            directions.push((Direction::Sent { id, state }, 2));
        }
        for (direction, count) in directions {
            let message = ListedMessage {
                station: "W1AW".parse()?,
                text: "Hello".to_owned(),
                since: Instant::now(),
                direction,
            };
            let line = message_line(&message).to_string();
            let marks: Vec<&str> = line
                .split(' ')
                .filter(|word| word.starts_with('[') || matches!(*word, "<-" | "->"))
                .collect();
            assert_eq!(marks.len(), count, "{line}");
            for mark in marks {
                assert!(explained(mark), "the help lacks {mark} of {line:?}");
            }
        }
        Ok(())
    }
}
