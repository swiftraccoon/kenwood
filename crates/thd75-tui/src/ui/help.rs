//! The help page, over the whole screen.

use ratatui::Frame;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::help_text::{HelpLine, KEY_COLUMN, lines};

/// Draw the help from line `offset` on.
pub(super) fn render(frame: &mut Frame<'_>, offline: bool, offset: usize) {
    let area = frame.area();
    let help = lines(offline);
    let title = format!(" Help   {} / {} ", offset + 1, help.len());
    let visible = help
        .iter()
        .skip(offset)
        .take(usize::from(area.height))
        .map(line)
        .collect();
    super::review::panel(
        frame,
        area,
        &title,
        " j/k PgDn/PgUp scroll   ? or Esc close ",
        visible,
    );
}

fn line(line: &HelpLine) -> Line<'static> {
    match line {
        HelpLine::Section(name) => Line::styled(
            format!(" {name}"),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        HelpLine::Keys(words, text) => Line::from(vec![
            Span::styled(
                format!(" {words:<KEY_COLUMN$} "),
                Style::default().fg(Color::Yellow),
            ),
            Span::raw(text.clone()),
        ]),
        HelpLine::Text(text) => Line::raw(format!(" {text}")),
        HelpLine::Blank => Line::default(),
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;

    use kenwood_thd75::MemoryImage;
    use kenwood_thd75::protocol::programming::TOTAL_SIZE;

    use crate::app::{App, Message};
    use crate::help_text::{self, HelpLine, lines};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const COLUMNS: u16 = 80;

    fn press(app: &mut App, keys: &str) {
        for key in keys.chars() {
            let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
            let _redraw = app.update(Message::Key(key));
        }
    }

    /// The rows of a small terminal.
    fn screen(app: &App) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let mut terminal = Terminal::new(TestBackend::new(COLUMNS, 24))?;
        let _frame = terminal.draw(|frame| crate::ui::render(app, frame))?;
        let cells = terminal.backend().buffer().content();
        Ok(cells
            .chunks(usize::from(COLUMNS))
            .map(|row| row.iter().map(Cell::symbol).collect())
            .collect())
    }

    #[test]
    fn every_line_fits_between_the_borders() {
        for offline in [false, true] {
            for line in lines(offline) {
                assert!(
                    super::line(&line).width() + 2 <= usize::from(COLUMNS),
                    "{line:?} is too long"
                );
            }
        }
    }

    #[test]
    fn it_opens_at_what_is_on_the_screen() -> TestResult {
        for (keys, section) in [
            ("", "Everywhere"),
            ("F", "Everywhere"),
            ("c2", help_text::BANDS),
            ("c", help_text::CHANNELS),
            ("s", help_text::SETTINGS),
            ("S", help_text::SETTINGS),
            ("a", help_text::APRS),
            ("az", help_text::MAP),
            ("d", help_text::DSTAR),
            ("g", help_text::GPS),
            ("m", help_text::MEMORY),
        ] {
            let mut app = App::with_cache_path("script".into(), None);
            press(&mut app, keys);
            press(&mut app, "?");
            let rows = screen(&app)?;
            let first = rows.get(1).ok_or("no first line")?;
            assert_eq!(
                first.trim_matches(['│', ' ']),
                section,
                "the help of {keys:?} begins elsewhere"
            );
        }
        Ok(())
    }

    #[test]
    fn its_end_can_be_reached_and_q_closes_only_the_help() -> TestResult {
        let mut app = App::with_cache_path("script".into(), None);
        press(&mut app, "?");
        let end = KeyEvent::new(KeyCode::End, KeyModifiers::NONE);
        let _redraw = app.update(Message::Key(end));
        let rows = screen(&app)?;
        let Some(HelpLine::Text(last)) = lines(false).pop() else {
            return Err("the help ends without a text".into());
        };
        assert!(
            rows.iter().any(|row| row.contains(&last)),
            "{last:?} is not on the screen: {rows:#?}"
        );
        press(&mut app, "q");
        assert_eq!(app.help, None, "the help is still open");
        assert!(!app.should_quit, "q ended the program");
        Ok(())
    }

    #[test]
    fn each_key_under_pages_opens_another_page() {
        let mut pages = Vec::new();
        let help = lines(false);
        let keys = help
            .iter()
            .skip_while(|line| **line != HelpLine::Section("Pages"))
            .skip(1)
            .take_while(|line| !matches!(line, HelpLine::Section(_)));
        for line in keys {
            if let HelpLine::Keys(key, _) = line
                && !key.is_empty()
            {
                let mut app = App::with_cache_path("script".into(), None);
                press(&mut app, key);
                assert!(!pages.contains(&app.main_view), "{key} opens no new page");
                pages.push(app.main_view);
            }
        }
        assert_eq!(pages.len(), 9, "the help lacks a page: {pages:?}");
    }

    #[test]
    fn the_keys_of_the_help_without_a_radio_need_none() -> TestResult {
        let image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        for line in lines(true) {
            let HelpLine::Keys(keys, _) = line else {
                continue;
            };
            for key in keys.split(' ').filter(|key| key.len() == 1) {
                let mut app = App::offline("backup.bin".as_ref(), image.clone());
                press(&mut app, key);
                assert_eq!(app.status_message, None, "{key} is refused");
            }
        }
        Ok(())
    }
}
