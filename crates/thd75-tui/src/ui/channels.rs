//! The page with the channels in the memory.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};

use kenwood_thd75::memory::backup::ChannelOrder;
use kenwood_thd75::memory::{ChannelEntry, MemoryError};
use kenwood_thd75::types::{
    ChannelTransmitValue, CrossToneType, ShiftDirection, StoredChannel, ToneMode,
};

use crate::app::{App, InputMode, Pane};

/// Draw the list and the selected channel.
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
        let order = match app.channel_query.order {
            ChannelOrder::Number => "number",
            ChannelOrder::Frequency => "frequency",
            ChannelOrder::Name => "name",
            ChannelOrder::Group => "group",
        };
        let old = if app.copy_may_be_old() {
            " • may be old"
        } else {
            ""
        };
        format!(" Channels by {order}{old}{duplicates}{filter} ")
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));

    if app.confirmed_image().is_some() {
        let used = match matches {
            Ok(used) => used,
            Err(error) => {
                let message = format!(" The channels cannot be read:\n {error}");
                frame.render_widget(Paragraph::new(message).block(block), area);
                return;
            }
        };
        if used.is_empty() {
            frame.render_widget(Paragraph::new(" No such channels").block(block), area);
            return;
        }
        let items = used.iter().map(|entry| {
            let i = entry.number().as_raw();
            let name = entry.name().to_string();
            let freq = entry.programmed().map_or_else(
                || "empty".to_owned(),
                |channel| {
                    let frequency = channel.receive_frequency.to_string();
                    format!("{frequency:<13} {}", channel.mode)
                },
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
        let msg = " Read the memory first: m, then r.";
        frame.render_widget(Paragraph::new(msg).block(block), area);
    }
}

/// The active signaling with the tones and codes that it uses. Cross tone names
/// what is sent before what opens the squelch.
fn signaling(channel: &StoredChannel) -> String {
    let (tone, ctcss, dcs) = (channel.tone_code, channel.ctcss_code, channel.dcs_code);
    match channel.tone_mode {
        ToneMode::Off => "None".to_owned(),
        ToneMode::Tone => format!("Tone {tone}"),
        ToneMode::Ctcss => format!("CTCSS {ctcss}"),
        ToneMode::Dcs => format!("DCS {dcs}"),
        ToneMode::CrossTone => match channel.cross_tone.tone_type() {
            CrossToneType::DcsOff => format!("Cross D/O {dcs}"),
            CrossToneType::ToneDcs => format!("Cross T/D {tone} / {dcs}"),
            CrossToneType::DcsCtcss => format!("Cross D/C {dcs} / {ctcss}"),
            CrossToneType::ToneCtcss => format!("Cross T/C {tone} / {ctcss}"),
        },
    }
}

/// The repeater offset or the split of a channel. With reverse on, the offset
/// counts the other way, so the transmit frequency follows.
fn duplex(channel: &StoredChannel) -> String {
    let label = match channel.transmit_value() {
        ChannelTransmitValue::SplitTransmitFrequency(frequency) => format!("Split TX {frequency}"),
        ChannelTransmitValue::RepeaterOffset(offset) => match channel.shift {
            ShiftDirection::Simplex => "Simplex".to_owned(),
            ShiftDirection::Plus => format!("+{offset}"),
            ShiftDirection::Minus => format!("-{offset}"),
            ShiftDirection::Minus7Point6MHz => "-7.600 MHz".to_owned(),
        },
    };
    if !channel.reverse() || channel.split {
        return label;
    }
    channel.transmit_frequency().map_or_else(
        |_none| format!("{label} reversed, no TX frequency"),
        |frequency| format!("{label} reversed, TX {frequency}"),
    )
}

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
                    frame.render_widget(Paragraph::new(" Empty channel").block(block), area);
                    return;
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
                            channel.receive_frequency.to_string(),
                            Style::default().fg(Color::Green),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled("  Duplex:  ", Style::default().fg(Color::DarkGray)),
                        Span::styled(duplex(channel), Style::default().fg(Color::Yellow)),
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
                        Span::styled(signaling(channel), Style::default().fg(Color::White)),
                    ]),
                ];

                lines.push(Line::from(""));
                if app.offline {
                    lines.push(Line::from("  [/] Search  [o] Order  [x] Duplicates"));
                } else {
                    lines.push(Line::from(vec![Span::styled(
                        format!(
                            "  [Enter] Tune {}  [e] Edit  [:] More",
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
            frame.render_widget(Paragraph::new(" No channel selected").block(block), area);
        }
        None => {
            frame.render_widget(Paragraph::new("").block(block), area);
        }
    }
}

#[cfg(test)]
mod tests {
    use kenwood_thd75::types::{CtcssCode, Frequency, ToneCode};

    use super::*;

    #[test]
    fn duplex_shows_where_a_reversed_channel_transmits() -> Result<(), Box<dyn std::error::Error>> {
        let output = Frequency::new(146_940_000);
        let mut channel = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
        channel.receive_frequency = output;
        channel.transmit_offset_or_frequency = Frequency::new(600_000);
        for (shift, sign) in [(ShiftDirection::Minus, '-'), (ShiftDirection::Plus, '+')] {
            channel.shift = shift;
            let plain = format!("{sign}{}", Frequency::new(600_000));
            assert_eq!(duplex(&channel), plain);
            channel.set_reverse(true)?;
            assert_eq!(duplex(&channel), format!("{plain} reversed, TX {output}"));
            channel.set_reverse(false)?;
        }
        channel.split = true;
        channel.transmit_offset_or_frequency = output;
        assert_eq!(duplex(&channel), format!("Split TX {output}"));
        Ok(())
    }

    #[test]
    fn signaling_shows_the_tones_and_codes_in_use() -> Result<(), Box<dyn std::error::Error>> {
        let mut channel = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
        channel.tone_code = ToneCode::TONE_1750HZ;
        channel.ctcss_code = CtcssCode::TONE_100HZ;
        for (mode, text) in [
            (ToneMode::Off, "None"),
            (ToneMode::Tone, "Tone 1750 Hz"),
            (ToneMode::Ctcss, "CTCSS 100.0 Hz"),
            (ToneMode::Dcs, "DCS D023"),
        ] {
            channel.tone_mode = mode;
            assert_eq!(signaling(&channel), text, "{mode}");
        }
        channel.tone_mode = ToneMode::CrossTone;
        for (cross, text) in [
            (CrossToneType::DcsOff, "Cross D/O D023"),
            (CrossToneType::ToneDcs, "Cross T/D 1750 Hz / D023"),
            (CrossToneType::DcsCtcss, "Cross D/C D023 / 100.0 Hz"),
            (CrossToneType::ToneCtcss, "Cross T/C 1750 Hz / 100.0 Hz"),
        ] {
            channel.cross_tone = cross.into();
            assert_eq!(signaling(&channel), text, "{cross:?}");
        }
        Ok(())
    }
}
