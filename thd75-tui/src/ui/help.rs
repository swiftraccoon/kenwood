use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

pub(crate) fn render(frame: &mut Frame<'_>, offline: bool) {
    let area = centered_rect(80, 80, frame.area());

    // Clear the area behind the popup
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(" Keybindings ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

    if offline {
        let lines = vec![
            header("Read-only snapshot"),
            binding("c / S / m", "Channels / settings / comparison"),
            binding("j / k", "Next / previous row"),
            binding("g / G", "First / last channel"),
            binding("/", "Find name, number, MHz or mode"),
            binding("Enter / Esc", "Keep / clear search"),
            binding("o", "Order by number, MHz, name or group"),
            binding("x", "Toggle repeated frequency/mode pairs"),
            binding("?", "Close help"),
            binding("q / Ctrl-C", "Quit"),
        ];
        frame.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    let lines = vec![
        header("Navigation"),
        binding("h", "Live dashboard"),
        binding("Tab / Shift-Tab", "Cycle pane focus"),
        binding("1-4", "Jump to pane (BandA/B/Main/Detail)"),
        binding("c/s/S/a/d/g/m/F", "Switch view"),
        Line::from(""),
        header("Channel List"),
        binding("j/k", "Navigate"),
        binding("g / G", "First / last"),
        binding("Enter", "Tune target band"),
        binding("e / :", "Edit selection / channel operations and recovery"),
        binding("/", "Find name, number, MHz or mode"),
        binding("o / x", "Cycle order / duplicate pairs"),
        binding("Esc", "Clear filter"),
        Line::from(""),
        header("Band Pane"),
        binding("f / R", "Enter MHz / restore direct tune"),
        binding("k/j", "Step freq up/down"),
        binding("p", "Cycle power (H/M/L/EL)"),
        binding("t", "Toggle attenuator"),
        binding("[ / ]", "Squelch down/up"),
        Line::from(""),
        header("Settings"),
        binding("Enter", "Toggle setting"),
        binding("+ / -", "Adjust value"),
        Line::from(""),
        header("APRS"),
        binding("a", "Toggle APRS with automatic replies off"),
        binding("z", "Map and history from APRS or GPS"),
        binding("j/k", "Navigate station list"),
        binding("M", "Compose message to station"),
        binding("b", "Review one public RF position report"),
        Line::from(""),
        header("GPS"),
        binding("g", "Toggle GPS on/off (on GPS panel)"),
        binding("p", "Toggle PC output (on GPS panel)"),
        Line::from(""),
        header("D-STAR"),
        binding("d", "Show Terminal modem check instructions"),
        binding("C", "Set CQ (URCALL = CQCQCQ)"),
        binding("u", "Set URCALL (prompt)"),
        binding("r", "Prepare reflector link (prompt)"),
        binding("U", "Prepare reflector unlink"),
        Line::from(""),
        header("FM Radio"),
        binding("F", "Switch to FM Radio panel"),
        binding("f", "Show FM control availability"),
        Line::from(""),
        header("MCP"),
        binding("j/k", "Browse --compare differences"),
        binding("r", "Read memory from radio"),
        binding("S", "Edit settings with live page comparison"),
        Line::from(""),
        header("Global"),
        binding("?", "This help"),
        binding("q / Ctrl-C", "Quit"),
    ];

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn header(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("  {text}"),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    ))
}

fn binding(key: &str, desc: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("    {key:<20}"), Style::default().fg(Color::Yellow)),
        Span::styled(desc.to_string(), Style::default().fg(Color::White)),
    ])
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    // `Layout::split` returns exactly one `Rect` per constraint, so
    // both destructures always match; the fallbacks only guard the
    // impossible shape.
    let [_, middle, _] = *vertical else {
        return area;
    };

    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(middle);
    let [_, centered, _] = *horizontal else {
        return area;
    };
    centered
}
