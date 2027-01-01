// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! What runs beside the window, and how all of it ends.
//!
//! The program ends after a click that closes the window, after a signal
//! ([`close_after_signal`]), and after Cmd+Q on macOS. In the last case the
//! system ends the process as soon as the window is gone, and `run_native` does
//! not return. In all three cases eframe calls
//! [`on_exit`](eframe::App::on_exit) of [`Program`], so whatever has to be
//! sent, saved or printed at the end belongs there.

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cli_console::Exit;
use cli_console::logging::Log;
use cli_console::signals::EndSignals;
use dstar_gateway::auth::AuthClient;
use eframe::egui;
use time::UtcOffset;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use crate::app::App;
use crate::audio::{AudioHandle, AudioMailbox, AudioStatus, AudioThread};
use crate::session::{self, SessionEvent, SessionEvents, SessionHandle};

/// How long the end of the link may take. The session asks the reflector for
/// it, asks again after one second and gives up after two.
const LINK: Duration = Duration::from_secs(3);

/// How long the disk may take for the files and the end of a recording, and a
/// sound device to close.
const DEVICES: Duration = Duration::from_secs(5);

/// The link and the audio thread, which run beside the window, and the log.
pub(crate) struct Background {
    runtime: Handle,
    session: SessionHandle,
    events: SessionEvents,
    audio: AudioHandle,
    reports: AudioMailbox,
    /// `None` after the end.
    running: Option<(JoinHandle<()>, AudioThread)>,
    /// Writes the log file until it is dropped.
    log: Option<Log>,
    exit: Exit,
}

impl Background {
    /// Starts both. `host` returns the computer with its sound devices, and
    /// `login` asks the `DPlus` login server.
    ///
    /// # Errors
    ///
    /// The system cannot start a thread.
    pub(crate) fn start(
        runtime: &Handle,
        host: impl FnOnce() -> cpal::Host + Send + 'static,
        login: AuthClient,
        log: Option<Log>,
    ) -> io::Result<Self> {
        let (session, commands, stops) = SessionHandle::channel();
        let events = SessionEvents::default();
        let (audio, reports, thread) = AudioHandle::start(host, session.audio_sender())?;
        let link = session::run(commands, stops, events.clone(), audio.clone(), login);
        Ok(Self {
            runtime: runtime.clone(),
            session,
            events,
            audio,
            reports,
            running: Some((runtime.spawn(link), thread)),
            log,
            exit: Exit::Success,
        })
    }

    /// Ends everything, and calls `save` in the meantime, which returns what it
    /// could not save. A thread of its own does that, because a disk can hang.
    ///
    /// A transmission gets its end, the reflector the request to end the link,
    /// and a recording its length. That takes a moment, two seconds if the
    /// reflector does not answer, and at most five if a disk or a device does
    /// not. What failed, and was not shown in the window, is printed and is in
    /// the log file, which ends here, too.
    ///
    /// Returns how the program ends. Called again, it does nothing more.
    pub(crate) fn end(&mut self, save: impl FnOnce() -> Vec<String> + Send + 'static) -> Exit {
        let Some((link, audio)) = self.running.take() else {
            return self.exit;
        };
        let deadline = Instant::now() + DEVICES;
        audio.stop();
        self.session.shutdown();
        let files = self.runtime.spawn_blocking(save);
        let (link, files) = self.runtime.block_on(async {
            tokio::join!(
                tokio::time::timeout(LINK, link),
                tokio::time::timeout_at(deadline.into(), files),
            )
        });
        let mut failures = match files {
            Ok(Ok(failures)) => failures,
            Ok(Err(error)) => vec![format!("saving the files: {error}")],
            Err(_) => vec![
                "the disk does not answer; the settings and the heard stations may not be saved"
                    .to_owned(),
            ],
        };
        match link {
            Ok(Ok(())) => {}
            Ok(Err(error)) => failures.push(format!("the session failed: {error}")),
            Err(_) => tracing::warn!("the link has not ended after {LINK:?}"),
        }
        if let Err(error) = audio.join(deadline) {
            failures.push(format!("audio: {error}"));
        }
        for report in self.reports.drain() {
            if let AudioStatus::Error(error) = report {
                failures.push(format!("audio: {error}"));
            }
        }
        while let Ok(event) = self.events.try_recv() {
            if let SessionEvent::Error(error) = event {
                failures.push(format!("link: {error}"));
            }
        }
        let result = if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        };
        if let Err(message) = &result {
            tracing::error!("at the end of the program: {message}");
        }
        self.exit = cli_console::finish(result);
        self.log = None;
        self.exit
    }
}

/// What eframe runs: the window, and the end of the program.
pub(crate) struct Program<'a> {
    app: App,
    background: &'a mut Background,
}

impl<'a> Program<'a> {
    /// The window for this link and this audio thread. The arguments are those
    /// of [`App::new`].
    pub(crate) fn new(
        window: &egui::Context,
        config_dir: Option<PathBuf>,
        background: &'a mut Background,
        local_offset: Option<UtcOffset>,
    ) -> Self {
        let app = App::new(
            window,
            config_dir,
            background.session.clone(),
            background.events.clone(),
            background.audio.clone(),
            background.reports.clone(),
            local_offset,
        );
        Self { app, background }
    }
}

impl eframe::App for Program<'_> {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let files = self.app.files();
        let _exit = self.background.end(move || files.save());
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.app.take_reports(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.show(ui);
    }
}

/// Waits for a signal and then closes the window, as a click on its button
/// does.
pub(crate) async fn close_after_signal(mut signals: EndSignals, window: egui::Context) {
    let signal = signals.recv().await;
    tracing::info!("the window closes after the signal {signal}");
    window.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
}

#[cfg(test)]
mod tests {
    use std::iter;
    use std::sync::mpsc;

    #[cfg(unix)]
    use cli_console::Signal;
    use cli_console::runtime::Runtime;
    #[cfg(unix)]
    use cli_console::testing::raise;
    use cli_console::testing::wait_for;
    use dstar_gateway_core::codec::{Packet, StreamEncoder, VoicePacket, dextra, encode_link_ack};
    use dstar_gateway_core::header::DstarHeader;
    use dstar_gateway_core::slowdata::{self, SlowDataBlock, SlowDataTextMessage};
    use dstar_gateway_core::types::{FrameSequence, ProtocolKind, StreamId, Suffix};
    use dstar_gateway_core::voice::VoiceFrame;
    use dstar_gateway_core::{HeaderFlags, NullSink};
    use eframe::App as _;
    use tempfile::TempDir;
    use tokio::net::UdpSocket;

    use super::*;
    use crate::audio::computer::{Device, computer};
    use crate::heard::HeardList;
    use crate::session::ConnStatus;
    use crate::settings::Settings;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// What the program runs beside its window, on a computer with made-up
    /// devices, and a `DExtra` reflector.
    struct Stage {
        runtime: Runtime,
        background: Background,
        window: egui::Context,
        files: TempDir,
        /// Port of the reflector.
        port: u16,
        /// What has come to the reflector, and when, without the keepalives.
        packets: mpsc::Receiver<(&'static str, Instant)>,
    }

    impl Stage {
        /// `confirms` tells whether the reflector confirms the end of a link.
        fn new(confirms: bool) -> TestResult<Self> {
            let runtime = Runtime::new()?;
            let socket = runtime.block_on(UdpSocket::bind("127.0.0.1:0"))?;
            let port = socket.local_addr()?.port();
            let (reports, packets) = mpsc::channel();
            let _task = runtime
                .handle()
                .spawn(reflect(socket, transmission()?, confirms, reports));
            let background = Background::start(
                runtime.handle(),
                || computer(&[Device::Microphone, Device::Speaker, Device::SlowSpeaker]),
                AuthClient::new().with_endpoint(([127, 0, 0, 1], 1).into()),
                None,
            )?;
            Ok(Self {
                runtime,
                background,
                window: egui::Context::default(),
                files: tempfile::tempdir()?,
                port,
                packets,
            })
        }
    }

    /// The reflector. It accepts a link and sends the packets of `station` over
    /// it at once.
    async fn reflect(
        socket: UdpSocket,
        station: Vec<Vec<u8>>,
        confirms: bool,
        reports: mpsc::Sender<(&'static str, Instant)>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut packet = [0; 64];
        loop {
            let (length, program) = socket.recv_from(&mut packet).await?;
            let packet = packet.get(..length).ok_or("the packet is too long")?;
            let packet = Packet::decode(ProtocolKind::DExtra, packet, &mut NullSink)?;
            let kind = match packet {
                Packet::Poll(_) => continue,
                Packet::Link { .. } => "link",
                Packet::Unlink { .. } => "unlink",
                Packet::Voice(VoicePacket::Header { .. }) => "header",
                Packet::Voice(VoicePacket::Frame { .. }) => "frame",
                Packet::Voice(VoicePacket::End { .. }) => "end",
                _ => "another packet",
            };
            reports.send((kind, Instant::now()))?;
            match packet {
                Packet::Link {
                    station: name,
                    reflector_module,
                    ..
                } => {
                    let answer = encode_link_ack(name, reflector_module);
                    let _sent = socket.send_to(&answer, program).await?;
                    for packet in &station {
                        let _sent = socket.send_to(packet, program).await?;
                    }
                }
                Packet::Unlink { .. } if confirms => {
                    let _sent = socket.send_to(&dextra::UNLINKED, program).await?;
                }
                _ => {}
            }
        }
    }

    /// Frames of [`transmission`]: the first one, and eight with a text.
    const FRAMES: u32 = 9;

    /// The beginning of a transmission of N0CALL.
    fn transmission() -> TestResult<Vec<Vec<u8>>> {
        let stream = StreamEncoder {
            protocol: ProtocolKind::DExtra,
            stream_id: StreamId::new(0x1234).ok_or("0 is no stream")?,
            header: DstarHeader {
                flags: HeaderFlags::NONE,
                rpt2: "POLARISG".parse()?,
                rpt1: "POLARISC".parse()?,
                ur_call: "CQCQCQ".parse()?,
                my_call: "N0CALL".parse()?,
                my_suffix: Suffix::EMPTY,
            },
        };
        let text: SlowDataTextMessage = "good evening".parse()?;
        let text = text.blocks().into_iter().flat_map(SlowDataBlock::fragments);
        let mut packets = stream.encode_start();
        let mut sequence = FrameSequence::ZERO;
        for slow_data in iter::once(slowdata::filler(sequence)).chain(text) {
            let frame = VoiceFrame {
                slow_data,
                ..VoiceFrame::silence()
            };
            packets.push(stream.encode_frame(sequence, &frame));
            sequence = sequence.next();
        }
        Ok(packets)
    }

    /// Lets the program record a station and transmit until `close` has closed
    /// the window. Then eframe calls `on_exit`. After Cmd+Q that is the last
    /// thing that happens, so everything has to be sent and saved by then.
    /// Returns when the reflector was asked to end the link.
    fn run_until(
        close: impl FnOnce(&Runtime, &egui::Context, &mut App) -> TestResult,
        confirms: bool,
        case: &str,
    ) -> TestResult<Vec<Instant>> {
        let mut stage = Stage::new(confirms)?;
        let window = &stage.window;
        let directory = Some(stage.files.path().to_owned());
        let mut program = Program::new(window, directory, &mut stage.background, None);
        let app = &mut program.app;
        app.callsign = "W1AW".to_owned();
        app.persist_heard_list = true;
        app.reflector_port = stage.port.to_string();
        app.start_recording();
        wait_for("the recording", || {
            app.take_reports(window);
            Ok(app.audio_state.recording.then_some(()))
        })?;
        app.try_connect();
        let _text = wait_for("the text in the last frame of the station", || {
            app.take_reports(window);
            Ok(app.last_slow_data)
        })?;
        app.click_transmit();
        let mut packets = Vec::new();
        while !packets.iter().any(|(kind, _)| *kind == "header") {
            packets.push(stage.packets.recv_timeout(Duration::from_secs(20))?);
        }
        app.tx_slow_text = "good night".to_owned();
        close(&stage.runtime, window, app)?;

        program.on_exit(None);
        packets.extend(stage.packets.try_iter());
        let mut kinds = Vec::from_iter(packets.iter().map(|(kind, _)| *kind));
        kinds.dedup();
        let expected = ["link", "header", "end", "unlink"];
        assert_eq!(kinds, expected, "{case}: at the reflector");
        let recording = std::fs::read_dir(stage.files.path().join("recordings"))?
            .next()
            .ok_or("there is no recording")??;
        assert_eq!(
            hound::WavReader::open(recording.path())?.duration(),
            FRAMES * 160,
            "{case}: samples of the recording"
        );
        let settings = Settings::load(Some(stage.files.path()))?;
        assert_eq!(settings.tx_message, "good night", "{case}: the settings");
        let heard = HeardList::load(Some(stage.files.path()));
        let heard = heard.recent().first().map(|station| &*station.callsign);
        assert_eq!(
            heard,
            Some("N0CALL"),
            "{case}: the stations that were heard"
        );
        let exit = stage.background.end(Vec::new);
        assert_eq!(exit, Exit::Success, "{case}: nothing failed");
        Ok(packets
            .into_iter()
            .filter_map(|(kind, time)| (kind == "unlink").then_some(time))
            .collect())
    }

    #[test]
    fn a_click_or_cmd_q_ends_and_saves_everything() -> TestResult {
        // eframe closes the window itself.
        let _requests = run_until(|_, _, _| Ok(()), true, "a click or Cmd+Q")?;
        Ok(())
    }

    /// What the program asks of its window in one turn of eframe, which does not
    /// draw a window that is hidden or minimized.
    #[cfg(unix)]
    fn commands(
        window: &egui::Context,
        app: &mut App,
        hidden: bool,
    ) -> Option<Vec<egui::ViewportCommand>> {
        let input = egui::RawInput::default();
        if hidden {
            return window
                .run_logic(&input, |window| app.take_reports(window))
                .viewport_commands
                .remove(&egui::ViewportId::ROOT);
        }
        let mut output = window.run_ui(input, |ui| {
            app.take_reports(ui.ctx());
            app.show(ui);
        });
        // egui panics if textures are dropped that nobody has painted.
        output.textures_delta.clear();
        let window = output.viewport_output.remove(&egui::ViewportId::ROOT)?;
        Some(window.commands)
    }

    #[cfg(unix)]
    #[test]
    fn a_signal_closes_the_window_and_ends_and_saves_everything() -> TestResult {
        for (signal, hidden) in [
            (Signal::Interrupt, false),
            (Signal::Terminate, true),
            (Signal::Hangup, false),
        ] {
            let close = |runtime: &Runtime, window: &egui::Context, app: &mut App| {
                let signals = runtime.block_on(async { EndSignals::with_hangup() })?;
                let _task = runtime
                    .handle()
                    .spawn(close_after_signal(signals, window.clone()));
                raise(signal)?;
                wait_for("the window to close", || {
                    let commands = commands(window, app, hidden).unwrap_or_default();
                    Ok(commands
                        .contains(&egui::ViewportCommand::Close)
                        .then_some(()))
                })?;
                Ok(())
            };
            let _requests = run_until(close, true, &signal.to_string())?;
        }
        Ok(())
    }

    #[test]
    fn the_end_waits_for_an_audio_thread_that_is_busy() -> TestResult {
        let close = |_: &Runtime, window: &egui::Context, app: &mut App| {
            wait_for("the transmission", || {
                app.take_reports(window);
                Ok(app.active_tx.then_some(()))
            })?;
            app.output_device = "SlowSpeaker".to_owned();
            app.apply_audio_devices();
            // Then the thread opens the speaker, for half a second.
            wait_for("the end of the transmission", || {
                app.take_reports(window);
                Ok((!app.active_tx).then_some(()))
            })?;
            Ok(())
        };
        let _requests = run_until(close, true, "a slow speaker")?;
        Ok(())
    }

    #[test]
    fn a_disk_that_does_not_answer_does_not_keep_the_program_open() -> TestResult {
        let mut stage = Stage::new(true)?;
        let (release, disk) = mpsc::channel::<()>();
        let start = Instant::now();
        let exit = stage.background.end(move || {
            let _answer = disk.recv_timeout(Duration::from_secs(20));
            Vec::new()
        });
        let time = start.elapsed();
        drop(release);
        assert!(
            time < Duration::from_secs(10),
            "the end came after {time:?}"
        );
        assert_eq!(exit, Exit::Failure, "the user learns of it");
        Ok(())
    }

    #[test]
    fn a_reflector_that_does_not_answer_is_asked_again() -> TestResult {
        let requests = run_until(|_, _, _| Ok(()), false, "no answer")?;
        let (first, last) = requests.first().zip(requests.last()).ok_or("no request")?;
        let time = last.duration_since(*first);
        assert!(
            time > Duration::from_millis(500),
            "all requests came within {time:?}"
        );
        Ok(())
    }

    #[test]
    fn the_voice_is_refused_while_the_silence_is_transmitted() -> TestResult {
        let mut stage = Stage::new(true)?;
        let window = &stage.window;
        let directory = Some(stage.files.path().to_owned());
        let mut program = Program::new(window, directory, &mut stage.background, None);
        let app = &mut program.app;
        app.callsign = "W1AW".to_owned();
        app.reflector_port = stage.port.to_string();
        app.try_connect();
        wait_for("the link", || {
            app.take_reports(window);
            Ok(matches!(app.status, ConnStatus::Connected { .. }).then_some(()))
        })?;

        // The window does not know of the silence yet.
        app.transmit_silence();
        app.click_transmit();
        let mut kinds = Vec::new();
        while !kinds.contains(&"end") {
            kinds.push(stage.packets.recv_timeout(Duration::from_secs(20))?.0);
        }
        app.take_reports(window);
        let refusal = app.last_error.take();
        program.on_exit(None);
        kinds.extend(stage.packets.try_iter().map(|(kind, _)| kind));
        let frames = kinds.iter().filter(|kind| **kind == "frame").count();
        kinds.dedup();
        assert_eq!(
            kinds,
            ["link", "header", "frame", "end", "unlink"],
            "at the reflector"
        );
        assert_eq!(frames, 100, "two seconds of silence");
        assert_eq!(
            refusal.as_deref(),
            Some("already transmitting; end that first"),
            "the window"
        );
        Ok(())
    }
}
