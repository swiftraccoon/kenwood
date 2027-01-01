// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The state of the window, and what happens in it.
//!
//! [`App`] holds what the user entered and what the session and the audio
//! thread reported. The modules of [`crate::ui`] draw it and change it. 20
//! times a second it takes the new reports, also while the window is hidden.

use std::path::PathBuf;

use aprs::PositionReport;
use dstar_gateway_core::header::RelayRouting;
use dstar_gateway_core::hosts::{HostEndpoint, HostEntry};
use dstar_gateway_core::slowdata::SlowDataTextMessage;
use dstar_gateway_core::types::{Module, ProtocolKind, RoutingCallsign, TypeError};
use eframe::egui;
use nmea_codec::Position;

use crate::audio::{AudioCommand, AudioHandle, AudioMailbox, AudioStatus, Progress};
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
    pub(crate) tx_control: TxControl,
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

    /// The directory of the files, or `None` if nothing can be saved.
    config_dir: Option<PathBuf>,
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

/// What the user ends a transmission with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TxControl {
    /// A click on the button. It ends what a click began: the microphone, a
    /// file or the silence.
    Button,
    /// The space bar, which is down and goes up. Until then the button does
    /// nothing.
    SpaceBar,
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
    pub(crate) playback: Option<Progress>,
    /// The file or the silence that is transmitted. `None` for the microphone.
    pub(crate) tx_progress: Option<Progress>,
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
    /// Reads the files in `config_dir`, opens the audio devices, and requests
    /// the list of the login server if the saved callsign is valid.
    pub(crate) fn new(
        ctx: &egui::Context,
        config_dir: Option<PathBuf>,
        cmd_tx: SessionHandle,
        evt_rx: SessionEvents,
        audio: AudioHandle,
        audio_status_rx: AudioMailbox,
        local_offset: Option<time::UtcOffset>,
    ) -> Self {
        crate::theme::apply(ctx);
        let (settings, unused) = match Settings::load(config_dir.as_deref()) {
            Ok(settings) => (settings, None),
            Err(unused) => (Settings::default(), Some(unused)),
        };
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
            tx_control: TxControl::Button,
            last_slow_data: None,
            heard: if settings.persist_heard_list {
                HeardList::load(config_dir.as_deref())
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
            directory: ReflectorDirectory::bundled(),
            directory_query: String::new(),
            favorites: settings.favorites,
            recents: settings.recents,
            config_dir,
            cmd_tx,
            pending_target: None,
            evt_rx,
            audio,
            audio_status_rx,
        };
        app.open_audio_devices();
        app.apply_rx_audio_mode();
        if read_callsign(&app.callsign).is_ok() {
            app.refresh_directory();
        }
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
                AudioStatus::TxProgress(progress) => {
                    self.audio_state.tx_progress = progress;
                    // The space bar did not begin this, but it may be down since
                    // a start that was refused.
                    if progress.is_some() {
                        self.tx_control = TxControl::Button;
                    }
                }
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

    /// The callsign of the operator, which `purpose` needs.
    ///
    /// # Errors
    ///
    /// The field is empty or has something else. The text says what to do.
    fn own_callsign(&self, purpose: &str) -> Result<RoutingCallsign, String> {
        if self.callsign.trim().is_empty() {
            return Err(format!(
                "{purpose} needs your callsign; click SET CALLSIGN and enter it"
            ));
        }
        read_callsign(&self.callsign).map_err(|error| {
            format!(
                "{purpose} needs your callsign, and {:?} is none: {error}",
                self.callsign
            )
        })
    }

    /// Asks the login server for its list. That needs a callsign.
    pub(crate) fn refresh_directory(&mut self) {
        match self.own_callsign("The list of the DPlus login server") {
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
            Err(error) => {
                self.directory.set_status(error.clone());
                self.last_error = Some(error);
            }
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
                Some("Already linked, or an attempt is under way; end it first".to_owned());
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

    /// Ends the link or the attempts to make one, and saves the files.
    pub(crate) fn try_disconnect(&mut self) {
        self.cmd_tx.disconnect();
        for failure in self.files().save() {
            self.report_error(failure);
        }
    }

    /// Saves the settings.
    pub(crate) fn persist_settings(&mut self) {
        let result = self.current_settings().save(self.config_dir.as_deref());
        if let Some(failure) = save_failure("settings", result) {
            self.report_error(failure);
        }
    }

    /// What has to be in the files now.
    pub(crate) fn files(&self) -> Files {
        Files {
            directory: self.config_dir.clone(),
            settings: self.current_settings(),
            heard: self.persist_heard_list.then(|| self.heard.clone()),
        }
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

    /// Does what a click on the button of the microphone asks for: it begins a
    /// transmission, or ends one that the space bar does not hold.
    pub(crate) fn click_transmit(&mut self) {
        if self.tx_control == TxControl::SpaceBar {
            return;
        }
        if self.active_tx {
            self.stop_transmission();
        } else if matches!(self.status, ConnStatus::Connected { .. }) {
            self.audio.send(AudioCommand::StartTx);
        } else {
            self.append_log_line(LogLevel::Error, "cannot transmit: not linked".into());
        }
    }

    /// Ends the transmission, whatever began it.
    pub(crate) fn stop_transmission(&self) {
        self.audio.send(AudioCommand::StopTx);
    }

    /// Begins a transmission when the space bar goes down, unless a field has
    /// the focus, and ends that transmission when the space bar is up. While a
    /// file or the silence is transmitted, it says that the voice is not.
    fn follow_space_bar(&mut self, ctx: &egui::Context) {
        let typing = ctx.memory(|memory| memory.focused().is_some());
        let connected = matches!(self.status, ConnStatus::Connected { .. });
        let (goes_down, is_down) = ctx.input(|input| {
            let goes_down = input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Space,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            });
            (goes_down, input.key_down(egui::Key::Space))
        });
        if !is_down {
            self.release_space_bar();
        } else if goes_down && !typing && connected {
            if !self.active_tx {
                self.tx_control = TxControl::SpaceBar;
                self.audio.send(AudioCommand::StartTx);
            } else if self.audio_state.tx_progress.is_some() {
                self.last_error = Some(
                    "Your voice is not sent while a file or the silence is; click TX ACTIVE to end \
                     that first"
                        .to_owned(),
                );
            }
        }
    }

    /// Ends the transmission that the space bar holds, if there is one.
    fn release_space_bar(&mut self) {
        if self.tx_control == TxControl::SpaceBar {
            self.tx_control = TxControl::Button;
            self.stop_transmission();
        }
    }

    /// Opens the audio devices that were chosen, and saves the settings.
    pub(crate) fn apply_audio_devices(&mut self) {
        self.open_audio_devices();
        self.persist_settings();
    }

    /// Opens the audio devices that were chosen, or else those of the system.
    fn open_audio_devices(&self) {
        self.audio.send(AudioCommand::SelectDevices {
            input: (!self.input_device.is_empty()).then(|| self.input_device.clone()),
            output: (!self.output_device.is_empty()).then(|| self.output_device.clone()),
        });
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

    /// Begins to record received audio, in the directory `recordings` beside
    /// the settings.
    pub(crate) fn start_recording(&mut self) {
        if let Some(directory) = &self.config_dir {
            self.audio.send(AudioCommand::StartRecording {
                directory: directory.join("recordings"),
            });
        } else {
            self.report_error("cannot record: there is no configuration directory".to_owned());
        }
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

    /// Transmits two seconds of silence.
    pub(crate) fn transmit_silence(&self) {
        self.audio.send(AudioCommand::TransmitSilence);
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

    /// Takes what the session and the audio thread have reported, and asks to
    /// be called again in 50 ms.
    pub(crate) fn take_reports(&mut self, ctx: &egui::Context) {
        self.drain_events();
        self.drain_audio_status();
        // A window that loses the keyboard does not learn that a key goes up.
        if !ctx.input(|input| input.raw.focused) {
            self.release_space_bar();
        }

        // Without this, egui would sleep until the user does something.
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    /// Draws the window, and does what the user asks for with it.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.follow_space_bar(&ctx);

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
        let operator = self.own_callsign("A link")?;
        let reflector = read_callsign(&self.reflector_callsign).map_err(|error| {
            format!("reflector callsign {:?}: {error}", self.reflector_callsign)
        })?;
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

/// Reads the callsign in a field. Spaces around it and small letters do not
/// matter.
fn read_callsign(text: &str) -> Result<RoutingCallsign, TypeError> {
    text.trim().to_ascii_uppercase().parse()
}

/// The contents of the files at one moment. Another thread can save them while
/// the window goes on or closes.
pub(crate) struct Files {
    /// The directory of the files, or `None` if nothing can be saved.
    directory: Option<PathBuf>,
    settings: Settings,
    /// The stations that were heard, if the user wants to keep them.
    heard: Option<HeardList>,
}

impl Files {
    /// Saves them. Returns what was not saved, and why.
    pub(crate) fn save(&self) -> Vec<String> {
        let directory = self.directory.as_deref();
        let settings = save_failure("settings", self.settings.save(directory));
        let heard = self
            .heard
            .as_ref()
            .and_then(|heard| save_failure("heard stations", heard.save(directory)));
        settings.into_iter().chain(heard).collect()
    }
}

/// What the user has to know if a file was not saved. The log file gets both
/// cases.
fn save_failure(what: &str, result: Result<(), crate::persistence::FileError>) -> Option<String> {
    let Err(error) = result else {
        tracing::debug!("saved the {what}");
        return None;
    };
    let message = format!("saving the {what}: {error}");
    tracing::error!(%message);
    Some(message)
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

#[cfg(test)]
mod window_tests;

#[cfg(test)]
mod tests {
    use super::{LogFilter, LogLevel, build_slow_data_update};
    use crate::audio::AudioCommand;
    use crate::geo;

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
