// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The state of the window, and what happens in it.
//!
//! [`App`] holds what the user entered and what the session and the audio
//! thread reported. The modules of [`crate::ui`] draw it and change it. 20
//! times a second it takes the new reports, also while the window is hidden.

use aprs::PositionReport;
use dstar_gateway_core::header::RelayRouting;
use dstar_gateway_core::hosts::{HostEndpoint, HostEntry};
use dstar_gateway_core::slowdata::SlowDataTextMessage;
use dstar_gateway_core::types::{Module, ProtocolKind, RoutingCallsign};
use eframe::egui;
use nmea_codec::Position;

use crate::audio::{AudioCommand, AudioHandle, AudioMailbox, AudioStatus, FileProgress};
use crate::geo;
use crate::heard::HeardList;
use crate::hosts::{DirectoryUpdate, ReflectorDirectory};
use crate::session::{
    ConnStatus, ConnectConfig, RxRoute, SessionCommand, SessionEvent, SessionEvents, SessionHandle,
};
use crate::settings::{self, RxAudioMode, SavedHost, Settings, TimeMode};
use crate::ui;

/// How many lines the event log keeps.
const LOG_CAPACITY: usize = 500;

/// Everything that the window shows.
pub(crate) struct App {
    // What the user enters or chooses; see `Settings`.
    pub(crate) callsign: String,
    pub(crate) reflector_host: String,
    pub(crate) reflector_port: String,
    pub(crate) reflector_callsign: String,
    pub(crate) protocol: ProtocolKind,
    pub(crate) local_module: Module,
    pub(crate) reflector_module: Module,
    pub(crate) reconnect_on_drop: bool,
    pub(crate) persist_heard_list: bool,
    pub(crate) rx_audio: RxAudioMode,
    pub(crate) time_mode: TimeMode,
    pub(crate) input_device: String,
    pub(crate) output_device: String,
    pub(crate) favorites: Vec<SavedHost>,
    pub(crate) recents: Vec<SavedHost>,
    /// The text to transmit.
    pub(crate) tx_slow_text: String,
    /// The position to transmit.
    pub(crate) tx_gps: TxGpsForm,
    /// Path of the WAV file to play or to transmit. It is not saved.
    pub(crate) wav_path: String,
    /// The search in the connect sheet. It is not saved.
    pub(crate) directory_query: String,

    // What the session reports.
    /// The state of the link.
    pub(crate) status: ConnStatus,
    /// The event log, the oldest line first.
    pub(crate) log: Vec<LogLine>,
    /// The text of the error strip, until the user closes it.
    pub(crate) last_error: Option<String>,
    /// The text of the last transmission that was received. A new transmission
    /// and the end of the link clear it.
    pub(crate) last_slow_data: Option<SlowDataTextMessage>,
    /// Its position, cleared in the same way.
    pub(crate) last_gps: Option<Position>,
    /// Its frames, counted.
    pub(crate) last_rx_stats: Option<RxStreamStats>,
    /// The callsign that sent it.
    pub(crate) current_rx_callsign: Option<String>,
    /// The other fields of its header.
    pub(crate) rx_route: Option<RxRoute>,
    /// When it began. `None` after its end.
    pub(crate) rx_active_since: Option<std::time::Instant>,
    /// Seconds since the last packet of the reflector, reported every second.
    pub(crate) link_last_heard_secs: Option<f32>,
    /// The stations that were heard.
    pub(crate) heard: HeardList,
    /// The reflectors of the connect sheet.
    pub(crate) directory: ReflectorDirectory,

    // What the audio thread reports.
    /// Audio is sent.
    pub(crate) active_tx: bool,
    /// Since when it is sent.
    pub(crate) tx_active_since: Option<std::time::Instant>,
    pub(crate) audio_state: AudioState,

    // What the window shows now.
    pub(crate) page: ui::Page,
    pub(crate) overlay: ui::Overlay,
    pub(crate) log_filter: LogFilter,
    /// Distance of local time from UTC, or `None` if it is not known. It is
    /// read once, at the start.
    pub(crate) local_offset: Option<time::UtcOffset>,

    cmd_tx: SessionHandle,
    /// The reflector of an attempt to link. It becomes a recent one when the
    /// link is up.
    pending_target: Option<SavedHost>,
    evt_rx: SessionEvents,
    audio: AudioHandle,
    audio_status_rx: AudioMailbox,
}

/// A line of the event log.
#[derive(Debug, Clone)]
pub(crate) struct LogLine {
    /// Time of the line, `HH:MM:SS` in the clock that was chosen then.
    pub(crate) stamp: String,
    pub(crate) level: LogLevel,
    pub(crate) text: String,
}

/// The kind of a line, which gives it its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogLevel {
    /// What the program does.
    Info,
    /// What was received.
    Event,
    /// What failed.
    Error,
}

/// Which lines the event log shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LogFilter {
    /// All.
    #[default]
    All,
    /// What was received, and what failed.
    Events,
    /// Only what failed.
    Errors,
}

impl LogFilter {
    /// Whether the log shows a line of this level.
    pub(crate) const fn shows(self, level: LogLevel) -> bool {
        match self {
            Self::All => true,
            Self::Events => matches!(level, LogLevel::Event | LogLevel::Error),
            Self::Errors => matches!(level, LogLevel::Error),
        }
    }
}

/// The voice frames of a received transmission, counted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RxStreamStats {
    /// Frames that were played.
    pub(crate) received: u32,
    /// Frames that did not come.
    pub(crate) lost: u32,
    /// Frames that came too late to be played.
    pub(crate) late: u32,
}

/// What the audio thread reports.
#[derive(Debug, Default)]
pub(crate) struct AudioState {
    /// Names of the microphones.
    pub(crate) inputs: Vec<String>,
    /// Names of the speakers.
    pub(crate) outputs: Vec<String>,
    /// Peak level of the transmitted audio, from 0 to 1.
    pub(crate) tx_level: f32,
    /// Peak level of the received audio, from 0 to 1.
    pub(crate) rx_level: f32,
    /// Received audio is recorded.
    pub(crate) recording: bool,
    /// The file that is played.
    pub(crate) playback: Option<FileProgress>,
    /// The file that is transmitted.
    pub(crate) file_tx: Option<FileProgress>,
}

/// The form of the beacon, with the texts as they stand in its fields.
#[derive(Debug)]
pub(crate) struct TxGpsForm {
    pub(crate) enabled: bool,
    pub(crate) lat: String,
    pub(crate) lon: String,
    pub(crate) symbol: String,
    pub(crate) comment: String,
}

impl Default for TxGpsForm {
    fn default() -> Self {
        Self {
            enabled: false,
            lat: String::new(),
            lon: String::new(),
            symbol: "/".into(),
            comment: String::new(),
        }
    }
}

impl App {
    /// Reads the files, selects the saved audio devices, and requests the list
    /// of the login server if the saved callsign is valid.
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        cmd_tx: SessionHandle,
        evt_rx: SessionEvents,
        audio: AudioHandle,
        audio_status_rx: AudioMailbox,
        local_offset: Option<time::UtcOffset>,
    ) -> Self {
        crate::theme::apply(&cc.egui_ctx);
        let (settings, unused) = match Settings::load() {
            Ok(settings) => (settings, None),
            Err(unused) => (Settings::default(), Some(unused)),
        };
        // The audio thread starts with the default devices and raw audio.
        if !settings.input_device.is_empty() || !settings.output_device.is_empty() {
            audio.send(AudioCommand::SelectDevices {
                input: (!settings.input_device.is_empty()).then(|| settings.input_device.clone()),
                output: (!settings.output_device.is_empty())
                    .then(|| settings.output_device.clone()),
            });
        }
        if settings.rx_audio.is_enhanced() {
            audio.send(AudioCommand::SetRxEnhance(true));
        }
        let directory = ReflectorDirectory::bundled();
        if let Ok(callsign) = settings.callsign.trim().to_ascii_uppercase().parse()
            && let Err(error) = cmd_tx.try_send(SessionCommand::RefreshDirectory(callsign))
        {
            tracing::error!(%error, "startup directory request was rejected");
        }
        let mut app = Self {
            callsign: settings.callsign,
            reflector_host: settings.reflector_host,
            reflector_port: settings.reflector_port,
            reflector_callsign: settings.reflector_callsign,
            protocol: settings.protocol,
            local_module: settings.local_module,
            reflector_module: settings.reflector_module,
            reconnect_on_drop: settings.reconnect_on_drop,
            persist_heard_list: settings.persist_heard_list,
            rx_audio: settings.rx_audio,
            tx_slow_text: settings.tx_message,
            tx_gps: TxGpsForm {
                enabled: settings.tx_beacon_enabled,
                lat: settings.tx_lat,
                lon: settings.tx_lon,
                symbol: settings.tx_symbol,
                comment: settings.tx_comment,
            },
            status: ConnStatus::Disconnected,
            log: Vec::new(),
            last_error: None,
            active_tx: false,
            last_slow_data: None,
            heard: if settings.persist_heard_list {
                HeardList::load()
            } else {
                HeardList::default()
            },
            last_gps: None,
            last_rx_stats: None,
            link_last_heard_secs: None,
            current_rx_callsign: None,
            rx_route: None,
            page: ui::Page::default(),
            overlay: ui::Overlay::default(),
            log_filter: LogFilter::default(),
            rx_active_since: None,
            tx_active_since: None,
            time_mode: settings.time_mode,
            local_offset,
            audio_state: AudioState::default(),
            input_device: settings.input_device,
            output_device: settings.output_device,
            wav_path: String::new(),
            directory,
            directory_query: String::new(),
            favorites: settings.favorites,
            recents: settings.recents,
            cmd_tx,
            pending_target: None,
            evt_rx,
            audio,
            audio_status_rx,
        };
        if let Some(unused) = unused {
            app.report_error(unused.to_string());
        }
        app
    }

    /// Takes the reports of the audio thread.
    fn drain_audio_status(&mut self) {
        for status in self.audio_status_rx.drain() {
            match status {
                AudioStatus::DeviceList { inputs, outputs } => {
                    self.audio_state.inputs = inputs;
                    self.audio_state.outputs = outputs;
                }
                AudioStatus::Levels { tx_peak, rx_peak } => {
                    self.audio_state.tx_level = tx_peak;
                    self.audio_state.rx_level = rx_peak;
                }
                AudioStatus::Recording(active) => {
                    self.audio_state.recording = active;
                }
                AudioStatus::Transmitting(active) => {
                    self.active_tx = active;
                    self.tx_active_since = active.then(std::time::Instant::now);
                }
                AudioStatus::Playback(progress) => self.audio_state.playback = progress,
                AudioStatus::FileTx(progress) => self.audio_state.file_tx = progress,
                AudioStatus::Error(error) => self.report_error(error.to_string()),
            }
        }
    }

    /// Takes the answer of the login server.
    fn apply_directory(&mut self, update: DirectoryUpdate) {
        match update {
            Ok(hosts) => {
                let count = hosts.len();
                self.directory.replace_auth_hosts(hosts);
                self.append_log_line(
                    LogLevel::Info,
                    format!("the DPlus login server lists {count} reflectors"),
                );
            }
            Err(error) => {
                let message = format!("the list of the DPlus login server was not loaded: {error}");
                self.directory.set_status(message.clone());
                self.append_log_line(LogLevel::Error, message);
            }
        }
    }

    /// Asks the login server for its list. That needs a callsign.
    pub(crate) fn refresh_directory(&mut self) {
        let result = self
            .callsign
            .trim()
            .to_ascii_uppercase()
            .parse::<RoutingCallsign>();
        match result {
            Ok(callsign) => match self
                .cmd_tx
                .try_send(SessionCommand::RefreshDirectory(callsign))
            {
                Ok(()) => self
                    .directory
                    .set_status("loading the list of the DPlus login server…".to_owned()),
                Err(error) => {
                    self.last_error =
                        Some(format!("The list was not requested ({error}); try again"));
                }
            },
            Err(error) => self.last_error = Some(format!("The list needs your callsign: {error}")),
        }
    }

    /// Distance from UTC of the clock that the user chose.
    pub(crate) fn display_offset(&self) -> time::UtcOffset {
        match self.time_mode {
            TimeMode::Utc => time::UtcOffset::UTC,
            TimeMode::Local => self.local_offset.unwrap_or(time::UtcOffset::UTC),
        }
    }

    /// Adds a line to the event log. The oldest one goes if the log is full.
    fn append_log_line(&mut self, level: LogLevel, text: String) {
        if self.log.len() >= LOG_CAPACITY {
            let _removed = self.log.remove(0);
        }
        self.log.push(LogLine {
            stamp: ui::format::fmt_time_hms(time::OffsetDateTime::now_utc(), self.display_offset()),
            level,
            text,
        });
    }

    /// Shows an error in the strip and in the event log.
    fn report_error(&mut self, message: String) {
        self.last_error = Some(message.clone());
        self.append_log_line(LogLevel::Error, message);
    }

    /// Takes a new state of the link. Without a link, a transmission ends and
    /// what was received last is cleared. A new link gets the text and the
    /// position to transmit, becomes the first of the recent ones, and is saved
    /// with the settings.
    fn handle_status(&mut self, s: ConnStatus) {
        self.append_log_line(LogLevel::Info, format!("status: {s}"));
        if matches!(s, ConnStatus::Disconnected) {
            self.pending_target = None;
            self.active_tx = false;
            self.audio.send(AudioCommand::StopTx);
            self.last_slow_data = None;
            self.last_gps = None;
            self.last_rx_stats = None;
            self.link_last_heard_secs = None;
            self.current_rx_callsign = None;
            self.rx_route = None;
            self.rx_active_since = None;
            self.tx_active_since = None;
        }
        self.status = s;
        if matches!(self.status, ConnStatus::Connected { .. }) {
            self.push_slow_data();
            if let Some(entry) = self.pending_target.take() {
                settings::push_recent(&mut self.recents, entry);
            }
            self.persist_settings();
        }
    }

    /// Takes the reports of the session.
    fn drain_events(&mut self) {
        while let Ok(evt) = self.evt_rx.try_recv() {
            match evt {
                SessionEvent::Status(s) => self.handle_status(s),
                SessionEvent::Log(t) => self.append_log_line(LogLevel::Info, t),
                SessionEvent::VoiceStart {
                    stream_id,
                    from,
                    route,
                } => {
                    let callsign = from.trim().to_owned();
                    self.append_log_line(
                        LogLevel::Event,
                        format!("transmission {stream_id} of {callsign} begins"),
                    );
                    self.heard
                        .record_stream(&callsign, time::OffsetDateTime::now_utc());
                    self.current_rx_callsign = Some(callsign);
                    self.rx_route = Some(route);
                    self.rx_active_since = Some(std::time::Instant::now());
                    // They belong to the station before.
                    self.last_slow_data = None;
                    self.last_gps = None;
                }
                SessionEvent::VoiceEnd {
                    stream_id,
                    frames,
                    reason,
                } => {
                    self.append_log_line(
                        LogLevel::Event,
                        format!("transmission {stream_id} ended after {frames} frames: {reason}"),
                    );
                    self.rx_active_since = None;
                }
                SessionEvent::Error(error) => self.report_error(error),
                SessionEvent::SlowDataMessage { stream_id, message } => {
                    let rendered = message.to_string();
                    self.append_log_line(
                        LogLevel::Event,
                        format!("transmission {stream_id} has the text {rendered:?}"),
                    );
                    if let Some(callsign) = self.current_rx_callsign.clone() {
                        self.heard.record_message(&callsign, rendered);
                    }
                    self.last_slow_data = Some(message);
                }
                SessionEvent::GpsPosition {
                    stream_id,
                    position,
                } => {
                    self.append_log_line(
                        LogLevel::Event,
                        format!(
                            "transmission {stream_id} has the position {:.4}, {:.4}",
                            position.latitude.degrees(),
                            position.longitude.degrees()
                        ),
                    );
                    if let Some(callsign) = self.current_rx_callsign.clone() {
                        self.heard.record_gps(&callsign, position);
                    }
                    self.last_gps = Some(position);
                }
                SessionEvent::RxStats {
                    received,
                    lost,
                    late,
                } => {
                    self.last_rx_stats = Some(RxStreamStats {
                        received,
                        lost,
                        late,
                    });
                }
                SessionEvent::LinkHealth { last_heard_secs } => {
                    self.link_last_heard_secs = Some(last_heard_secs);
                }
                SessionEvent::DirectoryUpdate(update) => self.apply_directory(update),
            }
        }
    }

    /// Asks the session for a link to the reflector of the form, if there is no
    /// link and no attempt.
    pub(crate) fn try_connect(&mut self) {
        if self.pending_target.is_some() || !matches!(self.status, ConnStatus::Disconnected) {
            self.last_error =
                Some("Already linked, or an attempt is under way; Unlink ends the link".to_owned());
            return;
        }
        let (cfg, target) = match self.checked_form() {
            Ok(checked) => checked,
            Err(error) => {
                self.report_error(error);
                return;
            }
        };
        self.append_log_line(
            LogLevel::Info,
            format!(
                "connecting as {} → {} module {}",
                cfg.callsign(),
                target.callsign(),
                target.module()
            ),
        );
        match self.cmd_tx.try_send(SessionCommand::Connect(cfg)) {
            Ok(()) => self.pending_target = Some(target),
            Err(error) => {
                self.last_error = Some(format!("The link was not requested ({error}); try again"));
            }
        }
    }

    /// Ends the link, and saves the files.
    pub(crate) fn try_disconnect(&mut self) {
        self.cmd_tx.disconnect();
        self.persist_settings();
        if self.persist_heard_list {
            self.persist_heard();
        }
    }

    /// Saves the settings.
    pub(crate) fn persist_settings(&mut self) {
        let result = self.current_settings().save();
        self.report_save("settings", result);
    }

    /// Saves the stations that were heard.
    fn persist_heard(&mut self) {
        let result = self.heard.save();
        self.report_save("heard stations", result);
    }

    /// Shows a file that was not saved.
    fn report_save(&mut self, what: &str, result: Result<(), crate::persistence::FileError>) {
        let message = match result {
            Ok(()) => {
                tracing::debug!("saved the {what}");
                return;
            }
            Err(error) => format!("saving the {what}: {error}"),
        };
        tracing::error!(%message);
        self.report_error(message);
    }

    /// The settings as they stand in the window.
    fn current_settings(&self) -> Settings {
        Settings {
            callsign: self.callsign.clone(),
            reflector_host: self.reflector_host.clone(),
            reflector_port: self.reflector_port.clone(),
            reflector_callsign: self.reflector_callsign.clone(),
            protocol: self.protocol,
            local_module: self.local_module,
            reflector_module: self.reflector_module,
            reconnect_on_drop: self.reconnect_on_drop,
            persist_heard_list: self.persist_heard_list,
            time_mode: self.time_mode,
            rx_audio: self.rx_audio,
            tx_message: self.tx_slow_text.clone(),
            tx_beacon_enabled: self.tx_gps.enabled,
            tx_lat: self.tx_gps.lat.clone(),
            tx_lon: self.tx_gps.lon.clone(),
            tx_symbol: self.tx_gps.symbol.clone(),
            tx_comment: self.tx_gps.comment.clone(),
            input_device: self.input_device.clone(),
            output_device: self.output_device.clone(),
            favorites: self.favorites.clone(),
            recents: self.recents.clone(),
        }
    }

    /// Whether this reflector has a star.
    pub(crate) fn is_favorite(&self, entry: &HostEntry) -> bool {
        self.favorites.iter().any(|saved| saved.is_entry(entry))
    }

    /// Gives a reflector its star or takes it away, and saves the settings. A
    /// favorite keeps the module that is chosen now.
    pub(crate) fn toggle_favorite(&mut self, entry: &HostEntry) {
        if let Some(pos) = self
            .favorites
            .iter()
            .position(|saved| saved.is_entry(entry))
        {
            let _removed = self.favorites.remove(pos);
        } else {
            if self.favorites.len() >= settings::FAVORITES_CAP {
                self.last_error = Some(format!(
                    "There are {} favorites already; remove one first",
                    settings::FAVORITES_CAP
                ));
                return;
            }
            let saved = entry
                .name
                .as_str()
                .parse::<RoutingCallsign>()
                .map_err(|error| error.to_string())
                .and_then(|name| {
                    SavedHost::new(
                        name,
                        entry.endpoint.clone(),
                        entry.protocol,
                        self.reflector_module,
                    )
                    .map_err(|error| error.to_string())
                });
            match saved {
                Ok(saved) => self.favorites.push(saved),
                Err(error) => {
                    self.last_error = Some(error);
                    return;
                }
            }
        }
        self.persist_settings();
    }

    /// Fills the form with a favorite or a recent link.
    pub(crate) fn apply_saved_host(&mut self, saved: &SavedHost) {
        self.select_reflector(saved.callsign().to_string(), saved.endpoint());
        self.protocol = saved.protocol();
        self.reflector_module = saved.module();
    }

    /// Fills the form with a reflector of the directory. The module stays.
    pub(crate) fn apply_entry(&mut self, entry: &HostEntry) {
        self.select_reflector(entry.name.to_string(), &entry.endpoint);
        self.protocol = entry.protocol;
    }

    fn select_reflector(&mut self, callsign: String, endpoint: &HostEndpoint) {
        self.reflector_callsign = callsign;
        self.reflector_host = endpoint.address.to_string();
        self.reflector_port = endpoint.port.to_string();
    }

    /// Begins or ends a transmission of the microphone.
    pub(crate) fn toggle_ptt(&mut self) {
        if self.active_tx {
            self.audio.send(AudioCommand::StopTx);
        } else if matches!(self.status, ConnStatus::Connected { .. }) {
            self.audio.send(AudioCommand::StartTx);
        } else {
            self.append_log_line(LogLevel::Error, "cannot transmit: not linked".into());
        }
    }

    /// Lets the space bar begin and end a transmission.
    fn handle_ptt_keybinding(&self, ctx: &egui::Context) {
        let connected = matches!(self.status, ConnStatus::Connected { .. });
        if let Some(command) = ptt_command(ctx, connected, self.active_tx) {
            self.audio.send(command);
        }
    }

    /// Asks the session to transmit two seconds of silence.
    pub(crate) fn tx_silence_test(&mut self) {
        if let Err(error) = self.cmd_tx.try_send(SessionCommand::TxSilence) {
            self.last_error = Some(format!("The test was not requested ({error}); try again"));
        }
    }

    /// Opens the audio devices that were chosen, and saves the settings.
    pub(crate) fn apply_audio_devices(&mut self) {
        self.audio.send(AudioCommand::SelectDevices {
            input: (!self.input_device.is_empty()).then(|| self.input_device.clone()),
            output: (!self.output_device.is_empty()).then(|| self.output_device.clone()),
        });
        self.persist_settings();
    }

    /// Asks for new lists of the audio devices.
    pub(crate) fn refresh_devices(&self) {
        self.audio.send(AudioCommand::EnumerateDevices);
    }

    /// Tells the audio thread whether to enhance received audio.
    pub(crate) fn apply_rx_audio_mode(&self) {
        self.audio
            .send(AudioCommand::SetRxEnhance(self.rx_audio.is_enhanced()));
    }

    /// Begins to record received audio.
    pub(crate) fn start_recording(&self) {
        self.audio.send(AudioCommand::StartRecording);
    }

    /// Ends the recording.
    pub(crate) fn stop_recording(&self) {
        self.audio.send(AudioCommand::StopRecording);
    }

    /// Plays the WAV file on this computer.
    pub(crate) fn play_wav(&self) {
        let path = self.wav_path.trim();
        if !path.is_empty() {
            self.audio
                .send(AudioCommand::PlayFile { path: path.into() });
        }
    }

    /// Ends the playback. What is in the speaker buffer is still heard.
    pub(crate) fn stop_playback(&self) {
        self.audio.send(AudioCommand::StopPlayback);
    }

    /// Transmits the WAV file.
    pub(crate) fn transmit_wav(&self) {
        let path = self.wav_path.trim();
        if !path.is_empty() {
            self.audio
                .send(AudioCommand::TransmitFile { path: path.into() });
        }
    }

    /// Gives the text and the position to the audio thread, which sends them
    /// from now on. What is not valid is not sent, and the strip tells why.
    pub(crate) fn push_slow_data(&mut self) {
        let gps = if self.tx_gps.enabled {
            self.parse_tx_gps()
        } else {
            None
        };
        if self.tx_gps.enabled && gps.is_none() {
            self.last_error = Some(
                "The beacon is not sent: it needs coordinates in degrees, an ASCII symbol and at \
                 most 43 ASCII characters as comment"
                    .to_owned(),
            );
        }
        let (command, error) = build_slow_data_update(&self.tx_slow_text, gps);
        self.audio.send(command);
        if let Some(error) = error {
            self.last_error = Some(error);
        }
    }

    /// The position of the beacon form, or `None` if one of its fields is not
    /// valid.
    pub(crate) fn parse_tx_gps(&self) -> Option<PositionReport> {
        let latitude: f64 = self.tx_gps.lat.trim().parse().ok()?;
        let longitude: f64 = self.tx_gps.lon.trim().parse().ok()?;
        let mut symbols = self.tx_gps.symbol.chars();
        let symbol = symbols.next()?;
        if symbols.next().is_some() {
            return None;
        }
        geo::position_report(latitude, longitude, symbol, &self.tx_gps.comment)
    }

    /// Draws the page of the operator.
    fn show_operator_page(&mut self, ui: &mut egui::Ui) {
        let _unused = egui::Panel::bottom("tx_strip")
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::BG_INSET)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                ui::operator::tx_strip::show(self, ui);
            });
        let _unused = egui::CentralPanel::default().show(ui, |ui| {
            ui::operator::show_deck(self, ui);
        });
    }

    /// Draws the debug page.
    fn show_debug_page(&mut self, ui: &mut egui::Ui) {
        ui::debug::show(self, ui);
    }

    /// Checks the form. Returns what the session needs, and what becomes a
    /// recent link. Spaces around a field and lower-case letters in a callsign
    /// do not matter.
    ///
    /// # Errors
    ///
    /// A field has something wrong in it. The text names the field.
    fn checked_form(&self) -> Result<(ConnectConfig, SavedHost), String> {
        let callsign = |field: &str, text: &str| {
            text.trim()
                .to_ascii_uppercase()
                .parse::<RoutingCallsign>()
                .map_err(|error| format!("{field} {text:?}: {error}"))
        };
        let operator = callsign("callsign", &self.callsign)?;
        let reflector = callsign("reflector callsign", &self.reflector_callsign)?;
        let endpoint =
            HostEndpoint::from_parts(self.reflector_host.trim(), self.reflector_port.trim())
                .map_err(|error| format!("reflector address: {error}"))?;
        let target = SavedHost::new(
            reflector,
            endpoint.clone(),
            self.protocol,
            self.reflector_module,
        )
        .map_err(|error| error.to_string())?;
        let config = ConnectConfig::new(
            self.protocol,
            RelayRouting {
                operator,
                local_module: self.local_module,
                reflector,
                reflector_module: self.reflector_module,
            },
            endpoint,
            self.reconnect_on_drop,
        )
        .map_err(|error| error.to_string())?;
        Ok((config, target))
    }
}

/// The command for the audio thread. A text that is not valid takes the last
/// one away, and there is an error to show.
fn build_slow_data_update(
    input: &str,
    gps: Option<PositionReport>,
) -> (AudioCommand, Option<String>) {
    let text = if input.is_empty() {
        None
    } else {
        match input.parse::<SlowDataTextMessage>() {
            Ok(message) => Some(message),
            Err(error) => {
                return (
                    AudioCommand::SetSlowData { text: None, gps },
                    Some(format!("The message is not sent: {error}")),
                );
            }
        }
    };
    (AudioCommand::SetSlowData { text, gps }, None)
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.persist_settings();
        if self.persist_heard_list {
            self.persist_heard();
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
        self.drain_audio_status();

        // Without this, egui would sleep until the user does something.
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_ptt_keybinding(&ctx);

        let _unused = egui::Panel::top("header")
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::BG_WINDOW)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                ui::header(self, ui);
            });
        if self.last_error.is_some() {
            let _unused = egui::Panel::top("error_strip")
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    ui::error_strip(self, ui);
                });
        }
        match self.page {
            ui::Page::Operator => self.show_operator_page(ui),
            ui::Page::Debug => self.show_debug_page(ui),
        }
        ui::operator::connect_sheet::show(self, &ctx);
        ui::settings_popup::show(self, &ctx);
    }
}

/// What the space bar does now. Pressing it begins a transmission, unless a
/// field has the focus. Letting it go ends one in any case.
fn ptt_command(ctx: &egui::Context, connected: bool, active: bool) -> Option<AudioCommand> {
    let typing = ctx.memory(|memory| memory.focused().is_some());
    ctx.input(|input| {
        if input.key_released(egui::Key::Space) {
            Some(AudioCommand::StopTx)
        } else if input.key_pressed(egui::Key::Space) && !typing && connected && !active {
            Some(AudioCommand::StartTx)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{LogFilter, LogLevel, build_slow_data_update, egui};
    use crate::audio::AudioCommand;
    use crate::geo;

    #[test]
    fn space_begins_outside_of_a_field_and_ends_everywhere() {
        let context = egui::Context::default();
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        context.begin_pass(egui::RawInput {
            events: vec![key(true)],
            ..Default::default()
        });
        assert!(
            matches!(
                super::ptt_command(&context, true, false),
                Some(AudioCommand::StartTx)
            ),
            "pressed while no field has the focus"
        );
        context.end_pass().textures_delta.clear();

        context.begin_pass(egui::RawInput {
            events: vec![key(false)],
            ..Default::default()
        });
        context.memory_mut(|memory| memory.request_focus(egui::Id::unique("callsign")));
        assert!(
            context.memory(|memory| memory.focused().is_some()),
            "a field has the focus"
        );
        assert!(
            matches!(
                super::ptt_command(&context, true, true),
                Some(AudioCommand::StopTx)
            ),
            "released in the field"
        );
        context.end_pass().textures_delta.clear();

        context.begin_pass(egui::RawInput {
            events: vec![key(true)],
            ..Default::default()
        });
        context.memory_mut(|memory| memory.request_focus(egui::Id::unique("callsign")));
        assert!(
            super::ptt_command(&context, true, false).is_none(),
            "a space in the field"
        );
        context.end_pass().textures_delta.clear();
    }

    #[test]
    fn a_filter_shows_its_levels() {
        for (filter, shown) in [
            (LogFilter::All, [true, true, true]),
            (LogFilter::Events, [false, true, true]),
            (LogFilter::Errors, [false, false, true]),
        ] {
            let levels = [LogLevel::Info, LogLevel::Event, LogLevel::Error];
            assert_eq!(levels.map(|level| filter.shows(level)), shown, "{filter:?}");
        }
    }

    #[test]
    fn a_text_that_is_too_long_is_not_sent_but_the_position_is()
    -> Result<(), Box<dyn std::error::Error>> {
        let gps = geo::position_report(40.5, -60.25, '/', "test").ok_or("a report")?;
        let (command, error) = build_slow_data_update(&"X".repeat(21), Some(gps.clone()));

        assert_eq!(
            error.as_deref(),
            Some("The message is not sent: text has 21 bytes; maximum is 20"),
            "the reason is shown"
        );
        assert!(
            matches!(
                &command,
                AudioCommand::SetSlowData {
                    text: None,
                    gps: Some(actual),
                } if *actual == gps
            ),
            "{command:?}"
        );
        Ok(())
    }
}
