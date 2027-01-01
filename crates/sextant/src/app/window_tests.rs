// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Tests of the whole window. egui draws it in memory, and a test reads its
//! words and clicks its buttons as a screen reader does. Nothing appears on the
//! screen, and the files are in a temporary directory.

use dstar_gateway_core::types::{Module, StreamId};
use eframe::egui;
use egui::accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};

use super::App;
use crate::audio::{AudioCommand, AudioHandle, AudioMailbox, AudioRequests, AudioStatus, Progress};
use crate::session::{
    ConnStatus, ControlState, RxRoute, SessionCommand, SessionEvent, SessionEvents, SessionHandle,
};
use crate::settings::Settings;
use crate::ui::Page;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The window, and the ends of its channels that otherwise belong to the
/// session and to the audio thread.
struct Window {
    context: egui::Context,
    app: App,
    /// Whether the window gets the keys.
    focused: bool,
    /// What was drawn last.
    nodes: Vec<(NodeId, Node)>,
    commands: mpsc::Receiver<SessionCommand>,
    stops: watch::Receiver<ControlState>,
    events: SessionEvents,
    requests: AudioRequests,
    reports: AudioMailbox,
    files: TempDir,
}

impl Window {
    /// Starts the program with these settings in its file.
    fn open(settings: &Settings) -> Result<Self, Box<dyn std::error::Error>> {
        let files = tempfile::tempdir()?;
        settings.save(Some(files.path()))?;
        let context = egui::Context::default();
        context.enable_accesskit();
        let (session, commands, stops) = SessionHandle::channel();
        let events = SessionEvents::default();
        let (audio, reports, requests) = AudioHandle::test_handle();
        let app = App::new(
            &context,
            Some(files.path().to_owned()),
            session,
            events.clone(),
            audio,
            reports.clone(),
            None,
        );
        let mut window = Self {
            context,
            app,
            focused: true,
            nodes: Vec::new(),
            commands,
            stops,
            events,
            requests,
            reports,
            files,
        };
        window.draw(Vec::new());
        Ok(window)
    }

    /// Lets the window work on these events. It is drawn a second time to show
    /// what they changed.
    fn draw(&mut self, events: Vec<egui::Event>) {
        for events in [events, Vec::new()] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 680.0),
                )),
                events,
                focused: self.focused,
                ..egui::RawInput::default()
            };
            let mut output = self.context.run_ui(input, |ui| {
                self.app.take_reports(ui.ctx());
                self.app.show(ui);
            });
            // egui panics if textures are dropped that nobody has painted.
            output.textures_delta.clear();
            self.nodes = output
                .platform_output
                .accesskit_update
                .map(|update| update.nodes)
                .unwrap_or_default();
        }
    }

    /// Lets the session tell the window something.
    fn receive(&mut self, event: SessionEvent) {
        let _ready = self.events.send(event);
        self.draw(Vec::new());
    }

    /// Lets the audio thread report whether audio is sent.
    fn transmits(&mut self, active: bool) {
        self.reports.send(AudioStatus::Transmitting(active));
        self.draw(Vec::new());
    }

    /// How often a transmission of the microphone was asked for since the last
    /// call.
    fn starts(&self) -> usize {
        self.requests
            .commands()
            .iter()
            .filter(|command| matches!(command, AudioCommand::StartTx))
            .count()
    }

    /// Moves the space bar. A key that is down and goes down again is repeated
    /// by the system.
    fn space(&mut self, pressed: bool) {
        self.draw(vec![key(egui::Key::Space, pressed)]);
    }

    /// How many labels have this text in them. The parts of a label repeat its
    /// text and do not count.
    fn labels(&self, text: &str) -> usize {
        self.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Label)
            .filter_map(|(_, node)| node.value())
            .filter(|value| value.contains(text))
            .count()
    }

    /// What the page says about the link and who transmits. For the own
    /// transmission it is how to end it, without the time before that.
    fn headline(&self) -> Vec<&str> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Label)
            .filter_map(|(_, node)| node.value())
            .filter_map(|value| match value {
                "NOT LINKED" | "LINKING" | "UNLINKING" | "LISTENING" | "NOW RECEIVING" => {
                    Some(value)
                }
                _ => value
                    .split(" · ")
                    .find(|part| *part == "click TX ACTIVE to end"),
            })
            .collect()
    }

    /// The buttons with this label.
    fn buttons(&self, label: &str) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.label() == Some(label))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Clicks the only button with this label.
    fn click(&mut self, label: &str) -> Result<(), String> {
        let buttons = self.buttons(label);
        let [target_node] = *buttons.as_slice() else {
            return Err(format!("{} buttons are called {label:?}", buttons.len()));
        };
        self.draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        })]);
        Ok(())
    }

    /// Clicks this place with the mouse.
    fn click_at(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.draw(vec![
            egui::Event::PointerMoved(pos),
            button(true),
            button(false),
        ]);
    }
}

/// A key goes down or up.
const fn key(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The settings of an operator who has entered a callsign.
fn with_callsign() -> Settings {
    Settings {
        callsign: "w1aw ".to_owned(),
        ..Settings::default()
    }
}

/// A link to module C of POLARIS.
fn linked() -> SessionEvent {
    SessionEvent::Status(ConnStatus::Connected {
        reflector: "POLARIS".to_owned(),
        module: 'C',
    })
}

#[test]
fn without_a_callsign_nothing_goes_out_and_the_window_asks_for_it() -> TestResult {
    let mut window = Window::open(&Settings::default())?;
    assert!(window.app.callsign.is_empty(), "nobody has entered one");
    let request = "Enter your amateur radio callsign";
    assert_eq!(window.labels(request), 1, "the page");
    assert!(window.buttons("⌕ Open directory").is_empty(), "too early");

    window.click("POLARIS C")?;
    window.click("↻")?;
    let refusal = "The list of the DPlus login server needs your callsign; click SET CALLSIGN";
    assert_eq!(
        window.labels(refusal),
        2,
        "the sheet, and the strip behind it"
    );
    window.click("POLARIS  ·  DExtra  ·  127.0.0.1  ·  local list")?;
    let refusal = "A link needs your callsign; click SET CALLSIGN";
    assert_eq!(window.labels(refusal), 1, "the strip");
    assert!(window.commands.try_recv().is_err(), "something goes out");

    window.click("SET CALLSIGN")?;
    window.app.callsign = "W1AW PORTABLE".to_owned();
    window.click("Done")?;
    assert_eq!(window.labels(request), 0, "the page asks no more");
    window.app.try_connect();
    window.draw(Vec::new());
    let refusal = "A link needs your callsign, and \"W1AW PORTABLE\" is none";
    assert_eq!(window.labels(refusal), 1, "what is wrong with it");
    assert!(window.commands.try_recv().is_err(), "something goes out");
    Ok(())
}

#[test]
fn a_click_on_a_reflector_links_to_it() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    let first = window.commands.try_recv()?;
    assert!(
        matches!(&first, SessionCommand::RefreshDirectory(callsign) if callsign.to_string() == "W1AW"),
        "the list of the login server: {first:?}"
    );
    window.click("⌕ Open directory")?;
    let progress = "loading the list of the DPlus login server…";
    assert_eq!(window.labels(progress), 1, "the line below the reflectors");
    window.click("POLARIS  ·  DExtra  ·  127.0.0.1  ·  local list")?;
    let second = window.commands.try_recv()?;
    assert!(
        matches!(&second, SessionCommand::Connect(link) if link.callsign().to_string() == "W1AW"),
        "the link: {second:?}"
    );
    assert!(window.commands.try_recv().is_err(), "nothing else");
    Ok(())
}

#[test]
fn a_click_beside_the_reflectors_closes_them_and_does_nothing_else() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    let list = "Reflectors";
    assert_eq!(window.labels(list), 0, "not open at first");
    window.click("⌕ Open directory")?;
    assert_eq!(window.labels(list), 1, "the button opens the list");
    window.click_at(egui::pos2(290.0, 138.0));
    assert_eq!(window.labels(list), 1, "a click on its title");

    // The dark area covers the button of the other page.
    let debug = egui::pos2(800.0, 27.0);
    window.click_at(debug);
    assert_eq!(window.labels(list), 0, "a click beside the list");
    assert_eq!(window.app.page, Page::Operator, "the button beneath");
    window.click_at(debug);
    assert_eq!(window.app.page, Page::Debug, "it gets the next click");
    Ok(())
}

#[test]
fn a_click_ends_what_a_click_began_and_the_space_bar_does_not() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    window.app.wav_path = "recorded.wav".to_owned();
    for case in ["voice", "file", "silence"] {
        match case {
            "voice" => window.click("TRANSMIT")?,
            "file" => window.app.transmit_wav(),
            _ => window.app.transmit_silence(),
        }
        let voice = case == "voice";
        assert_eq!(window.starts(), usize::from(voice), "{case}: the click");
        let progress = (!voice).then(Progress::default);
        window.reports.send(AudioStatus::TxProgress(progress));
        window.transmits(true);
        assert_eq!(window.labels("click TX ACTIVE to end"), 1, "{case}");
        let stops = window.requests.stops();
        window.space(true);
        window.space(false);
        assert_eq!(window.starts(), 0, "{case}: the key");
        assert_eq!(window.requests.stops(), stops, "{case}: the key");
        let hint = window.labels("Your voice is not sent while a file or the silence is");
        assert_eq!(hint, usize::from(!voice), "{case}: the strip");
        window.click("TX ACTIVE")?;
        assert_eq!(window.requests.stops(), stops + 1, "{case}: the click");
        window.reports.send(AudioStatus::TxProgress(None));
        window.transmits(false);
        window.app.last_error = None;
    }
    Ok(())
}

#[test]
fn the_space_bar_ends_what_it_began_and_a_click_does_not() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    window.space(true);
    assert_eq!(window.starts(), 1, "the key goes down");
    window.transmits(true);
    assert_eq!(window.labels("release SPACE to end"), 1, "what to do");
    let stops = window.requests.stops();
    window.space(true);
    window.click("TX ACTIVE")?;
    assert_eq!(window.requests.stops(), stops, "the key is still down");
    window.space(false);
    assert_eq!(window.requests.stops(), stops + 1, "the key goes up");
    window.transmits(false);
    assert_eq!(window.starts(), 0, "one transmission");
    Ok(())
}

#[test]
fn a_space_bar_that_is_held_asks_once_even_if_it_is_refused() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    for _ in 0..3 {
        window.space(true);
    }
    assert_eq!(window.starts(), 1, "it goes down once");
    window.space(false);
    window.space(true);
    assert_eq!(window.starts(), 1, "it goes down again");
    Ok(())
}

#[test]
fn a_file_that_begins_while_the_space_bar_is_down_is_not_its_own() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    window.space(true);
    assert_eq!(window.starts(), 1, "without a microphone it is refused");
    let progress = Some(Progress::default());
    window.reports.send(AudioStatus::TxProgress(progress));
    window.transmits(true);
    assert_eq!(window.labels("click TX ACTIVE to end"), 1, "what to do");
    let stops = window.requests.stops();
    window.space(false);
    assert_eq!(window.requests.stops(), stops, "the key goes up");
    window.click("TX ACTIVE")?;
    assert_eq!(window.requests.stops(), stops + 1, "the click");
    Ok(())
}

#[test]
fn a_transmission_of_the_space_bar_ends_when_the_keys_go_elsewhere() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    for hidden in [false, true] {
        window.focused = true;
        window.space(true);
        assert_eq!(window.starts(), 1, "hidden: {hidden}");
        window.transmits(true);
        let stops = window.requests.stops();
        if hidden {
            // A hidden window is not drawn.
            window.context.input_mut(|input| input.raw.focused = false);
            window.app.take_reports(&window.context);
        } else {
            window.focused = false;
            window.draw(vec![egui::Event::WindowFocused(false)]);
        }
        assert_eq!(window.requests.stops(), stops + 1, "hidden: {hidden}");
        window.space(false);
        assert_eq!(window.requests.stops(), stops + 1, "once, hidden: {hidden}");
        window.transmits(false);
    }
    Ok(())
}

#[test]
fn a_space_in_a_field_begins_nothing_and_a_release_there_ends() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    let field = window
        .nodes
        .iter()
        .find(|(_, node)| node.placeholder() == Some("at most 20 characters"))
        .map(|(id, _)| *id)
        .ok_or("the field of the text is missing")?;
    let focus = egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: field,
        data: None,
    });
    window.draw(vec![focus.clone()]);
    window.space(true);
    assert_eq!(window.starts(), 0, "a space in the text");
    window.space(false);
    window.draw(vec![key(egui::Key::Escape, true)]);
    window.space(true);
    assert_eq!(window.starts(), 1, "outside of the field");
    window.transmits(true);
    let stops = window.requests.stops();
    window.draw(vec![focus]);
    window.space(false);
    assert_eq!(window.requests.stops(), stops + 1, "released in the field");
    Ok(())
}

#[test]
fn the_debug_page_sends_silence_and_stops_every_transmission() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    window.click("DEBUG")?;
    let _before = window.requests.commands();
    window.click("TX silence 2s")?;
    let commands = window.requests.commands();
    assert!(
        matches!(commands.as_slice(), [AudioCommand::TransmitSilence]),
        "{commands:?}"
    );
    window.space(true);
    window.transmits(true);
    let stops = window.requests.stops();
    window.click("Stop transmission")?;
    assert_eq!(window.requests.stops(), stops + 1, "one of the space bar");
    Ok(())
}

#[test]
fn nobody_is_heard_any_more_after_a_link_that_is_made_again_at_once() -> TestResult {
    let connecting = SessionEvent::Status(ConnStatus::Connecting {
        peer: "127.0.0.1:30001".parse()?,
    });
    let mut window = Window::open(&with_callsign())?;
    window.receive(linked());
    window.receive(SessionEvent::VoiceStart {
        stream_id: StreamId::new(1).ok_or("0 is no stream")?,
        from: "N0CALL".to_owned(),
        route: RxRoute::default(),
    });
    assert_eq!(window.labels("NOW RECEIVING"), 1, "the station");

    // All of it comes before the window is drawn again.
    for event in [
        SessionEvent::Status(ConnStatus::Disconnected),
        connecting,
        linked(),
    ] {
        let _ready = window.events.send(event);
    }
    window.draw(Vec::new());
    assert_eq!(window.labels("NOW RECEIVING"), 0, "its link has ended");
    assert_eq!(window.labels("LISTENING"), 1, "the new link");
    Ok(())
}

#[test]
fn the_page_shows_the_link_first_and_then_who_transmits() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    let connecting = ConnStatus::Connecting {
        peer: "127.0.0.1:30001".parse()?,
    };
    let connected = ConnStatus::Connected {
        reflector: "POLARIS".to_owned(),
        module: 'C',
    };
    let sending = "click TX ACTIVE to end";
    for (status, [silent, receiving, sending]) in [
        (ConnStatus::Disconnected, ["NOT LINKED"; 3]),
        (connecting, ["LINKING"; 3]),
        (connected, ["LISTENING", "NOW RECEIVING", sending]),
        (ConnStatus::Disconnecting, ["UNLINKING"; 3]),
    ] {
        window.app.rx_active_since = None;
        window.transmits(false);
        window.receive(SessionEvent::Status(status.clone()));
        assert_eq!(window.headline(), [silent], "{status}, silent");
        window.receive(SessionEvent::VoiceStart {
            stream_id: StreamId::new(1).ok_or("0 is no stream")?,
            from: "N0CALL".to_owned(),
            route: RxRoute::default(),
        });
        assert_eq!(window.headline(), [receiving], "{status}, receiving");
        window.transmits(true);
        assert_eq!(window.headline(), [sending], "{status}, both");

        let begin = usize::from(status == ConnStatus::Disconnected);
        let question = window.labels("Choose a reflector to begin");
        assert_eq!(question, begin, "{status}: the question");
        let directory = window.buttons("⌕ Open directory").len();
        assert_eq!(directory, begin, "{status}: its button");
    }
    Ok(())
}

#[test]
fn a_link_and_every_attempt_to_make_one_can_be_ended() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    let connecting = SessionEvent::Status(ConnStatus::Connecting {
        peer: "127.0.0.1:30001".parse()?,
    });
    for (event, button, other) in [
        (connecting, "Cancel", "Unlink"),
        (linked(), "Unlink", "Cancel"),
    ] {
        window.receive(event);
        let hint = window.labels(&format!("click {button} to end"));
        assert_eq!(hint, usize::from(button == "Cancel"), "{button}: the page");
        assert!(window.buttons(other).is_empty(), "{other} beside {button}");
        window.stops.mark_unchanged();
        window.click(button)?;
        assert!(window.stops.has_changed()?, "{button} asks the session");
    }
    for status in [ConnStatus::Disconnecting, ConnStatus::Disconnected] {
        window.receive(SessionEvent::Status(status.clone()));
        for button in ["Cancel", "Unlink"] {
            assert!(window.buttons(button).is_empty(), "{button}: {status}");
        }
    }
    Ok(())
}

#[test]
fn the_window_opens_the_saved_audio_devices_or_those_of_the_system() -> TestResult {
    for (input, output) in [
        (None, None),
        (None, Some("Headphones")),
        (Some("Headset"), Some("Headphones")),
    ] {
        let window = Window::open(&Settings {
            input_device: input.unwrap_or_default().to_owned(),
            output_device: output.unwrap_or_default().to_owned(),
            ..Settings::default()
        })?;
        let commands = window.requests.commands();
        let selections = commands
            .iter()
            .filter_map(|command| match command {
                AudioCommand::SelectDevices { input, output } => {
                    Some((input.as_deref(), output.as_deref()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(selections, [(input, output)], "what the thread opens");
    }
    Ok(())
}

#[test]
fn unlink_ends_the_link_and_saves_the_settings() -> TestResult {
    let mut window = Window::open(&with_callsign())?;
    assert!(window.buttons("Unlink").is_empty(), "without a link");
    window.receive(linked());
    window.app.local_module = Module::B;
    assert!(!window.stops.has_changed()?, "nobody has ended the link");
    window.click("Unlink")?;
    assert!(window.stops.has_changed()?, "the session has to end it");
    let saved = Settings::load(Some(window.files.path()))?;
    assert_eq!(saved.local_module, Module::B, "the file");
    Ok(())
}
