//! APRS through the radio's TNC: configuration, state, and what was heard.

use std::collections::{BTreeMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use ::aprs::{
    AprsData, AprsFrameHeader, AprsPosition, AprsSymbol, Course, DirectMessageAddressee, MessageId,
    MessageText, PositionReport, PositionReportText, ReportState, Speed, Tocall,
};
use ax25_codec::{Ax25Address, Ax25Packet, DigipeaterPath};
use kenwood_thd75::types::TncDataBand as RadioTncDataBand;
use kiss_link::{
    DataRate, Duplex, KissSettings, KissTimeError, NoPacket, Persistence, Received, SlotTime,
    TxDelay, TxTail,
};
use nmea_codec::Position;

use crate::automation::AutomationError;
use crate::identifiers::SettingSnapshotId;

/// How many activities, and how many stations, are kept.
const ACTIVITY_CAPACITY: usize = 1_000;

/// Speed of the packets on the air.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AprsPacketDataRate {
    /// 1200 bit/s with audio tones (AFSK), as usual on the APRS frequencies.
    Bps1200,
    /// 9600 bit/s (GMSK).
    Bps9600,
}

impl From<AprsPacketDataRate> for DataRate {
    fn from(value: AprsPacketDataRate) -> Self {
        match value {
            AprsPacketDataRate::Bps1200 => Self::Bps1200,
            AprsPacketDataRate::Bps9600 => Self::Bps9600,
        }
    }
}

/// Band that the TNC uses (Menu 506).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TncDataBand {
    /// Band A.
    A,
    /// Band B.
    B,
}

impl From<TncDataBand> for RadioTncDataBand {
    fn from(value: TncDataBand) -> Self {
        match value {
            TncDataBand::A => Self::A,
            TncDataBand::B => Self::B,
        }
    }
}

impl From<RadioTncDataBand> for TncDataBand {
    fn from(value: RadioTncDataBand) -> Self {
        match value {
            RadioTncDataBand::A => Self::A,
            RadioTncDataBand::B => Self::B,
        }
    }
}

/// Interface on which the radio speaks KISS (Menu 983).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AprsKissInterface {
    /// USB, stored as 0.
    Usb,
    /// Bluetooth, stored as 1.
    Bluetooth,
}

impl AprsKissInterface {
    /// Return the number that the radio stores for Menu 983.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Usb => 0,
            Self::Bluetooth => 1,
        }
    }
}

impl From<AprsKissInterface> for u8 {
    fn from(value: AprsKissInterface) -> Self {
        value.as_raw()
    }
}

/// How
/// [`AutomationController::start_aprs`](crate::AutomationController::start_aprs)
/// learns the band of the TNC and that the radio speaks KISS on this interface.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AprsStartAuthority {
    /// From settings that were read: the usual case.
    ///
    /// The set must be the latest one and contain `radio.KissModeInterface`
    /// (Menu 983) and `aprs.TncDataBand` (Menu 506).
    SettingsSnapshot {
        /// Number of the set.
        snapshot_id: SettingSnapshotId,
        /// Interface of the present connection. Menu 983 must have the same.
        expected_kiss_interface: AprsKissInterface,
    },
    /// From the result of
    /// [`AutomationController::recover_aprs_current_mode`](crate::AutomationController::recover_aprs_current_mode),
    /// after a new connection.
    ///
    /// The radio must have this serial number, its TNC must be off, and set to this
    /// band.
    CurrentModeRecovery {
        /// Serial number in that result.
        expected_radio_serial_number: String,
        /// Band in that result.
        expected_data_band: TncDataBand,
    },
}

/// How to receive and send packets.
///
/// [`Self::validate`] checks it. The default can only receive: no callsign,
/// path `WIDE1-1,WIDE2-1`, 1200 bit/s, symbol `/>` (car), TX delay 500 ms,
/// persistence 128, slot time 100 ms, TX tail 30 ms, half duplex.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AprsSessionConfig {
    /// Callsign of the own station with its SSID, such as `N0CALL-9`. Empty to
    /// receive only.
    pub station_callsign: String,
    /// Digipeater path with commas, such as `WIDE1-1,WIDE2-1`. Empty for none.
    pub path: String,
    /// Speed on the air.
    pub data_rate: AprsPacketDataRate,
    /// Table of the own symbol, `/` or `\`, or a letter or digit to lay over it.
    pub symbol_table: String,
    /// Character of the own symbol in that table.
    pub symbol_code: String,
    /// Time between the start of the transmission and the packet, in steps of 10
    /// ms: 0 to 120.
    pub tx_delay_10ms: u8,
    /// Chance to transmit in a free slot: (value + 1) / 256.
    pub persistence: u8,
    /// Time of a slot, in steps of 10 ms: 0 to 250.
    pub slot_time_10ms: u8,
    /// Time that the transmission goes on after the packet, in steps of 10 ms.
    pub tx_tail_10ms: u8,
    /// Whether to transmit without waiting for a free channel.
    pub full_duplex: bool,
}

impl Default for AprsSessionConfig {
    fn default() -> Self {
        Self {
            station_callsign: String::new(),
            path: "WIDE1-1,WIDE2-1".to_owned(),
            data_rate: AprsPacketDataRate::Bps1200,
            symbol_table: "/".to_owned(),
            symbol_code: ">".to_owned(),
            tx_delay_10ms: 50,
            persistence: 128,
            slot_time_10ms: 10,
            tx_tail_10ms: 3,
            full_duplex: false,
        }
    }
}

/// How far a start or stop of APRS is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AprsSessionPhase {
    /// APRS does not run.
    Inactive,
    /// The radio changes to KISS.
    Starting,
    /// Packets are received.
    Active,
    /// The radio leaves KISS, and its firmware is checked.
    Restoring,
    /// KISS could not be started or ended, or receiving failed.
    Failed,
}

/// State of APRS, with counters.
///
/// The counters begin with each start of APRS, `dropped_activities` with the
/// connection.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AprsSessionStatus {
    /// Whether APRS runs.
    pub phase: AprsSessionPhase,
    /// Number of the last start of APRS, counted from 1. 0 before the first.
    pub session_id: u64,
    /// Time of that start in milliseconds since 1970 (UTC).
    pub started_at_unix_ms: Option<u64>,
    /// Its configuration.
    pub configuration: Option<AprsSessionConfig>,
    /// Packets that were received.
    pub received_packets: u64,
    /// Packets that were sent.
    pub transmitted_packets: u64,
    /// Received frames that are no AX.25 packets.
    pub decode_failures: u64,
    /// Activities that are not kept any more: only the last 1,000 are.
    pub dropped_activities: u64,
    /// The last error. `None` when APRS starts or ends without one.
    pub last_error: Option<String>,
}

impl Default for AprsSessionStatus {
    fn default() -> Self {
        Self {
            phase: AprsSessionPhase::Inactive,
            session_id: 0,
            started_at_unix_ms: None,
            configuration: None,
            received_packets: 0,
            transmitted_packets: 0,
            decode_failures: 0,
            dropped_activities: 0,
            last_error: None,
        }
    }
}

/// Where an activity comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AprsActivityDirection {
    /// A received packet.
    Rx,
    /// A sent packet.
    Tx,
    /// No packet: a note about the session, a KISS control frame or an error.
    System,
}

/// What an activity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AprsActivityKind {
    /// APRS starts, runs or stops.
    Session,
    /// Position of the sender, also as Mic-E and with weather.
    Position,
    /// Message, bulletin, acknowledgement or rejection.
    Message,
    /// Status text.
    Status,
    /// Object.
    Object,
    /// Item.
    Item,
    /// Weather without a position.
    Weather,
    /// Telemetry values.
    Telemetry,
    /// Query to stations.
    Query,
    /// Packet of another station that the sender passes on.
    ThirdParty,
    /// Maidenhead locator.
    Grid,
    /// Sentence of a GPS receiver.
    RawGps,
    /// What the sender can do.
    Capabilities,
    /// Data of a direction finder.
    DirectionFinding,
    /// Data in a format of a user.
    UserDefined,
    /// Invalid or test data.
    Test,
    /// Data of a Peet Bros weather station.
    RawWeather,
    /// AX.25 packet without APRS data.
    Ax25,
    /// KISS control frame from the TNC.
    KissControl,
    /// Received frame that is no AX.25 packet.
    DecodeError,
    /// Error of the session or of a transmission.
    Error,
}

/// A packet or an event.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AprsActivityRecord {
    /// Its number, which rises through all sessions of the connection. 0 if it
    /// could not be kept because the numbers have come to their end.
    pub sequence: u64,
    /// [`AprsSessionStatus::session_id`] at that time.
    pub session_id: u64,
    /// Time in milliseconds since 1970 (UTC).
    pub timestamp_unix_ms: u64,
    /// Whether it was received or sent.
    pub direction: AprsActivityDirection,
    /// What it is.
    pub kind: AprsActivityKind,
    /// Callsign of the sender, for packets.
    pub source: Option<String>,
    /// AX.25 destination, for packets. For APRS it names the program or radio, not
    /// the receiver.
    pub destination: Option<String>,
    /// Digipeaters, with `*` behind those that have repeated the packet.
    pub path: Vec<String>,
    /// A line for a user.
    pub summary: String,
    /// The packet as `SOURCE>DESTINATION,PATH:text`, with unprintable bytes as
    /// `<0x0d>`. Other data as hexadecimal bytes. Empty for notes and errors.
    pub raw_packet: String,
    /// Bytes of the AX.25 frame. Empty for events and for a damaged frame.
    pub raw_ax25: Vec<u8>,
    /// Latitude of the station, object or item in decimal degrees, north positive.
    pub latitude: Option<f64>,
    /// Longitude of the station, object or item in decimal degrees, east positive.
    pub longitude: Option<f64>,
    /// Its speed in knots.
    pub speed_knots: Option<f64>,
    /// Its course in degrees.
    pub course_degrees: Option<u16>,
}

/// What is known of a station that was heard since the last start.
///
/// Position, speed and course are those of its last own position report.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AprsStationRecord {
    /// Callsign with SSID.
    pub callsign: String,
    /// Time of its last packet in milliseconds since 1970 (UTC).
    pub last_heard_unix_ms: u64,
    /// Its packets.
    pub packet_count: u64,
    /// Latitude in decimal degrees, north positive.
    pub latitude: Option<f64>,
    /// Longitude in decimal degrees, east positive.
    pub longitude: Option<f64>,
    /// Speed in knots.
    pub speed_knots: Option<f64>,
    /// Course in degrees.
    pub course_degrees: Option<u16>,
    /// Path of its last packet, as in [`AprsActivityRecord::path`].
    pub path: Vec<String>,
    /// [`AprsActivityRecord::summary`] of its last packet.
    pub latest_summary: String,
}

/// State of APRS with activities and stations.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AprsOperationalSnapshot {
    /// State and counters.
    pub status: AprsSessionStatus,
    /// Activities behind the given number, oldest first.
    pub activities: Vec<AprsActivityRecord>,
    /// Stations, last heard first. At most 1,000: a new one replaces the one heard
    /// longest ago.
    pub stations: Vec<AprsStationRecord>,
    /// Number for the next call of
    /// [`AutomationController::aprs_snapshot`](crate::AutomationController::aprs_snapshot).
    pub latest_sequence: u64,
    /// Whether activities behind the number that was given are missing.
    pub history_truncated: bool,
}

/// A checked [`AprsSessionConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsConfiguration {
    pub(crate) source: Option<Ax25Address>,
    pub(crate) path: DigipeaterPath,
    pub(crate) symbol: AprsSymbol,
    pub(crate) modem: KissSettings,
}

impl AprsConfiguration {
    /// Return the own address, or `None` to receive only.
    #[must_use]
    pub const fn source(&self) -> Option<&Ax25Address> {
        self.source.as_ref()
    }
    /// Return the digipeater path.
    #[must_use]
    pub const fn path(&self) -> &DigipeaterPath {
        &self.path
    }
    /// Return the own symbol.
    #[must_use]
    pub const fn symbol(&self) -> AprsSymbol {
        self.symbol
    }
    /// Return how the TNC transmits. Every field has a value.
    #[must_use]
    pub const fn modem(&self) -> &KissSettings {
        &self.modem
    }
}

impl TryFrom<AprsSessionConfig> for AprsConfiguration {
    type Error = AutomationError;
    fn try_from(value: AprsSessionConfig) -> Result<Self, Self::Error> {
        value.validate()
    }
}

impl AprsSessionConfig {
    /// Check all fields. Asks no radio.
    ///
    /// Spaces around the callsign are ignored, and lower case letters become upper
    /// case.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::InvalidAprsConfiguration`] if a field is wrong.
    ///
    /// # Examples
    ///
    /// ```
    /// use azimuth_core::AprsSessionConfig;
    ///
    /// let config = AprsSessionConfig {
    ///     station_callsign: "n0call-9".to_owned(),
    ///     ..AprsSessionConfig::default()
    /// };
    /// let checked = config.validate()?;
    /// assert_eq!(checked.source().ok_or("no callsign")?.to_string(), "N0CALL-9");
    /// assert_eq!(checked.path().to_string(), "WIDE1-1,WIDE2-1");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn validate(&self) -> Result<AprsConfiguration, AutomationError> {
        let modem = self
            .modem()
            .map_err(|error| invalid_config(&error.to_string()))?;
        let station = self.station_callsign.trim().to_ascii_uppercase();
        let source = if station.is_empty() {
            None
        } else {
            Some(station.parse::<Ax25Address>().map_err(|error| {
                invalid_config(&format!("invalid source station {station}: {error}"))
            })?)
        };
        let path = self
            .path
            .parse::<DigipeaterPath>()
            .map_err(|error| invalid_config(&format!("invalid path: {error}")))?;
        let symbol_table = one_symbol(&self.symbol_table, "symbol table")?;
        let symbol_code = one_symbol(&self.symbol_code, "symbol code")?;
        let symbol = AprsSymbol::from_chars(symbol_table, symbol_code)
            .map_err(|error| invalid_config(&format!("invalid APRS symbol: {error}")))?;

        Ok(AprsConfiguration {
            source,
            path,
            symbol,
            modem,
        })
    }

    /// How the TNC transmits.
    fn modem(&self) -> Result<KissSettings, KissTimeError> {
        let duplex = if self.full_duplex {
            Duplex::Full
        } else {
            Duplex::Half
        };
        Ok(KissSettings {
            tx_delay: Some(TxDelay::try_from(self.tx_delay_10ms)?),
            persistence: Some(Persistence::new(self.persistence)),
            slot_time: Some(SlotTime::try_from(self.slot_time_10ms)?),
            tx_tail: Some(TxTail::try_from(self.tx_tail_10ms)?),
            duplex: Some(duplex),
            data_rate: Some(self.data_rate.into()),
        })
    }
}

fn one_symbol(value: &str, label: &str) -> Result<char, AutomationError> {
    let mut chars = value.chars();
    let Some(symbol) = chars.next() else {
        return Err(invalid_config(&format!(
            "{label} must contain one printable ASCII character"
        )));
    };
    if chars.next().is_some() || !symbol.is_ascii() || !('!'..='~').contains(&symbol) {
        return Err(invalid_config(&format!(
            "{label} must contain one printable ASCII character"
        )));
    }
    Ok(symbol)
}

fn invalid_config(detail: &str) -> AutomationError {
    AutomationError::InvalidAprsConfiguration {
        detail: detail.to_owned(),
    }
}

/// State, activities and stations of APRS. The session writes, the app reads.
#[derive(Debug)]
pub(crate) struct AprsActivityStore {
    status: AprsSessionStatus,
    activities: VecDeque<AprsActivityRecord>,
    stations: BTreeMap<String, AprsStationRecord>,
    next_sequence: u64,
    next_session_id: u64,
}

impl Default for AprsActivityStore {
    fn default() -> Self {
        Self {
            status: AprsSessionStatus::default(),
            activities: VecDeque::with_capacity(ACTIVITY_CAPACITY),
            stations: BTreeMap::new(),
            next_sequence: 1,
            next_session_id: 1,
        }
    }
}

impl AprsActivityStore {
    pub(crate) fn ensure_can_start(&self) -> Result<(), AutomationError> {
        if self.next_session_id == 0 || self.next_sequence == 0 {
            return Err(AutomationError::IdentifierExhausted);
        }
        Ok(())
    }

    /// Give a new session its identifier, without stations and packets.
    fn open_session(&mut self, config: AprsSessionConfig) -> Result<(), AutomationError> {
        self.ensure_can_start()?;
        let session_id = take_identifier(&mut self.next_session_id)
            .ok_or(AutomationError::IdentifierExhausted)?;
        self.stations.clear();
        self.status = AprsSessionStatus {
            session_id,
            configuration: Some(config),
            dropped_activities: self.status.dropped_activities,
            ..AprsSessionStatus::default()
        };
        Ok(())
    }

    pub(crate) fn begin_start(&mut self, config: AprsSessionConfig) -> Result<(), AutomationError> {
        self.open_session(config)?;
        self.status.phase = AprsSessionPhase::Starting;
        self.status.started_at_unix_ms = Some(unix_milliseconds());
        self.push_session_note(
            "Switching the radio to KISS. The screen, the keys and the settings wait until APRS stops.",
        );
        Ok(())
    }

    pub(crate) fn mark_active(&mut self) {
        self.status.phase = AprsSessionPhase::Active;
        self.status.last_error = None;
        self.push_session_note("Receiving packets.");
    }

    pub(crate) fn mark_restoring(&mut self) {
        self.status.phase = AprsSessionPhase::Restoring;
        self.push_session_note("Stopping KISS and checking the radio.");
    }

    pub(crate) fn mark_inactive(&mut self) {
        self.status.phase = AprsSessionPhase::Inactive;
        self.status.last_error = None;
        self.push_session_note(
            "KISS has stopped. The screen, the keys and the settings can be used again.",
        );
    }

    pub(crate) fn mark_start_failed_after_restoration(&mut self, detail: &str) {
        self.status.phase = AprsSessionPhase::Inactive;
        self.status.last_error = Some(detail.to_owned());
        self.push_error(format!(
            "APRS did not start; the radio takes commands again: {detail}"
        ));
    }

    /// Record a start that the radio refused although it still takes commands.
    pub(crate) fn record_start_refusal(
        &mut self,
        config: AprsSessionConfig,
        user_detail: &str,
    ) -> Result<(), AutomationError> {
        self.open_session(config)?;
        self.status.last_error = Some(user_detail.to_owned());
        self.push_error(format!(
            "APRS did not start; the radio still takes commands: {user_detail}"
        ));
        Ok(())
    }

    pub(crate) fn mark_failed(&mut self, detail: String) {
        self.status.phase = AprsSessionPhase::Failed;
        self.push_operation_error(detail);
    }

    pub(crate) fn push_operation_error(&mut self, detail: String) {
        self.status.last_error = Some(detail.clone());
        self.push_error(detail);
    }

    pub(crate) fn push_session_note(&mut self, summary: &str) {
        drop(self.push_record(self.event(AprsActivityKind::Session, summary.to_owned())));
    }

    fn push_error(&mut self, summary: String) {
        drop(self.push_record(self.event(AprsActivityKind::Error, summary)));
    }

    /// A row about something other than a packet.
    fn event(&self, kind: AprsActivityKind, summary: String) -> AprsActivityRecord {
        AprsActivityRecord {
            sequence: 0,
            session_id: self.status.session_id,
            timestamp_unix_ms: unix_milliseconds(),
            direction: AprsActivityDirection::System,
            kind,
            source: None,
            destination: None,
            path: Vec::new(),
            summary,
            raw_packet: String::new(),
            raw_ax25: Vec::new(),
            latitude: None,
            longitude: None,
            speed_knots: None,
            course_degrees: None,
        }
    }

    /// A row about a packet.
    fn packet(&self, direction: AprsActivityDirection, packet: &Ax25Packet) -> AprsActivityRecord {
        let header = &packet.header;
        let source = header.source.to_string();
        let data = AprsData::from_bytes_with_destination(
            packet.information(),
            header.destination.callsign.as_str(),
        );
        let (kind, summary) = data.as_ref().map_or_else(
            |_| {
                (
                    AprsActivityKind::Ax25,
                    format!(
                        "{source}: {}",
                        String::from_utf8_lossy(packet.information())
                    ),
                )
            },
            |data| describe(&source, data),
        );
        let report = data.as_ref().ok().and_then(AprsData::position_report);
        let position = report.map(AprsPosition::position);
        AprsActivityRecord {
            direction,
            source: Some(source),
            destination: Some(header.destination.to_string()),
            path: header.digipeaters.iter().map(ToString::to_string).collect(),
            raw_packet: packet.to_string(),
            raw_ax25: packet.to_bytes(),
            latitude: position.map(|position| position.latitude.degrees()),
            longitude: position.map(|position| position.longitude.degrees()),
            speed_knots: report.and_then(AprsPosition::speed).map(Speed::as_knots),
            course_degrees: report
                .and_then(AprsPosition::course)
                .map(Course::as_degrees),
            ..self.event(kind, summary)
        }
    }

    pub(crate) fn status(&self) -> AprsSessionStatus {
        self.status.clone()
    }

    /// Record what the TNC has sent.
    pub(crate) fn push_received(&mut self, received: Received) -> AprsActivityRecord {
        match received {
            Received::Packet(packet) => {
                self.status.received_packets = self.status.received_packets.saturating_add(1);
                self.push_record(self.packet(AprsActivityDirection::Rx, &packet))
            }
            Received::NoPacket(NoPacket::Unreadable { data, error }) => {
                self.push_decode_error(data, format!("AX.25 decode failed: {error}"))
            }
            Received::NoPacket(NoPacket::Damaged(error)) => {
                self.push_decode_error(Vec::new(), format!("damaged KISS frame: {error}"))
            }
            Received::NoPacket(NoPacket::Frame(frame)) => self.push_record(AprsActivityRecord {
                raw_packet: hex_bytes(&frame.data),
                ..self.event(
                    AprsActivityKind::KissControl,
                    format!("KISS control frame: {:?}", frame.command),
                )
            }),
        }
    }

    /// Record a frame that is no packet. A damaged one has no bytes.
    fn push_decode_error(&mut self, raw_ax25: Vec<u8>, summary: String) -> AprsActivityRecord {
        self.status.decode_failures = self.status.decode_failures.saturating_add(1);
        self.push_record(AprsActivityRecord {
            direction: AprsActivityDirection::Rx,
            raw_packet: hex_bytes(&raw_ax25),
            raw_ax25,
            ..self.event(AprsActivityKind::DecodeError, summary)
        })
    }

    pub(crate) fn build_message(
        &self,
        addressee: &str,
        text: &str,
        message_id: Option<&str>,
    ) -> Result<Ax25Packet, AutomationError> {
        let (header, _) = self.transmit_header()?;
        let addressee = DirectMessageAddressee::new(addressee).map_err(|error| {
            AutomationError::AprsOperation {
                detail: format!("invalid message addressee: {error}"),
            }
        })?;
        let text = MessageText::new(text).map_err(|error| AutomationError::AprsOperation {
            detail: format!("invalid message text: {error}"),
        })?;
        let message_id = message_id
            .map(MessageId::new)
            .transpose()
            .map_err(|error| AutomationError::AprsOperation {
                detail: format!("invalid message ID: {error}"),
            })?;
        Ok(header.message(&addressee, &text, message_id.as_ref()))
    }

    pub(crate) fn build_position(
        &self,
        latitude: f64,
        longitude: f64,
        comment: &str,
    ) -> Result<Ax25Packet, AutomationError> {
        let position =
            Position::new(latitude, longitude).map_err(|error| AutomationError::AprsOperation {
                detail: format!("invalid position: {error}"),
            })?;
        let comment =
            PositionReportText::new(comment).map_err(|error| AutomationError::AprsOperation {
                detail: format!("invalid position text: {error}"),
            })?;
        let (header, symbol) = self.transmit_header()?;
        Ok(header.position_report(&PositionReport {
            position,
            symbol,
            comment,
        }))
    }

    /// The header and symbol of the station that is configured to transmit.
    fn transmit_header(&self) -> Result<(AprsFrameHeader, AprsSymbol), AutomationError> {
        let runtime = self.active_runtime()?;
        let source = runtime
            .source
            .ok_or_else(|| AutomationError::AprsOperation {
                detail: "set a valid source callsign before transmitting".to_owned(),
            })?;
        let tocall = Tocall::new("APRS").map_err(|error| invalid_config(&error.to_string()))?;
        Ok((
            AprsFrameHeader::new(source, tocall, runtime.path),
            runtime.symbol,
        ))
    }

    fn active_runtime(&self) -> Result<AprsConfiguration, AutomationError> {
        if self.status.phase != AprsSessionPhase::Active {
            return Err(AutomationError::AprsModeInactive);
        }
        self.status
            .configuration
            .as_ref()
            .ok_or(AutomationError::AprsModeInactive)?
            .validate()
    }

    pub(crate) fn push_transmitted(&mut self, packet: &Ax25Packet) -> AprsActivityRecord {
        self.status.transmitted_packets = self.status.transmitted_packets.saturating_add(1);
        self.push_record(self.packet(AprsActivityDirection::Tx, packet))
    }

    pub(crate) fn snapshot(&self, after_sequence: Option<u64>) -> AprsOperationalSnapshot {
        let after = after_sequence.unwrap_or(0);
        let oldest = self
            .activities
            .front()
            .map_or(self.next_sequence, |row| row.sequence);
        let history_truncated =
            self.next_sequence == 0 || (after > 0 && after.saturating_add(1) < oldest);
        let activities = self
            .activities
            .iter()
            .filter(|row| row.sequence > after)
            .cloned()
            .collect();
        let mut stations: Vec<AprsStationRecord> = self.stations.values().cloned().collect();
        stations.sort_by(|left, right| {
            right
                .last_heard_unix_ms
                .cmp(&left.last_heard_unix_ms)
                .then_with(|| left.callsign.cmp(&right.callsign))
        });
        AprsOperationalSnapshot {
            status: self.status.clone(),
            activities,
            stations,
            latest_sequence: if self.next_sequence == 0 {
                u64::MAX
            } else {
                self.next_sequence - 1
            },
            history_truncated,
        }
    }

    fn push_record(&mut self, mut record: AprsActivityRecord) -> AprsActivityRecord {
        let Some(sequence) = take_identifier(&mut self.next_sequence) else {
            self.status.dropped_activities = self.status.dropped_activities.saturating_add(1);
            record.sequence = 0;
            return record;
        };
        record.sequence = sequence;
        if record.direction == AprsActivityDirection::Rx
            && let Some(source) = record.source.clone()
        {
            if !self.stations.contains_key(&source) && self.stations.len() >= ACTIVITY_CAPACITY {
                let oldest = self
                    .stations
                    .iter()
                    .min_by(|(left_call, left), (right_call, right)| {
                        left.last_heard_unix_ms
                            .cmp(&right.last_heard_unix_ms)
                            .then_with(|| left_call.cmp(right_call))
                    })
                    .map(|(callsign, _)| callsign.clone());
                if let Some(oldest) = oldest {
                    drop(self.stations.remove(&oldest));
                }
            }
            let station = self
                .stations
                .entry(source.clone())
                .or_insert(AprsStationRecord {
                    callsign: source,
                    last_heard_unix_ms: record.timestamp_unix_ms,
                    packet_count: 0,
                    latitude: None,
                    longitude: None,
                    speed_knots: None,
                    course_degrees: None,
                    path: Vec::new(),
                    latest_summary: String::new(),
                });
            station.last_heard_unix_ms = record.timestamp_unix_ms;
            station.packet_count = station.packet_count.saturating_add(1);
            if record.kind == AprsActivityKind::Position {
                station.latitude = record.latitude;
                station.longitude = record.longitude;
                station.speed_knots = record.speed_knots;
                station.course_degrees = record.course_degrees;
            }
            station.path.clone_from(&record.path);
            station.latest_summary.clone_from(&record.summary);
        }
        while self.activities.len() >= ACTIVITY_CAPACITY {
            drop(self.activities.pop_front());
            self.status.dropped_activities = self.status.dropped_activities.saturating_add(1);
        }
        self.activities.push_back(record.clone());
        record
    }
}

/// The category of the data that `source` sent, and a line about it.
fn describe(source: &str, data: &AprsData) -> (AprsActivityKind, String) {
    match data {
        AprsData::Position(report) => {
            let comment = match report.comment() {
                "" => String::new(),
                comment => format!(" · {comment}"),
            };
            (
                AprsActivityKind::Position,
                format!("{source} position {}{comment}", report.position()),
            )
        }
        AprsData::Object(object) => (
            AprsActivityKind::Object,
            format!(
                "{source} object {} {} at {}",
                object.name,
                state(object.state),
                object.report.position()
            ),
        ),
        AprsData::Item(item) => (
            AprsActivityKind::Item,
            format!(
                "{source} item {} {} at {}",
                item.name,
                state(item.state),
                item.report.position()
            ),
        ),
        AprsData::Message(message) => (
            AprsActivityKind::Message,
            format!("{source} → {}: {}", message.addressee(), message.text()),
        ),
        AprsData::Status(status) => (
            AprsActivityKind::Status,
            format!("{source} status: {}", status.text()),
        ),
        AprsData::PositionlessWeather(report) => (
            AprsActivityKind::Weather,
            report.weather().temperature().map_or_else(
                || format!("{source} weather report"),
                |temperature| format!("{source} weather {} °F", temperature.get()),
            ),
        ),
        AprsData::Telemetry(telemetry) => (
            AprsActivityKind::Telemetry,
            telemetry.sequence().map_or_else(
                || format!("{source} telemetry"),
                |number| format!("{source} telemetry sequence {number}"),
            ),
        ),
        AprsData::Query(query) => (AprsActivityKind::Query, format!("{source} query {query}")),
        AprsData::ThirdParty(packet) => (
            AprsActivityKind::ThirdParty,
            format!("{source} third-party traffic from {}", packet.source),
        ),
        AprsData::Grid(grid) => (AprsActivityKind::Grid, format!("{source} grid {grid}")),
        AprsData::RawGps(text) => (AprsActivityKind::RawGps, format!("{source} GPS: {text}")),
        AprsData::StationCapabilities(capabilities) => (
            AprsActivityKind::Capabilities,
            format!("{source} reports {} capabilities", capabilities.len()),
        ),
        AprsData::AgreloDfJr(_) => (
            AprsActivityKind::DirectionFinding,
            format!("{source} direction-finding report"),
        ),
        AprsData::UserDefined { experiment, .. } => (
            AprsActivityKind::UserDefined,
            format!("{source} user-defined experiment {}", experiment.as_byte()),
        ),
        AprsData::InvalidOrTest(_) => (
            AprsActivityKind::Test,
            format!("{source} invalid/test payload"),
        ),
        AprsData::RawWeather { .. } => (
            AprsActivityKind::RawWeather,
            format!("{source} legacy raw weather payload"),
        ),
    }
}

const fn state(state: ReportState) -> &'static str {
    match state {
        ReportState::Live => "live",
        ReportState::Killed => "killed",
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn unix_milliseconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

fn take_identifier(next: &mut u64) -> Option<u64> {
    let value = *next;
    if value == 0 {
        return None;
    }
    *next = value.checked_add(1).unwrap_or(0);
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn without_a_callsign_a_configuration_can_only_receive() -> TestResult {
        let receive_only = AprsSessionConfig::default().validate()?;
        assert!(
            receive_only.source.is_none(),
            "blank station must be RX-only"
        );

        let configured = AprsSessionConfig {
            station_callsign: "k1abc-7".to_owned(),
            ..AprsSessionConfig::default()
        }
        .validate()?;
        assert_eq!(
            configured.source.map(|source| source.to_string()),
            Some("K1ABC-7".to_owned())
        );
        assert_eq!(configured.path.len(), 2);
        Ok(())
    }

    #[test]
    fn names_that_are_no_addresses_are_refused() {
        for (station_callsign, path, reason) in [
            ("TOOLONG-1", "", "invalid source station TOOLONG-1"),
            ("K1ABC-16", "", "invalid source station K1ABC-16"),
            ("K1ABC-0", "", "invalid source station K1ABC-0"),
            ("K1ABC", "WIDE1-1,WIDE2-16", "invalid path: digipeater 2"),
        ] {
            let result = AprsSessionConfig {
                station_callsign: station_callsign.to_owned(),
                path: path.to_owned(),
                ..AprsSessionConfig::default()
            }
            .validate();
            assert!(
                matches!(
                    &result,
                    Err(AutomationError::InvalidAprsConfiguration { detail })
                        if detail.starts_with(reason)
                ),
                "{reason}: {result:?}"
            );
        }
    }

    #[test]
    fn a_wrong_delay_or_symbol_is_refused() {
        let invalid_delay = AprsSessionConfig {
            tx_delay_10ms: 121,
            ..AprsSessionConfig::default()
        };
        assert!(
            invalid_delay.validate().is_err(),
            "oversized delay rejected"
        );

        let invalid_symbol = AprsSessionConfig {
            symbol_code: "🚗".to_owned(),
            ..AprsSessionConfig::default()
        };
        assert!(
            invalid_symbol.validate().is_err(),
            "non-ASCII symbol rejected"
        );
    }

    #[test]
    fn a_received_position_is_recorded_and_updates_its_station() -> TestResult {
        let packet =
            Ax25Packet::from_text(b"N0CALL-7>APRS,WIDE1-1*:!3515.00N/09745.00W>088/036mobile")?;
        let raw = packet.to_bytes();
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig::default())?;
        store.mark_active();
        let record = store.push_received(Received::Packet(packet));

        assert_eq!(record.direction, AprsActivityDirection::Rx, "direction");
        assert_eq!(record.kind, AprsActivityKind::Position, "kind");
        assert_eq!(record.raw_ax25, raw, "the bytes of the packet");
        assert_eq!(record.source.as_deref(), Some("N0CALL-7"), "source");
        assert_eq!(record.path, ["WIDE1-1*"], "path");
        assert_eq!(
            record.summary, "N0CALL-7 position 35.250000, -97.750000 · 088/036mobile",
            "summary"
        );
        assert_eq!(record.latitude, Some(35.25), "latitude of the record");
        assert_eq!(record.longitude, Some(-97.75), "longitude of the record");
        assert_eq!(record.course_degrees, Some(88), "course of the record");
        let snapshot = store.snapshot(None);
        let [station] = snapshot.stations.as_slice() else {
            return Err(format!("{:?}", snapshot.stations).into());
        };
        assert_eq!(station.latitude, Some(35.25), "latitude of the station");
        assert_eq!(station.longitude, Some(-97.75), "longitude of the station");
        assert_eq!(station.course_degrees, Some(88), "course of the station");
        Ok(())
    }

    #[test]
    fn a_query_is_shown_as_it_was_sent() -> TestResult {
        let packet = Ax25Packet::from_text(b"N0CALL>APRS:?APRSP")?;
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig::default())?;
        store.mark_active();
        let record = store.push_received(Received::Packet(packet));
        assert_eq!(record.kind, AprsActivityKind::Query, "kind");
        assert_eq!(record.summary, "N0CALL query ?APRSP", "summary");
        Ok(())
    }

    #[test]
    fn telemetry_is_shown_with_its_number_if_it_has_one() -> TestResult {
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig::default())?;
        store.mark_active();
        for (report, summary) in [
            (
                "T#042,1,2.5,-3,4,5,10101010",
                "N0CALL telemetry sequence 42",
            ),
            ("T#MIC,1,2,3,4,5,10101010", "N0CALL telemetry"),
        ] {
            let packet = Ax25Packet::from_text(format!("N0CALL>APRS:{report}").as_bytes())?;
            let record = store.push_received(Received::Packet(packet));
            assert_eq!(record.kind, AprsActivityKind::Telemetry, "{report}");
            assert_eq!(record.summary, summary, "{report}");
        }
        Ok(())
    }

    #[test]
    fn an_object_or_item_has_its_own_position_and_not_that_of_the_station() -> TestResult {
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig::default())?;
        for (packet, kind, summary) in [
            (
                b"N0CALL>APRS:;EVENT    *092345z3515.00N/09745.00W>".as_slice(),
                AprsActivityKind::Object,
                "N0CALL object EVENT live at 35.250000, -97.750000",
            ),
            (
                b"N0CALL>APRS:)MARKER_3515.00N/09745.00W>",
                AprsActivityKind::Item,
                "N0CALL item MARKER killed at 35.250000, -97.750000",
            ),
        ] {
            let packet = Ax25Packet::from_text(packet)?;
            let record = store.push_received(Received::Packet(packet));
            assert_eq!(record.kind, kind, "{summary}");
            assert_eq!(record.summary, summary, "summary of the record");
            assert_eq!(record.latitude, Some(35.25), "{summary}");
        }
        let snapshot = store.snapshot(None);
        let [station] = snapshot.stations.as_slice() else {
            return Err(format!("{:?}", snapshot.stations).into());
        };
        assert_eq!(station.packet_count, 2, "both packets count");
        assert_eq!(
            station.latitude, None,
            "the station has sent no position of its own"
        );
        Ok(())
    }

    #[test]
    fn a_sent_message_is_recorded_with_its_bytes() -> TestResult {
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig {
            station_callsign: "K1ABC-7".to_owned(),
            ..AprsSessionConfig::default()
        })?;
        store.mark_active();
        let packet = store.build_message("W1AW", "hello", Some("42"))?;
        let expected = packet.to_bytes();
        let record = store.push_transmitted(&packet);

        assert_eq!(record.direction, AprsActivityDirection::Tx);
        assert_eq!(record.kind, AprsActivityKind::Message);
        assert_eq!(record.raw_ax25, expected);
        assert_eq!(
            record.raw_packet, "K1ABC-7>APRS,WIDE1-1,WIDE2-1::W1AW     :hello{42",
            "the packet as text"
        );
        Ok(())
    }

    #[test]
    fn place_and_text_of_a_position_are_checked() -> TestResult {
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig {
            station_callsign: "K1ABC-7".to_owned(),
            ..AprsSessionConfig::default()
        })?;
        store.mark_active();

        for (latitude, comment, reason) in [
            (35.25, "bad\ntext", "non-printable ASCII byte 0x0A"),
            (
                90.1,
                "text",
                "the latitude 90.1 is not between -90 and 90 degrees",
            ),
        ] {
            let result = store.build_position(latitude, -97.75, comment);
            assert!(
                matches!(&result, Err(AutomationError::AprsOperation { detail })
                    if detail.contains(reason)),
                "{reason}: {result:?}"
            );
        }
        assert_eq!(
            store.build_position(35.25, -97.75, "text")?.to_string(),
            "K1ABC-7>APRS,WIDE1-1,WIDE2-1:!3515.00N/09745.00W>text",
            "the packet as text"
        );
        Ok(())
    }

    #[test]
    fn a_snapshot_tells_that_older_activities_are_gone() -> TestResult {
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig::default())?;
        for index in 0..=ACTIVITY_CAPACITY {
            store.push_session_note(&format!("row {index}"));
        }
        let snapshot = store.snapshot(Some(1));
        assert!(snapshot.history_truncated, "old sequence must report a gap");
        assert_eq!(snapshot.activities.len(), ACTIVITY_CAPACITY);
        assert!(snapshot.status.dropped_activities > 0);
        Ok(())
    }

    #[test]
    fn the_last_numbers_are_used_once_and_then_no_session_begins() -> TestResult {
        let mut store = AprsActivityStore {
            next_session_id: u64::MAX,
            next_sequence: u64::MAX,
            ..Default::default()
        };
        store.begin_start(AprsSessionConfig::default())?;
        store.push_session_note("not retained after exhaustion");
        let snapshot = store.snapshot(None);
        assert_eq!(snapshot.latest_sequence, u64::MAX);
        assert!(
            snapshot.history_truncated,
            "identifier exhaustion was hidden"
        );
        assert_eq!(snapshot.activities.len(), 1);
        assert_eq!(
            snapshot.activities.first().map(|row| row.sequence),
            Some(u64::MAX)
        );
        assert_eq!(snapshot.status.dropped_activities, 1);
        assert!(matches!(
            store.ensure_can_start(),
            Err(AutomationError::IdentifierExhausted)
        ));
        assert!(matches!(
            store.begin_start(AprsSessionConfig::default()),
            Err(AutomationError::IdentifierExhausted)
        ));
        assert_eq!(store.status.session_id, u64::MAX);
        Ok(())
    }

    #[test]
    fn stations_have_a_limit_of_their_own_and_the_oldest_leave() -> TestResult {
        let mut store = AprsActivityStore::default();
        store.begin_start(AprsSessionConfig::default())?;
        for index in 0..=ACTIVITY_CAPACITY {
            let packet = format!("A{index:05}>APRS:!4000.00N/06000.00W>");
            let packet = Ax25Packet::from_text(packet.as_bytes())?;
            drop(store.push_received(Received::Packet(packet)));
        }
        let snapshot = store.snapshot(None);
        assert_eq!(snapshot.stations.len(), ACTIVITY_CAPACITY);
        assert_eq!(snapshot.activities.len(), ACTIVITY_CAPACITY);
        assert!(
            snapshot
                .stations
                .iter()
                .any(|station| station.callsign == "A01000"),
            "latest station was discarded"
        );
        Ok(())
    }
}
