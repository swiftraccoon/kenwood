//! The last two lines: messages, keys and the numbers of the connection.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, AprsMode, MainView};

pub(crate) fn render(app: &App, frame: &mut Frame<'_>, area: Rect) {
    if app.offline {
        let help = app
            .status_message
            .as_deref()
            .unwrap_or("[c] Channels  [S] Settings  [m] Comparison  [?] Help  [q] Quit");
        let text = format!(" Offline • {}\n {help}", app.port_path.escape_default());
        frame.render_widget(Paragraph::new(text), area);
        return;
    }
    if app.main_view == MainView::Dashboard {
        home_controls(app, frame, area);
        return;
    }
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

    if let Some(ref msg) = app.status_message {
        spans.push(Span::styled(
            format!("{msg} "),
            Style::default().fg(Color::Yellow),
        ));
    }

    spans.push(Span::styled(
        "[h]Home [?]Help ",
        Style::default().fg(Color::DarkGray),
    ));

    let health = health_text(app.link_health, "  ");
    frame.render_widget(
        Paragraph::new(vec![Line::from(spans), Line::from(health)]),
        area,
    );
}

/// The two lines on the dashboard.
fn home_controls(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let status = app.status_message.as_deref().map_or_else(
        || Line::from(" [1] Band A  [2] Band B  [Tab] Change focus"),
        |message| Line::styled(format!(" {message}"), Style::default().fg(Color::Yellow)),
    );
    let controls = Line::styled(
        " [c] Channels  [s] Settings  [g] GPS  [a] APRS  [m] Memory  [?] Help  [q] Quit",
        Style::default().fg(Color::Cyan),
    );
    frame.render_widget(Paragraph::new(vec![status, controls]), area);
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
