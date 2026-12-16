use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Borders, Gauge, List, ListState, Paragraph, Wrap};

use crate::app::{App, McpState, Pane};

pub(crate) fn render(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    let block = Block::default()
        .title(if app.offline {
            " MCP Snapshot "
        } else {
            " MCP Programming "
        })
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));

    match &app.mcp {
        McpState::Idle => {
            let text = " Press [r] to read memory from radio\n Settings changes compare the live page first";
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

            // `Layout::split` returns exactly one `Rect` per
            // constraint; the guard covers the impossible shape.
            if let [gauge_area, _] = *inner {
                let gauge = Gauge::default()
                    .block(Block::default().title(format!(" {label} ")))
                    .gauge_style(Style::default().fg(Color::Cyan))
                    .ratio(pct)
                    .label(format!("{}/{} ({:.0}%)", page, total, pct * 100.0));
                frame.render_widget(gauge, gauge_area);
            }
        }
        McpState::Loaded {
            requires_refresh, ..
        } => {
            let status = if *requires_refresh {
                " (refresh required before edits)"
            } else {
                ""
            };
            let mut text = if app.offline {
                " Read-only snapshot\n [c] Channels  [S] Settings".to_owned()
            } else {
                format!(
                    " Memory loaded{status}\n [r] Re-read  [c] Channels\n [S] Settings with live page check"
                )
            };
            if let Some(diff) = &app.comparison
                && let Some(row) = diff.rows.get(diff.selected)
            {
                text.push_str("\n\n [j/k] Snapshot → backup\n ");
                text.push_str(row);
            }
            frame.render_widget(
                Paragraph::new(text).wrap(Wrap { trim: false }).block(block),
                list_area,
            );
        }
    }

    let title = app.comparison.as_ref().map_or_else(
        || " Backup comparison ".to_owned(),
        |diff| {
            format!(
                " Snapshot → backup  {}/{} ",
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
        let hint = " Start with --compare FILE to compare\n regular channels, group names and menu\n settings against a second snapshot.";
        frame.render_widget(Paragraph::new(hint).block(detail_block), detail_area);
    }
}
