//! The page that reads the memory and compares it with a backup.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Borders, Gauge, List, ListState, Paragraph, Wrap};

use crate::app::{App, McpState, Pane};

pub(crate) fn render(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    let block = Block::default()
        .title(if app.offline {
            " Memory in the file "
        } else {
            " Memory of the radio "
        })
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));

    match &app.mcp {
        McpState::Idle => {
            let text = " It has not been read yet.\n [r] Read it, about a minute by USB";
            frame.render_widget(Paragraph::new(text).block(block), list_area);
        }
        McpState::Reading { page, total, .. } | McpState::Writing { page, total, .. } => {
            let label = if matches!(app.mcp, McpState::Reading { .. }) {
                "Reading"
            } else {
                "Writing"
            };
            let pct = if *total > 0 {
                (f64::from(*page) / f64::from(*total)).min(1.0)
            } else {
                0.0
            };

            let inner = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3), Constraint::Min(1)])
                .split(block.inner(list_area));

            frame.render_widget(block, list_area);

            // `split` returns one area for each constraint.
            if let [gauge_area, text_area] = *inner {
                let gauge = Gauge::default()
                    .block(Block::default().title(format!(" {label} ")))
                    .gauge_style(Style::default().fg(Color::Cyan))
                    .ratio(pct)
                    .label(format!("{}/{} ({:.0}%)", page, total, pct * 100.0));
                frame.render_widget(gauge, gauge_area);
                if matches!(app.mcp, McpState::Reading { .. }) {
                    let text = format!(
                        " {}\n The radio shows PROG MCP and takes no\n commands until then. [q] quits early.",
                        time_left(app)
                    );
                    frame.render_widget(Paragraph::new(text), text_area);
                }
            }
        }
        McpState::Loaded {
            requires_refresh, ..
        } => {
            let status = if app.offline {
                "The file is only read."
            } else if *requires_refresh {
                "Read it again before the next change: [r]"
            } else {
                "[r] Read it again"
            };
            let mut text = format!(" {status}\n [c] Channels  [S] Settings");
            if let Some(diff) = &app.comparison
                && let Some(row) = diff.rows.get(diff.selected)
            {
                text.push_str("\n\n [j/k] Memory → backup\n ");
                text.push_str(row);
            }
            frame.render_widget(
                Paragraph::new(text).wrap(Wrap { trim: false }).block(block),
                list_area,
            );
        }
    }

    let title = app.comparison.as_ref().map_or_else(
        || " Comparison with a backup ".to_owned(),
        |diff| {
            format!(
                " Memory → backup  {}/{} ",
                diff.selected.saturating_add(1),
                diff.rows.len()
            )
        },
    );
    let detail_block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail));
    if let Some(diff) = &app.comparison {
        let mut state = ListState::default().with_selected(Some(diff.selected));
        let list = List::new(diff.rows.iter().map(String::as_str))
            .block(detail_block)
            .highlight_symbol("▸ ")
            .highlight_style(Style::default().fg(Color::Black).bg(Color::Cyan));
        frame.render_stateful_widget(list, detail_area, &mut state);
    } else {
        let hint = " Start with --compare FILE to see how\n channels, groups and settings differ\n from a backup.";
        frame.render_widget(Paragraph::new(hint).block(detail_block), detail_area);
    }
}

/// A sentence about the time that the reading of the memory still takes.
fn time_left(app: &App) -> String {
    app.mcp.time_left(Instant::now()).map_or_else(
        || "By USB a minute, by Bluetooth nine.".to_owned(),
        |time| format!("About {} more.", rounded(time)),
    )
}

/// A time as somebody would say it: in steps of 5 seconds, and from two minutes
/// on in minutes.
fn rounded(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds < 120 {
        format!("{} seconds", seconds.div_ceil(5).max(1) * 5)
    } else {
        format!("{} minutes", (seconds + 30) / 60)
    }
}
