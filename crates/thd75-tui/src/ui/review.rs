//! Prompts, previews and results, over the whole screen.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use crate::editor::{Action, Prompt, Sheet};

/// Examples of the operations, and the names of all settings of a channel.
const CHANNELS: &[&str] = &[
    "create 42 band=vhf hz=145240000 name=Home",
    "edit 42 mode=FM shift=minus offset=600000 signaling=tone tone=100",
    "bulk 1,3-6 group=2 lockout=on    delete 1-4    copy 2 8    move 4 5",
    "sort frequency 1-9    reorder 2=3 3=2    resolve keep 1 remove 7,9",
    "group 2=Local    group-restore saved.bin 2    restore saved.bin 4-6",
    "show 42    groups    duplicates    rows list.csv    compare list.csv",
    "import list.csv 2=42    correct list.csv 42=both 43=tone 44=input",
    "journals    rollback    restore-tune    accept channels    accept tune",
    "",
    "More settings: tx, rx-step, tx-step, fine, fine-step, reverse, ctcss,",
    "dcs, cross, ur, rpt1, rpt2, digital, code. Write %20 for a space.",
    "Esc, then ? explains the operations and lists the values of all settings.",
];

pub(super) fn render(sheet: &Sheet, frame: &mut Frame<'_>) {
    let area = frame.area();
    frame.render_widget(Clear, area);
    match sheet {
        Sheet::Pending => panel(
            frame,
            area,
            " Please wait ",
            " The radio does it now ",
            Vec::new(),
        ),
        Sheet::Input {
            prompt,
            buffer,
            error,
        } => {
            let (title, examples) = match prompt {
                Prompt::Channels => (" Operation ".to_owned(), CHANNELS),
                Prompt::Frequency(band) => (
                    format!(" Frequency of band {band} in MHz "),
                    &[
                        "446.100 steps    step by step",
                        "446.100          at once, only with firmware 1.03.AZM",
                        "223.040 dv-mcp   DV on band B at 223 MHz, with 1.03.AZM, too",
                        "",
                        "Esc, then ? explains them.",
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
            panel(
                frame,
                area,
                &title,
                " Enter shows what it does   Esc cancels ",
                lines,
            );
        }
        Sheet::Review {
            action,
            lines,
            offset,
        } => {
            let (heading, keys) = match action {
                Some(Action::Beacon(_)) => ("Your position", "Y transmits it   Esc cancels"),
                Some(_) => ("Preview", "Y does it   Esc cancels"),
                None => ("Result", "Enter or Esc closes"),
            };
            let title = format!(
                " {heading}   {} / {} ",
                (offset + 1).min(lines.len()),
                lines.len()
            );
            let footer = format!(" {keys}   j/k PgDn/PgUp scroll ");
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

/// Lines in a border, and the keys below it.
pub(super) fn panel(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    footer: &str,
    lines: Vec<Line<'_>>,
) {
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
