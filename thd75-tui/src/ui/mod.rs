use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};

use crate::app::{App, MainView, Pane};

mod aprs;
mod band;
mod channels;
mod dashboard;
mod dstar;
mod fm_radio;
mod gps;
mod help;
mod map;
mod mcp;
mod review;
mod settings;
mod status_bar;

/// Render the full TUI frame.
pub(crate) fn render(app: &App, frame: &mut Frame<'_>) {
    if let Some(sheet) = &app.sheet {
        review::render(sheet, frame);
        return;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(if app.offline { 0 } else { 6 }),
            Constraint::Min(8),    // Main content row
            Constraint::Length(2), // Connection and CAT health
        ])
        .split(frame.area());
    // `Layout::split` returns exactly one `Rect` per constraint, so
    // these destructures always match; the `else` arms only guard the
    // impossible shape without panicking mid-render.
    let [band_area, main_area, status_area] = *chunks else {
        return;
    };

    // Band row: split horizontally for Band A and Band B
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

    // Main content row: split for list + detail
    let main_row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_area);
    let [list_area, detail_area] = *main_row else {
        return;
    };

    // Main content + Detail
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

    // Status bar
    status_bar::render(app, frame, status_area);

    // Help overlay (on top of everything)
    if app.show_help {
        help::render(frame, app.offline);
    }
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
            app.cache_path.is_none() && app.cmd_tx.is_none(),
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
        for text in ["Offline", "Snapshot → backup", "East", "Group 2", "Club"] {
            assert!(view.contains(text), "missing {text}");
        }
        press(&mut app, KeyCode::Char('r'));
        assert!(
            app.confirmed_image().is_some(),
            "offline read replaced the snapshot"
        );
        let mut live = App::with_cache_path(String::new(), None);
        live.compare(backup.clone());
        assert!(live.update(Message::McpReadComplete(backup.as_raw().to_vec())));
        assert!(
            screen(&live)?.contains("No channel, group or menu changes"),
            "comparison stayed stale"
        );
        Ok(())
    }

    #[test]
    fn cat_health_is_per_connection_and_reports_missing_latency() -> TestResult {
        use crate::app::Message;
        let mut app = App::with_cache_path("fixture".to_owned(), None);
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
        let mut app = App::with_cache_path("fixture".to_owned(), None);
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
            !unknown.contains("0.000000 MHz"),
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
            "146.520000 MHz",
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
            !fm.contains("Toggle FM"),
            "unavailable control was advertised"
        );
        Ok(())
    }
}
