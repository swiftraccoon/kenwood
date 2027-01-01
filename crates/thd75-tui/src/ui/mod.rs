//! What is on the screen: the two bands, a page and the last lines.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::widgets::Paragraph;

use crate::app::{App, MainView, Pane};

mod aprs;
mod band;
mod channels;
mod dashboard;
mod dstar;
pub(crate) mod ending;
mod fm_radio;
mod gps;
mod help;
mod map;
mod mcp;
mod review;
mod settings;
mod status_bar;

/// Draw the screen. A prompt, a preview and the help cover all of it.
pub(crate) fn render(app: &App, frame: &mut Frame<'_>) {
    if let Some(sheet) = &app.sheet {
        review::render(sheet, frame);
        return;
    }
    if let Some(offset) = app.help {
        help::render(frame, app.offline, offset);
        return;
    }
    let status = status_bar::lines(app, frame.area().width);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(if app.offline { 0 } else { 6 }),
            Constraint::Min(8),
            Constraint::Length(u16::try_from(status.len()).unwrap_or(u16::MAX)),
        ])
        .split(frame.area());
    // `split` returns one area for each constraint, so the patterns match.
    let [band_area, main_area, status_area] = *chunks else {
        return;
    };

    let band_row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(band_area);
    let [left_band, right_band] = *band_row else {
        return;
    };

    if !app.offline {
        band::render(app, frame, left_band, Pane::BandA);
        band::render(app, frame, right_band, Pane::BandB);
    }

    let main_row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_area);
    let [list_area, detail_area] = *main_row else {
        return;
    };

    match app.main_view {
        MainView::Aprs | MainView::Gps if app.show_map => map::render(app, frame, main_area),
        MainView::Dashboard => dashboard::render(app, frame, main_area),
        MainView::Channels => {
            channels::render(app, frame, list_area, detail_area);
        }
        MainView::SettingsCat => {
            settings::render_cat(app, frame, list_area, detail_area);
        }
        MainView::SettingsMcp => {
            settings::render_mcp(app, frame, list_area, detail_area);
        }
        MainView::Aprs => {
            aprs::render(app, frame, list_area, detail_area);
        }
        MainView::Dstar => {
            dstar::render(app, frame, list_area, detail_area);
        }
        MainView::Gps => {
            gps::render(app, frame, list_area, detail_area);
        }
        MainView::Mcp => {
            mcp::render(app, frame, list_area, detail_area);
        }
        MainView::FmRadio => {
            fm_radio::render(app, frame, list_area, detail_area);
        }
    }

    frame.render_widget(Paragraph::new(status), status_area);
}

fn border_style(app: &App, pane: Pane) -> ratatui::style::Style {
    use ratatui::style::{Color, Style};
    if app.focus == pane {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;

    use kenwood_thd75::types::{AfGainLevel, Frequency, SMeterReading, SquelchLevel};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn screen(app: &App) -> Result<String, Box<dyn std::error::Error>> {
        let mut terminal = Terminal::new(TestBackend::new(240, 54))?;
        let _frame = terminal.draw(|frame| render(app, frame))?;
        Ok(terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(Cell::symbol)
            .collect())
    }

    /// The text of a terminal with 80 columns and 24 lines, whose lines are
    /// joined by a space.
    fn small_screen(app: &App) -> Result<String, Box<dyn std::error::Error>> {
        let mut terminal = Terminal::new(TestBackend::new(80, 24))?;
        let _frame = terminal.draw(|frame| render(app, frame))?;
        let rows = terminal.backend().buffer().content().chunks(80);
        Ok(rows
            .map(|row| row.iter().map(Cell::symbol).collect::<String>())
            .map(|row| row.trim().to_owned())
            .collect::<Vec<_>>()
            .join(" "))
    }

    #[test]
    fn a_long_message_is_complete_on_every_page_of_a_small_terminal() -> TestResult {
        use crate::app::Message;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use kenwood_thd75::MemoryImage;
        use kenwood_thd75::protocol::programming::TOTAL_SIZE;

        let message = "The setting may be written: programming mode stopped in the middle of an \
                       exchange, and the connection was closed; switch the radio off and on, \
                       then connect again. Read the memory again with m, then r.";
        for (keys, page) in [
            ("h", "[q] Quit"),
            ("c", "Channels by number"),
            ("s", "Settings at once"),
            ("S", "Settings in memory"),
            ("a", "What APRS does"),
            ("az", "position"),
            ("d", "Own callsigns"),
            ("g", "GPS Settings"),
            ("m", "Memory of the radio"),
            ("F", "Control it at the radio"),
        ] {
            let mut app = App::new("/dev/cu.usbmodem101".to_owned(), None);
            for key in keys.chars() {
                let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
                let _redraw = app.update(Message::Key(key));
            }
            app.status_message = Some(message.to_owned());
            let shown = small_screen(&app)?;
            assert!(shown.contains(message), "{keys} cuts the message: {shown}");
            assert!(shown.contains(page), "{keys} opens another page: {shown}");
            let _redraw = app.update(Message::Key(KeyEvent::new(
                KeyCode::Esc,
                KeyModifiers::NONE,
            )));
            assert_eq!(app.status_message, None, "Esc leaves the message on {keys}");
        }
        let image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        let mut offline = App::offline("backup.bin".as_ref(), image);
        offline.status_message = Some(message.to_owned());
        let shown = small_screen(&offline)?;
        assert!(shown.contains(message), "a file cuts the message: {shown}");
        Ok(())
    }

    #[test]
    fn the_channels_and_settings_say_when_the_copy_may_be_old() -> TestResult {
        use crate::app::McpState;
        use kenwood_thd75::MemoryImage;
        use kenwood_thd75::protocol::programming::TOTAL_SIZE;

        let image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        let mut app = App::new("script".to_owned(), None);
        for old in [false, true] {
            let loaded = McpState::Loaded {
                image: image.clone(),
                requires_refresh: old,
            };
            let reading = McpState::Reading {
                page: 1,
                total: 1955,
                start: None,
                cached: Some((image.clone(), old)),
            };
            for state in [loaded, reading] {
                app.mcp = state;
                for view in [MainView::Channels, MainView::SettingsMcp] {
                    app.main_view = view;
                    let shown = small_screen(&app)?;
                    assert_eq!(shown.contains("• may be old"), old, "{view:?}: {shown}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn offline_search_order_comparison_and_refresh_are_read_only() -> TestResult {
        use crate::app::Message;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use kenwood_thd75::memory::ChannelEntry;
        use kenwood_thd75::protocol::programming::TOTAL_SIZE;
        use kenwood_thd75::types::{
            ChannelDisplayName, ChannelMode, MemoryChannelBand, MemoryGroup, StoredChannel,
        };
        use kenwood_thd75::{MemoryImage, RegularChannel};

        let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        for number in RegularChannel::all() {
            image.channels_mut().set(&ChannelEntry::empty(number))?;
        }
        let backup = image.clone();
        let group = MemoryGroup::new(2)?;
        for (number, name, hz) in [
            (4, "West", 146_125_000),
            (7, "East", 145_750_000),
            (8, "Base", 145_750_000),
        ] {
            let mut record = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
            record.receive_frequency = Frequency::new(hz);
            record.mode = ChannelMode::Fm;
            let entry = ChannelEntry::new_programmed(
                RegularChannel::new(number)?,
                ChannelDisplayName::new(name)?,
                record,
                MemoryChannelBand::Vhf,
                group,
                false,
            )?;
            image.channels_mut().set(&entry)?;
        }
        image
            .channels_mut()
            .set_group_name(group, &ChannelDisplayName::new("Club")?)?;
        let mut app = App::offline(std::path::Path::new("fixture.bin"), image);
        assert!(
            app.stored_copy.is_none() && app.cmd_tx.is_none(),
            "offline opened a writable path"
        );
        let press = |app: &mut App, key| {
            let _redraw = app.update(Message::Key(KeyEvent::new(key, KeyModifiers::NONE)));
        };
        let east = RegularChannel::new(7)?;
        let base = RegularChannel::new(8)?;
        press(&mut app, KeyCode::Char('o'));
        assert_eq!(
            app.filtered_channels()?,
            [east, base, RegularChannel::new(4)?]
        );
        press(&mut app, KeyCode::Char('o'));
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(app.filtered_channels()?, [base, east]);
        for text in ["/145.75", "/Fm", "/eAsT", "/007"] {
            for key in text.chars() {
                press(&mut app, KeyCode::Char(key));
            }
            press(&mut app, KeyCode::Enter);
            let matches = app.filtered_channels()?;
            assert!(matches.contains(&east), "no match for {text}");
            press(&mut app, KeyCode::Esc);
        }
        assert!(
            screen(&app)?.contains("duplicates"),
            "duplicate mode hidden"
        );
        app.compare(backup.clone());
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(
            app.comparison
                .as_ref()
                .ok_or("missing comparison")?
                .selected,
            1
        );
        let view = screen(&app)?;
        for text in ["Offline", "Memory → backup", "East", "Group 2", "Club"] {
            assert!(view.contains(text), "missing {text}");
        }
        press(&mut app, KeyCode::Char('r'));
        assert!(
            app.confirmed_image().is_some(),
            "offline read replaced the snapshot"
        );
        let mut live = App::new(String::new(), None);
        live.compare(backup.clone());
        assert!(live.update(Message::McpReadComplete(backup)));
        assert!(
            screen(&live)?.contains("Channels, groups and settings are the same."),
            "comparison stayed stale"
        );
        Ok(())
    }

    #[test]
    fn cat_health_is_per_connection_and_reports_missing_latency() -> TestResult {
        use crate::app::Message;
        let mut app = App::new("fixture".to_owned(), None);
        let health = kenwood_thd75::LinkHealth {
            exchanges: 27,
            errors: 3,
            timeouts: 2,
            missed_notifications: 9,
            last_latency: Some(std::time::Duration::from_millis(42)),
            max_latency: Some(std::time::Duration::from_millis(500)),
            restored: 1,
            reconnects: 2,
        };
        assert!(app.update(Message::LinkHealth(health)));
        let observed = screen(&app)?;
        for value in [
            "CAT 27",
            "errors 3",
            "timeouts 2",
            "missed 9",
            "last 42ms",
            "max 500ms",
            "restored 1/2",
        ] {
            assert!(observed.contains(value), "missing {value}");
        }
        assert!(app.update(Message::Disconnected));
        assert!(app.update(Message::Reconnected("replacement".into())));
        assert!(
            screen(&app)?.contains("CAT health unavailable"),
            "old connection counters leaked"
        );
        assert!(app.update(Message::LinkHealth(kenwood_thd75::LinkHealth::default())));
        assert!(
            screen(&app)?.contains("last ?"),
            "unknown latency was fabricated"
        );
        Ok(())
    }

    #[test]
    fn unavailable_observations_remain_distinct_from_observed_off_and_zero() -> TestResult {
        let mut app = App::new("fixture".to_owned(), None);
        app.main_view = MainView::SettingsCat;
        let unknown = screen(&app)?;
        for missing in [
            "BAT:Unavailable",
            "Vol:Unavailable",
            "BT:Unavailable",
            "VOX:Unavailable",
            "ATT: Unavailable",
        ] {
            assert!(unknown.contains(missing), "missing {missing:?}: {unknown}");
        }
        assert!(
            !unknown.contains("0.000 MHz"),
            "missing frequency was fabricated"
        );
        assert!(
            !unknown.contains("ATT: Off"),
            "missing attenuator state became off"
        );

        app.state.band_a.frequency = Some(Frequency::new(146_520_000));
        app.state.band_a.busy = Some(false);
        app.state.band_a.attenuator = Some(false);
        app.state.band_a.squelch = Some(SquelchLevel::OPEN);
        app.state.band_a.s_meter = Some(SMeterReading::ZERO);
        app.state.af_gain = Some(AfGainLevel::ZERO);
        app.state.bluetooth = Some(false);
        app.state.vox = Some(false);
        let observed = screen(&app)?;
        for value in [
            "146.520 MHz",
            "Idle",
            "ATT: Off",
            " S0",
            "SQ0",
            "BT:Off",
            "VOX:Off",
        ] {
            assert!(observed.contains(value), "missing {value:?}: {observed}");
        }
        assert!(
            !observed.contains("Vol:Unavailable"),
            "observed zero gain disappeared"
        );

        app.main_view = MainView::FmRadio;
        let fm = screen(&app)?;
        assert!(
            fm.contains("Status:     Unavailable"),
            "unknown FM state became off: {fm}"
        );
        assert!(
            fm.contains("Control it at the radio"),
            "the page names no way to control it: {fm}"
        );
        Ok(())
    }
}
