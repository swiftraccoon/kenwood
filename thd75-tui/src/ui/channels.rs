use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};

use kenwood_thd75::memory::{ChannelEntry, MemoryError};
use kenwood_thd75::types::{ChannelTransmitValue, CrossToneType, ShiftDirection, ToneMode};

use crate::app::{App, InputMode, Pane};

/// Decode and order each snapshot once for both panes.
pub(crate) fn render(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    let matches = app.matching_channels();
    let used = matches.as_deref();
    render_list(app, frame, list_area, used);
    render_detail(
        app,
        frame,
        detail_area,
        used.ok()
            .and_then(|entries| entries.get(app.channel_list_index)),
    );
}

fn render_list(
    app: &App,
    frame: &mut Frame<'_>,
    area: Rect,
    matches: Result<&[ChannelEntry], &MemoryError>,
) {
    let title = if let InputMode::Search(ref buf) = app.input_mode {
        format!(" Search: {buf}▎ ")
    } else {
        let duplicates = if app.channel_query.duplicates_only {
            " • duplicates"
        } else {
            ""
        };
        let filter = if app.search_filter.is_empty() {
            String::new()
        } else {
            format!(" • {}", app.search_filter)
        };
        format!(
            " Channels • {:?}{duplicates}{filter} ",
            app.channel_query.order
        )
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));

    if app.confirmed_image().is_some() {
        let used = match matches {
            Ok(used) => used,
            Err(error) => {
                let message = format!(" Channel data error:\n {error}");
                frame.render_widget(Paragraph::new(message).block(block), area);
                return;
            }
        };
        if used.is_empty() {
            frame.render_widget(Paragraph::new(" No matching channels").block(block), area);
            return;
        }
        let items = used.iter().map(|entry| {
            let i = entry.number().as_raw();
            let name = entry.name().to_string();
            let freq = entry.programmed().map_or_else(
                || "empty".to_owned(),
                |channel| format!("{:.6} {}", channel.receive_frequency.as_mhz(), channel.mode),
            );
            ListItem::new(Line::from(vec![
                Span::styled(format!("{i:03}  "), Style::default().fg(Color::DarkGray)),
                Span::styled(format!("{name:<12}"), Style::default().fg(Color::White)),
                Span::styled(format!(" {freq}"), Style::default().fg(Color::Cyan)),
            ]))
        });

        let mut list_state = ListState::default();
        list_state.select(Some(
            app.channel_list_index.min(items.len().saturating_sub(1)),
        ));

        let list = List::new(items)
            .block(block)
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▸ ");

        frame.render_stateful_widget(list, area, &mut list_state);
    } else {
        let msg = " No MCP data loaded.\n Press [m] then [r] to read from radio.";
        frame.render_widget(Paragraph::new(msg).block(block), area);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Channel detail view renders every MCP channel field (frequency, offset, \
              shift, tone, CTCSS, DCS, etc.) inline as Ratatui spans. Splitting per-field \
              helpers would obscure the channel memory layout that this view visualizes."
)]
fn render_detail(app: &App, frame: &mut Frame<'_>, area: Rect, selected: Option<&ChannelEntry>) {
    let block = Block::default()
        .title(" Detail ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail));

    match app.confirmed_image() {
        Some(_) => {
            if let Some(entry) = selected {
                let ch_num = entry.number();
                let Some(channel) = entry.programmed() else {
                    frame.render_widget(Paragraph::new(" Empty channel slot").block(block), area);
                    return;
                };

                // Tone/squelch summary string
                let tone_info = match channel.tone_mode {
                    ToneMode::Off => "None".to_string(),
                    ToneMode::Tone => format!("CTCSS TX {}", channel.tone_code.as_raw()),
                    ToneMode::Ctcss => {
                        format!(
                            "CTCSS {}/{}",
                            channel.tone_code.as_raw(),
                            channel.ctcss_code.as_raw()
                        )
                    }
                    ToneMode::Dcs => format!("DCS {:03}", channel.dcs_code.code_value()),
                    ToneMode::CrossTone => {
                        let cross = match channel.cross_tone.tone_type() {
                            CrossToneType::DcsOff => "D/O",
                            CrossToneType::ToneDcs => "T/D",
                            CrossToneType::DcsCtcss => "D/C",
                            CrossToneType::ToneCtcss => "T/C",
                        };
                        format!("Cross {cross}")
                    }
                };

                // Duplex direction string
                let duplex_info = match channel.transmit_value() {
                    ChannelTransmitValue::SplitTransmitFrequency(frequency) => {
                        format!("Split TX {:.6} MHz", frequency.as_mhz())
                    }
                    ChannelTransmitValue::RepeaterOffset(offset) => match channel.shift {
                        ShiftDirection::Simplex => "Simplex".to_string(),
                        ShiftDirection::Plus => format!("+{:.3} MHz", offset.as_mhz()),
                        ShiftDirection::Minus => format!("-{:.3} MHz", offset.as_mhz()),
                        ShiftDirection::Minus7Point6MHz => "-7.600 MHz".to_string(),
                    },
                };

                let mut lines = vec![
                    Line::from(vec![
                        Span::styled("  Channel: ", Style::default().fg(Color::DarkGray)),
                        Span::styled(format!("{ch_num}"), Style::default().fg(Color::White)),
                        Span::styled("   Group: ", Style::default().fg(Color::DarkGray)),
                        Span::raw(entry.flag().group().map_or_else(
                            || "Unavailable".into(),
                            |group| group.as_raw().to_string(),
                        )),
                    ]),
                    Line::from(vec![
                        Span::styled("  Name:    ", Style::default().fg(Color::DarkGray)),
                        Span::styled(
                            entry.name().to_string(),
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled("  RX:      ", Style::default().fg(Color::DarkGray)),
                        Span::styled(
                            format!("{:.6} MHz", channel.receive_frequency.as_mhz()),
                            Style::default().fg(Color::Green),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled("  Duplex:  ", Style::default().fg(Color::DarkGray)),
                        Span::styled(duplex_info, Style::default().fg(Color::Yellow)),
                    ]),
                    Line::from(vec![
                        Span::styled("  Mode:    ", Style::default().fg(Color::DarkGray)),
                        Span::styled(
                            format!("{}", channel.mode),
                            Style::default().fg(Color::White),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled("  Tone:    ", Style::default().fg(Color::DarkGray)),
                        Span::styled(tone_info, Style::default().fg(Color::White)),
                    ]),
                ];

                lines.push(Line::from(""));
                if app.offline {
                    lines.push(Line::from("  [/] Search  [o] Order  [x] Duplicates"));
                } else {
                    lines.push(Line::from(vec![Span::styled(
                        format!(
                            "  [Enter] Tune {}  [e] Edit  [:] Bulk",
                            if app.target_band == kenwood_thd75::types::Band::B {
                                "B"
                            } else {
                                "A"
                            }
                        ),
                        Style::default().fg(Color::DarkGray),
                    )]));
                }
                frame.render_widget(Paragraph::new(lines).block(block), area);
                return;
            }
            frame.render_widget(Paragraph::new("  No channel selected").block(block), area);
        }
        None => {
            frame.render_widget(Paragraph::new("").block(block), area);
        }
    }
}
