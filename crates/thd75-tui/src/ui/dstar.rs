//! The own callsigns, the destinations and the DV Gateway mode of D-STAR.

use kenwood_thd75::memory::dstar::{DstarAccess, DstarReadError, DstarRepeaterList};
use kenwood_thd75::types::{DstarCallsign, DstarSlot};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, Pane};

fn value_line(mark: char, label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::raw(format!(" {mark} ")),
        Span::styled(format!("{label:<17}"), Style::default().fg(Color::DarkGray)),
        Span::styled(value, Style::default().fg(Color::White)),
    ])
}

fn observed(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "Unavailable".to_owned(), |value| value.to_string())
}

fn callsign(value: &DstarCallsign) -> &str {
    if value.is_empty() {
        "none"
    } else {
        value.as_str()
    }
}

/// Both panes fit a terminal of 80 columns and 24 rows.
pub(crate) fn render(app: &App, frame: &mut Frame<'_>, list_area: Rect, detail_area: Rect) {
    let block = Block::default()
        .title(" D-STAR ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Main));
    let mut lines = vec![Line::from(" Own callsigns (Menu 610), > in use")];
    for (number, entry) in (DstarSlot::MIN..).zip(&app.state.dstar_callsigns) {
        let in_use = app.state.dstar_slot.map(DstarSlot::as_raw) == Some(number);
        lines.push(value_line(
            if in_use { '>' } else { ' ' },
            &format!("MY{number}"),
            observed(entry.as_ref()),
        ));
    }
    lines.push(Line::from(" Destination"));
    for (label, band) in [("Band A", &app.state.band_a), ("Band B", &app.state.band_b)] {
        let destination = band.destination.as_ref().map(callsign);
        lines.push(value_line(' ', label, observed(destination)));
    }
    lines.push(Line::from(" DV Gateway: mode and own callsign"));
    let mode = observed(app.state.dstar_gateway_mode);
    lines.push(value_line(' ', "Menu 650", mode));
    let own = stored(app, |access| {
        let selected = access.my_callsign()?;
        Ok(selected.as_ref().map_or("none", callsign).to_owned())
    });
    lines.push(value_line(' ', "Menu 651", own));
    let repeaters = stored(app, |access| {
        let count = access.repeater_count(DstarRepeaterList::Repeaters)?;
        Ok(format!("{count} repeaters"))
    });
    lines.push(value_line(' ', "Repeater list", repeaters));
    frame.render_widget(Paragraph::new(lines).block(block), list_area);
    render_changes(app, frame, detail_area);
}

/// A value from the memory image, which the user has to read first.
fn stored(app: &App, read: impl Fn(&DstarAccess<'_>) -> Result<String, DstarReadError>) -> String {
    app.confirmed_image().map_or_else(
        || "Not read yet: m, r".to_owned(),
        |image| read(&image.dstar()).unwrap_or_else(|error| format!("Error: {error}")),
    )
}

fn render_changes(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let block = Block::default()
        .title(" Change them ")
        .borders(Borders::ALL)
        .border_style(super::border_style(app, Pane::Detail));
    let lines = [
        " At the radio, or with thd75-repl:",
        "",
        " callsign 1 W1AW D75A",
        "   stores an own callsign and its memo",
        " slot 2",
        "   chooses the one in use",
        " help urcall",
        "   says how to link a reflector",
        " dstar start W1AW",
        "   checks the modem of Terminal Mode",
    ]
    .map(Line::from);
    frame.render_widget(Paragraph::new(lines.to_vec()).block(block), area);
}
