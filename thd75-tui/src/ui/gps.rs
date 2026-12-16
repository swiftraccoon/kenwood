use kenwood_thd75::types::NmeaSentence;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, Pane};

fn kv_line(label: &str, value: String, value_color: Color) -> Line<'_> {
    Line::from(vec![
        Span::styled(
            format!("  {label:<18}"),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(value, Style::default().fg(value_color)),
    ])
}

const fn on_off(b: bool) -> &'static str {
    if b { "On" } else { "Off" }
}

pub(crate) fn render(app: &App, frame: &mut Frame<'_>, left_area: Rect, right_area: Rect) {
    render_status(app, frame, left_area);
    render_settings(app, frame, right_area);
}

// ---------------------------------------------------------------------------
// Left pane: GPS Status
// ---------------------------------------------------------------------------

fn render_status(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let block = Block::default()
        .title(" GPS Status ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));

    let s = &app.state;
    let gps_enabled = s
        .gps_settings
        .map(kenwood_thd75::types::GpsSettings::enabled);
    let pc_output = s
        .gps_settings
        .map(kenwood_thd75::types::GpsSettings::pc_output);

    let mut lines: Vec<Line<'_>> = Vec::new();

    lines.push(Line::from(""));
    lines.push(kv_line(
        "GPS",
        gps_enabled.map_or_else(|| "Unavailable".into(), |enabled| on_off(enabled).into()),
        if gps_enabled == Some(true) {
            Color::Green
        } else {
            Color::DarkGray
        },
    ));
    lines.push(kv_line(
        "PC Output",
        pc_output.map_or_else(|| "Unavailable".into(), |enabled| on_off(enabled).into()),
        if pc_output == Some(true) {
            Color::Green
        } else {
            Color::DarkGray
        },
    ));

    lines.push(Line::from(""));
    if let Some(count) = s.gps_reports {
        lines.push(Line::from(format!("  GGA / RMC received  {count}")));
    }
    if let Some(fix) = app.positions.fresh() {
        observations(&mut lines, fix);
    } else {
        match gps_enabled {
            Some(true) => {
                lines.push(Line::from(Span::styled(
                    "  Waiting for a current fix.",
                    Style::default().fg(Color::DarkGray),
                )));
                lines.push(Line::from(Span::styled(
                    "  Match PC output to this interface.",
                    Style::default().fg(Color::DarkGray),
                )));
                lines.push(Line::from("  Select GGA or RMC on the radio."));
            }
            Some(false) => {
                lines.push(Line::from(Span::styled(
                    "  GPS is disabled.",
                    Style::default().fg(Color::DarkGray),
                )));
                lines.push(Line::from(Span::styled(
                    "  Press [g] to enable.",
                    Style::default().fg(Color::DarkGray),
                )));
            }
            None => {
                lines.push(Line::from(Span::styled(
                    "  GPS state is unavailable.",
                    Style::default().fg(Color::DarkGray),
                )));
                lines.push(Line::from(Span::styled(
                    "  Reconnect to refresh before changing it.",
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
    }
    lines.push(Line::from("  [z] Map and position history"));
    // Key hints
    lines.push(Line::from(""));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(" [g]", Style::default().fg(Color::Yellow)),
        Span::styled(" Toggle GPS  ", Style::default().fg(Color::White)),
        Span::styled("[p]", Style::default().fg(Color::Yellow)),
        Span::styled(" Toggle PC Output", Style::default().fg(Color::White)),
    ]));

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn observations(lines: &mut Vec<Line<'_>>, fix: kenwood_thd75::radio::live_gps::LiveGpsFix) {
    lines.push(Line::styled(
        format!(
            "  {:.6} / {:.6}",
            fix.latitude_degrees(),
            fix.longitude_degrees()
        ),
        Color::Green,
    ));
    lines.push(Line::from(format!("  Fix age {} s", fix.age().as_secs())));
    if let Some(value) = fix.quality() {
        lines.push(Line::from(format!("  Quality {value}")));
    }
    if let Some(value) = fix.satellites() {
        lines.push(Line::from(format!("  Satellites {value}")));
    }
    if let Some(value) = fix.altitude_meters() {
        lines.push(Line::from(format!("  Altitude {value:.1} m")));
    }
    if let Some(value) = fix.speed_knots() {
        lines.push(Line::from(format!("  Speed {value:.1} kn")));
    }
    if let Some(value) = fix.course_degrees() {
        lines.push(Line::from(format!("  Course {value:.1} deg true")));
    }
}

// ---------------------------------------------------------------------------
// Right pane: GPS Settings (NMEA sentences)
// ---------------------------------------------------------------------------

fn render_settings(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let block = Block::default()
        .title(" GPS Settings ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail));

    let s = &app.state;

    let mut lines: Vec<Line<'_>> = Vec::new();

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  NMEA Sentences",
        Style::default().fg(Color::Cyan),
    )));
    lines.push(Line::from(""));

    if let Some(sentences) = s.gps_sentences {
        // Two-column layout for sentence flags
        lines.push(sentence_row(
            "GGA",
            sentences.contains(NmeaSentence::Gga),
            "GLL",
            sentences.contains(NmeaSentence::Gll),
        ));
        lines.push(sentence_row(
            "GSA",
            sentences.contains(NmeaSentence::Gsa),
            "GSV",
            sentences.contains(NmeaSentence::Gsv),
        ));
        lines.push(sentence_row(
            "RMC",
            sentences.contains(NmeaSentence::Rmc),
            "VTG",
            sentences.contains(NmeaSentence::Vtg),
        ));
    } else {
        lines.push(Line::from(Span::styled(
            "  (not available)",
            Style::default().fg(Color::DarkGray),
        )));
    }

    lines.push(Line::from(""));

    // GPS mode info
    if let Some(mode) = s.gps_mode {
        lines.push(kv_line("Mode", format!("{mode}"), Color::Yellow));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Render a two-column row of sentence enable flags.
fn sentence_row<'a>(label_a: &'a str, val_a: bool, label_b: &'a str, val_b: bool) -> Line<'a> {
    let color = |v: bool| {
        if v { Color::Green } else { Color::DarkGray }
    };
    Line::from(vec![
        Span::styled(
            format!("  {label_a}:  "),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(
            format!("{:<6}", on_off(val_a)),
            Style::default().fg(color(val_a)),
        ),
        Span::styled(
            format!("{label_b}:  "),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(on_off(val_b).to_string(), Style::default().fg(color(val_b))),
    ])
}
