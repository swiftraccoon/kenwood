//! Drive keyboard previews against a private snapshot and a bounded command queue.

use super::*;
use crate::app::{MainView, Message, Pane};
use crate::event::command_channel;
use crossterm::event::{KeyEvent, KeyModifiers};
use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::{MemoryImage, RegularChannel};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use tokio::sync::mpsc;

type TestResult = Result<(), Failure>;

fn fixture() -> Result<(App, mpsc::Receiver<RadioCommand>), Failure> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    for slot in RegularChannel::all() {
        image.channels_mut().set(&ChannelEntry::empty(slot))?;
    }
    let mut app = App::with_cache_path("script".into(), None);
    let (messages, _received) = mpsc::unbounded_channel();
    let (sender, commands) = command_channel(messages);
    app.cmd_tx = Some(sender);
    app.connected = true;
    app.mcp = McpState::Loaded {
        image,
        requires_refresh: false,
    };
    Ok((app, commands))
}

fn key(app: &mut App, code: KeyCode) {
    let _redraw = app.update(Message::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn type_line(app: &mut App, text: &str) {
    for ch in text.chars() {
        key(app, KeyCode::Char(ch));
    }
    key(app, KeyCode::Enter);
}

fn screen(app: &App) -> Result<String, Failure> {
    let mut terminal = Terminal::new(TestBackend::new(100, 28))?;
    let _frame = terminal.draw(|frame| crate::ui::render(app, frame))?;
    Ok(terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(Cell::symbol)
        .collect())
}

fn plan(app: &App, text: &str) -> Result<Box<ChannelPlan>, Failure> {
    let result = preview(app, Prompt::Channels, text)?;
    match result {
        Sheet::Review {
            action: Some(Action::Channels(plan)),
            ..
        } => Ok(plan),
        _ => Err(format!("missing plan for {text}").into()),
    }
}

fn apply(app: &mut App, text: &str) -> TestResult {
    let plan = plan(app, text)?;
    let McpState::Loaded { image, .. } = &mut app.mcp else {
        return Err("missing image".into());
    };
    plan.apply_to_image(image)?;
    Ok(())
}

#[test]
fn frequency_entry_requires_review_and_keeps_selected_band() -> TestResult {
    for (pane, args, expected) in [
        (
            Pane::BandA,
            "f146.905",
            Tune::Direct(Band::A, Frequency::new(146_905_000)),
        ),
        (
            Pane::BandB,
            "f145.245",
            Tune::Direct(Band::B, Frequency::new(145_245_000)),
        ),
        (
            Pane::BandB,
            "f223.520 dv-mcp",
            Tune::DvMcp(Frequency::new(223_520_000)),
        ),
        (
            Pane::BandA,
            "f145.250 steps",
            Tune::Steps(Band::A, Frequency::new(145_250_000)),
        ),
    ] {
        let (mut app, mut rx) = fixture()?;
        app.focus = pane;
        type_line(&mut app, args);
        let output = screen(&app)?;
        assert!(
            output.contains("Review changes") && output.contains("Y confirm"),
            "{output}"
        );
        key(&mut app, KeyCode::Enter);
        assert!(rx.try_recv().is_err(), "Enter bypassed review");
        key(&mut app, KeyCode::Char('Y'));
        key(&mut app, KeyCode::Char('Y'));
        let RadioCommand::Reviewed(action) = rx.try_recv()? else {
            return Err("wrong command".into());
        };
        assert!(
            matches!(*action, Action::Tune(value) if value == expected),
            "{action:?}"
        );
        assert!(rx.try_recv().is_err(), "duplicate queued");
    }
    Ok(())
}

#[test]
fn malformed_selections_and_tuning_never_offer_a_write() -> TestResult {
    let (app, mut rx) = fixture()?;
    for args in [
        "",
        "145.25 extra",
        "223.5 dv-mcp",
        "1e2",
        "145.25 direct junk",
    ] {
        assert!(
            preview(&app, Prompt::Frequency(Band::A), args).is_err(),
            "{args}"
        );
    }
    for args in [
        "create 1000 hz=144000000 band=vhf",
        "delete 5-2",
        "bulk 1,1 name=bad",
        "create 1 hz=0 band=vhf",
        "create 1 hz=145000000",
        "create 1 band=vhf hz=123 hz=234",
        "create 1 hz=145000000 band=vhf tx=145200000 offset=100000",
        "group 99=bad",
        "create 5 hz=145000000 band=vhf signaling=bad",
        "bulk 1-3,3 lockout=on",
    ] {
        assert!(preview(&app, Prompt::Channels, args).is_err(), "{args}");
    }
    assert!(rx.try_recv().is_err(), "malformed request reached radio");
    Ok(())
}

#[test]
fn channel_confirmation_updates_only_after_success_and_blocks_after_failure() -> TestResult {
    let (mut app, mut rx) = fixture()?;
    let number = RegularChannel::new(42)?;
    let operation = ":create 42 band=vhf hz=145240000 name=Club%20West shift=minus offset=600000";
    type_line(&mut app, operation);
    let output = screen(&app)?;
    for label in [
        "- 42",
        "Club West",
        "145240000",
        "600000",
        "Pages in write order",
    ] {
        assert!(output.contains(label), "missing {label} in {output}");
    }
    key(&mut app, KeyCode::Esc);
    assert!(rx.try_recv().is_err(), "cancel wrote channel");
    type_line(&mut app, operation);
    key(&mut app, KeyCode::Char('Y'));
    let RadioCommand::Reviewed(action) = rx.try_recv()? else {
        return Err("expected plan".into());
    };
    assert!(
        app.confirmed_image()
            .ok_or("missing image")?
            .channels()
            .get(number)?
            .programmed()
            .is_none(),
        "preview leaked into image"
    );
    assert!(app.update(Message::Completed {
        action,
        result: Ok("verified".into())
    }));
    assert_eq!(
        app.confirmed_image()
            .ok_or("missing image")?
            .channels()
            .name(number)?
            .as_str(),
        "Club West"
    );
    key(&mut app, KeyCode::Esc);
    app.main_view = MainView::Channels;
    type_line(&mut app, "e name=Wrong");
    key(&mut app, KeyCode::Char('Y'));
    let RadioCommand::Reviewed(action) = rx.try_recv()? else {
        return Err("expected edit".into());
    };
    assert!(app.update(Message::Completed {
        action,
        result: Err("page mismatch".into())
    }));
    assert_eq!(
        app.confirmed_image()
            .ok_or("missing image")?
            .channels()
            .name(number)?
            .as_str(),
        "Club West"
    );
    key(&mut app, KeyCode::Esc);
    type_line(&mut app, ":delete 42");
    key(&mut app, KeyCode::Char('Y'));
    assert!(rx.try_recv().is_err(), "stale image allowed another write");
    assert!(
        screen(&app)?.contains("Refresh memory"),
        "missing refresh guidance"
    );
    Ok(())
}

#[test]
fn batch_move_sort_group_and_duplicates_preserve_slot_intent() -> TestResult {
    let (mut app, _rx) = fixture()?;
    apply(&mut app, "create 7 band=vhf hz=145125000 name=West")?;
    apply(&mut app, "copy 7 8")?;
    apply(&mut app, "edit 8 name=East signaling=tone tone=100.0")?;
    apply(&mut app, "bulk 7-8 group=2 lockout=on")?;
    apply(&mut app, "group 2=Club")?;
    apply(&mut app, "sort name 7-8")?;
    let slots = app.confirmed_image().ok_or("no image")?.channels();
    let entry = slots.get(RegularChannel::new(7)?)?;
    assert_eq!(entry.name().as_str(), "East");
    assert_eq!(entry.flag().scan_lockout(), Some(true));
    assert_eq!(
        entry.flag().group(),
        Some(kenwood_thd75::types::MemoryGroup::new(2)?)
    );
    apply(&mut app, "reorder 7=8 8=7")?;
    apply(&mut app, "move 8 12")?;
    apply(&mut app, "resolve keep 12 remove 7")?;
    assert_eq!(app.filtered_channels()?, vec![RegularChannel::new(12)?]);
    apply(&mut app, "delete 12")?;
    assert!(app.filtered_channels()?.is_empty(), "delete left a channel");
    Ok(())
}

#[test]
fn selected_csv_lines_are_previewed_without_modifying_the_source() -> TestResult {
    let (mut app, _rx) = fixture()?;
    let directory = std::env::temp_dir().join(format!("thd75-tui-csv-{}", std::process::id()));
    std::fs::create_dir(&directory)?;
    let path = directory.join("Local Club.csv");
    let write = std::fs::write(
        &path,
        concat!(
            "Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,Location,County,State,Modes,Digital Access\n",
            "145.100000,144.50000,-,100.0,CSQ,W1AW,Example,,,FM ,\n",
            "145.120000,144.52000,-,100.0,CSQ,W2AW,Example,,,FM ,\n",
        ),
    );
    let encoded = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace(' ', "%20");
    let result = (|| -> TestResult {
        write?;
        apply(&mut app, &format!("import {encoded} 2=12 3=13"))?;
        apply(&mut app, "edit 12 offset=500000")?;
        let change = plan(&app, &format!("correct {encoded} 12=input"))?;
        assert_eq!(change.changes().len(), 1);
        let row = change.changes().first().ok_or("missing correction")?;
        assert_eq!(
            row.after()
                .programmed()
                .ok_or("empty target")?
                .transmit_offset_or_frequency
                .as_hz(),
            600_000
        );
        let current = app
            .confirmed_image()
            .ok_or("missing image")?
            .channels()
            .get(RegularChannel::new(12)?)?;
        assert_eq!(
            current
                .programmed()
                .ok_or("empty source")?
                .transmit_offset_or_frequency
                .as_hz(),
            500_000
        );
        Ok(())
    })();
    std::fs::remove_file(path)?;
    std::fs::remove_dir(directory)?;
    result
}
