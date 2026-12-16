//! Overlay with a fixed confirmation footer and scrollable before/after rows.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use crate::editor::{Action, Prompt, Sheet};

const CHANNELS: &[&str] = &[
    "create 42 band=vhf hz=145240000 name=Home",
    "edit 42 mode=FM shift=minus offset=600000 signaling=tone tone=100",
    "bulk 1,3-6 group=2 lockout=on    delete 1-4    copy 2 8    move 4 5",
    "sort frequency 1-9    reorder 2=3 3=2    resolve keep 1 remove 7,9",
    "groups    group 2=Local    group-restore saved.bin 2",
    "restore saved.bin 4-6    rows list.csv    compare list.csv",
    "import list.csv 2=42    correct list.csv 42=both 43=tone 44=input",
    "journals    rollback    restore-tune    accept channels    accept tune",
    "Fields also include tx, rx-step, tx-step, fine, fine-step, reverse,",
    "ctcss, dcs, cross, ur, rpt1, rpt2, digital and code. Use %20 for space.",
];

pub(super) fn render(sheet: &Sheet, frame: &mut Frame<'_>) {
    let area = frame.area();
    frame.render_widget(Clear, area);
    match sheet {
        Sheet::Pending => panel(
            frame,
            area,
            " Working ",
            " Waiting for radio verification ",
            Vec::new(),
        ),
        Sheet::Input {
            prompt,
            buffer,
            error,
        } => {
            let (title, examples) = match prompt {
                Prompt::Channels => (" Channel editor ".to_owned(), CHANNELS),
                Prompt::Frequency(band) => (
                    format!(" Band {band} frequency in MHz "),
                    &[
                        "Enter MHz for direct VFO tuning, for example 145.245.",
                        "Append steps for verified UP/DW, or dv-mcp for band B DV at 223 MHz.",
                        "Press R outside this panel to review a direct-tune rollback.",
                    ][..],
                ),
            };
            let mut lines = Vec::new();
            if let Some(message) = error {
                lines.push(Line::styled(message.clone(), Color::LightRed));
            }
            let width = usize::from(area.width.saturating_sub(6));
            let suffix = buffer
                .char_indices()
                .rev()
                .nth(width.saturating_sub(1))
                .and_then(|(start, _)| buffer.get(start..))
                .unwrap_or(buffer);
            lines.push(Line::styled(format!("> {suffix}_"), Color::LightCyan));
            lines.push(Line::default());
            lines.extend(examples.iter().copied().map(Line::from));
            panel(frame, area, &title, " Enter preview   Esc cancel ", lines);
        }
        Sheet::Review {
            action,
            lines,
            offset,
        } => {
            let (heading, keys) = match action {
                Some(Action::Beacon(_)) => ("Public RF position", "Y transmit once   Esc cancel"),
                Some(_) => ("Review changes", "Y confirm   Esc cancel"),
                None => ("Result", "Enter or Esc close"),
            };
            let title = format!(
                " {heading}   {} / {} ",
                (offset + 1).min(lines.len()),
                lines.len()
            );
            let footer = format!(" {keys}   j/k rows   PgUp/PgDn ");
            let visible = lines
                .iter()
                .skip(*offset)
                .take(usize::from(area.height))
                .map(|value| {
                    let color = match value.chars().next() {
                        Some('-') => Color::LightRed,
                        Some('+') => Color::LightGreen,
                        _ => Color::White,
                    };
                    let clean: String = value.chars().filter(|ch| !ch.is_control()).collect();
                    Line::styled(clean, color)
                })
                .collect();
            panel(frame, area, &title, &footer, visible);
        }
    }
}

fn panel(frame: &mut Frame<'_>, area: Rect, title: &str, footer: &str, lines: Vec<Line<'_>>) {
    let [body, controls] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    let border = Block::bordered()
        .title(title)
        .border_style(Style::default().fg(Color::Cyan));
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(border),
        body,
    );
    frame.render_widget(
        Paragraph::new(footer).style(Style::default().fg(Color::Yellow)),
        controls,
    );
}
