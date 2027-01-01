//! The last lines: the message, keys, and the state and numbers of the
//! connection.

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::app::{App, AprsMode, MainView};
use crate::wrap::wrap;

/// The lines below a page: two, and more for a message that needs them. The
/// message takes the place of one of the two.
pub(super) fn lines(app: &App, width: u16) -> Vec<Line<'_>> {
    let message = app
        .status_message
        .as_deref()
        .map(|text| message_lines(text, width));
    if app.offline {
        let mut lines = vec![Line::from(format!(
            " Offline • {}",
            app.port_path.escape_default()
        ))];
        lines.extend(message.unwrap_or_else(|| {
            vec![Line::from(
                " [c] Channels  [S] Settings  [m] Comparison  [?] Help  [q] Quit",
            )]
        }));
        return lines;
    }
    if app.main_view == MainView::Dashboard {
        let mut lines = message
            .unwrap_or_else(|| vec![Line::from(" [1] Band A  [2] Band B  [Tab] Change focus")]);
        lines.push(Line::styled(
            " [c] Channels  [s] Settings  [g] GPS  [a] APRS  [m] Memory  [?] Help  [q] Quit",
            Style::default().fg(Color::Cyan),
        ));
        return lines;
    }
    let mut lines = vec![state_line(app)];
    lines.extend(message.unwrap_or_else(|| vec![Line::from(health_text(app.link_health, "  "))]));
    lines
}

/// A message, broken into lines that fit.
fn message_lines(text: &str, width: u16) -> Vec<Line<'static>> {
    wrap(text, usize::from(width.saturating_sub(2)))
        .into_iter()
        .map(|line| Line::styled(format!(" {line}"), Style::default().fg(Color::Yellow)))
        .collect()
}

/// The port, some values of the radio and the band that was selected last.
fn state_line(app: &App) -> Line<'_> {
    let mut spans: Vec<Span<'_>> = Vec::new();

    if app.connected {
        spans.push(Span::styled(
            format!(" {} ", app.port_path),
            Style::default().fg(Color::Green),
        ));
    } else {
        spans.push(Span::styled(
            " Disconnected ",
            Style::default().fg(Color::Red),
        ));
    }

    if let Some(version) = &app.state.firmware_version {
        spans.push(Span::styled(
            format!("FW:{version} "),
            Style::default().fg(Color::DarkGray),
        ));
    }

    let s = &app.state;
    let mut flags = vec![
        observed_label("BAT", s.battery_level),
        observed_label("Vol", s.af_gain),
        toggle_label("BT", s.bluetooth),
        toggle_label("VOX", s.vox),
        toggle_label(
            "GPS",
            s.gps_settings
                .map(kenwood_thd75::types::GpsSettings::enabled),
        ),
        observed_label("Band", s.band_mode),
    ];
    if app.aprs_mode == AprsMode::Active {
        flags.push("APRS".into());
    }

    spans.push(Span::styled(
        format!(" {} ", flags.join(" ")),
        Style::default().fg(Color::DarkGray),
    ));

    let band_label = if app.target_band == kenwood_thd75::types::Band::B {
        "B"
    } else {
        "A"
    };
    spans.push(Span::styled(
        format!("→{band_label} "),
        Style::default().fg(Color::Cyan),
    ));

    spans.push(Span::styled(
        "[h]Home [?]Help ",
        Style::default().fg(Color::DarkGray),
    ));
    Line::from(spans)
}

/// How many commands were sent, failed and how long they took. The help
/// explains the words.
pub(super) fn health_text(metrics: Option<kenwood_thd75::LinkHealth>, separator: &str) -> String {
    metrics.map_or_else(
        || " CAT health unavailable".to_owned(),
        |health| {
            let latency = |time: Option<std::time::Duration>| {
                time.map_or_else(|| "?".to_owned(), |time| {
                    if time.as_millis() == 0 {
                        format!("{}us", time.as_micros())
                    } else {
                        format!("{}ms", time.as_millis())
                    }
                })
            };
            format!(
                " CAT {}  errors {}  timeouts {}  missed {}{separator}last {}  max {}  restored {}/{}",
                health.exchanges,
                health.errors,
                health.timeouts,
                health.missed_notifications,
                latency(health.last_latency),
                latency(health.max_latency),
                health.restored,
                health.reconnects
            )
        },
    )
}

fn toggle_label(label: &str, value: Option<bool>) -> String {
    let status = match value {
        Some(true) => "On",
        Some(false) => "Off",
        None => "Unavailable",
    };
    format!("{label}:{status}")
}

fn observed_label(label: &str, value: Option<impl std::fmt::Display>) -> String {
    let status = value.map_or_else(|| "Unavailable".to_owned(), |value| value.to_string());
    format!("{label}:{status}")
}
