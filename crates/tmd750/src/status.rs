//! What the radio is doing now, and every change as it happens.
//!
//! [`Status`] holds what an operator sees on the panel: the frequency, mode,
//! channel and signal of both bands, their power, squelch and volume, and the
//! state of the TNC, VOX, DV Gateway, GPS, Bluetooth and microSD card.
//! [`TmD750::watch`] reads it and then reports each [`StatusEvent`], whether
//! the change was made at the radio, over another connection or by this
//! program:
//!
//! ```no_run
//! use kenwood_tmd750::{StatusEvent, TmD750};
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut radio = TmD750::find()?;
//!     let mut live = radio.watch().await?;
//!     println!("{}", live.status());
//!
//!     while let Some(event) = live.next().await {
//!         match event? {
//!             StatusEvent::Frequency { band, to, .. } => println!("Band {band} is on {to}"),
//!             StatusEvent::Busy { band, to: true, .. } => println!("Band {band} hears something"),
//!             other => println!("{other}"),
//!         }
//!     }
//!     Ok(())
//! }
//! ```
//!
//! [`TmD750::read_status`] reads the status once. On a connection of your own,
//! [`Radio::read_status`] and [`Radio::watch`] do the same.
//!
//! # What it can and cannot show
//!
//! The radio does not report changes by itself. A [`LiveStatus`] asks for the
//! values again and again, with commands that leave the radio in operation: for
//! the frequency, mode, channel, squelch state and signal of both bands in
//! every round, and for the other values in turn. What changes and changes back
//! between two readings is not seen.
//!
//! No reading tells
//!
//! - whether the radio is transmitting. [`Radio::transmitting_band`] finds that
//!   out in another way
//! - whose D-STAR call it receives, or what a repeater has answered
//! - whether it scans, or records sound or a track log
//! - whether WLAN or Bluetooth has a connection, or a GPS receiver is connected
//! - whether an APRS message or a weather alert has come, or a packet waits to
//!   be sent. [`PcOutput`] can have the packet of a message
//! - whether Break Call, EMR or the Repeater Monitor is on, or the radio
//!   transmits with less power because it is hot.
//!
//! Only programming mode tells the profile in use, the key lock, Mute, and
//! whether the automatic beacons are on. [`TmD750::read_settings`] reads them.
//!
//! # What to look out for
//!
//! - Stop following before another program reads or writes the radio in
//!   programming mode, as [`TmD750::read_settings`] and [`TmD750::back_up`] do,
//!   even if it uses another port of the radio. A reading that arrives just as
//!   programming mode begins can take the answer that the other program waits
//!   for. That program fails then, and the radio can stay in programming mode.
//!   Once it has begun, the radio answers no reading and [`LiveStatus::next`]
//!   ends with a timeout. The few readings that would end the transfer are sent
//!   only right after the answer to another one.
//! - The radio takes every reading for a sign of use. While they go on, it does
//!   not turn itself off (Auto Power Off, Menu 991).
//! - What other stations send as data in D-STAR calls comes in at the port that
//!   Menu 985 names ([`Setting::DvInterface`]), and a line of it can look like
//!   a reply. Let that menu name a port that no program uses for commands.
//! - The [PTT band](Status::ptt_band) is the one of the last transmission,
//!   which can be a beacon on the other band.
//!
//! This was tried with firmware 1.02 and 1.03 running in an emulator, not on a
//! radio.
//!
//! [`PcOutput`]: crate::PcOutput
//! [`Setting::DvInterface`]: crate::Setting::DvInterface
//! [`TmD750::back_up`]: crate::TmD750::back_up
//! [`TmD750::read_settings`]: crate::TmD750::read_settings
//! [`TmD750::read_status`]: crate::TmD750::read_status
//! [`TmD750::watch`]: crate::TmD750::watch

use std::fmt;

use kenwood_transport::Transport;

use crate::error::Error;
use crate::radio::Radio;
use crate::types::{
    Band, BandControl, BandDisplay, BeaconMethod, CatChannelRecord, CurrentMemorySelector,
    DvGatewayMode, Frequency, GpsSettings, OperatingMode, PowerLevel, SMeterReading, SquelchLevel,
    TncState, TuningMode, VolumeLevel, VoxMode,
};

pub use event::StatusEvent;
pub use live::{LiveStatus, ROUND_PAUSE};

mod event;
#[cfg(test)]
pub(crate) mod fixture;
mod live;
#[cfg(test)]
mod tests;

/// What the radio is doing, as far as its commands tell.
///
/// [`TmD750::read_status`](crate::TmD750::read_status) and
/// [`Radio::read_status`] read it, one value after the other, so that two
/// values can be from slightly different moments. Its `Display` is the whole
/// status in a few lines of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    a: BandStatus,
    b: BandStatus,
    roles: BandControl,
    display: BandDisplay,
    tnc: TncState,
    beacon: BeaconMethod,
    vox: VoxMode,
    gateway: DvGatewayMode,
    gps: GpsSettings,
    bluetooth: bool,
    memory_card: bool,
}

impl Status {
    /// One of the two bands.
    #[must_use]
    pub const fn band(&self, band: Band) -> &BandStatus {
        match band {
            Band::A => &self.a,
            Band::B => &self.b,
        }
    }

    const fn band_mut(&mut self, band: Band) -> &mut BandStatus {
        match band {
            Band::A => &mut self.a,
            Band::B => &mut self.b,
        }
    }

    /// The band that the controls of the panel act on.
    #[must_use]
    pub const fn control_band(&self) -> Band {
        self.roles.control
    }

    /// The band that transmits when the PTT is pressed. After a beacon or another
    /// packet on the other band, the radio names the other band here, until it
    /// transmits on the PTT band or starts again.
    #[must_use]
    pub const fn ptt_band(&self) -> Band {
        self.roles.ptt
    }

    /// Whether the display shows both bands or one.
    #[must_use]
    pub const fn display(&self) -> BandDisplay {
        self.display
    }

    /// Whether the TNC runs APRS or KISS, and its data band.
    #[must_use]
    pub const fn tnc(&self) -> TncState {
        self.tnc
    }

    /// When the radio sends its APRS beacon.
    #[must_use]
    pub const fn beacon(&self) -> BeaconMethod {
        self.beacon
    }

    /// Whether sound at an input makes the radio transmit.
    #[must_use]
    pub const fn vox(&self) -> VoxMode {
        self.vox
    }

    /// Whether DV Gateway Mode is on (Menu 650).
    #[must_use]
    pub const fn gateway(&self) -> DvGatewayMode {
        self.gateway
    }

    /// Whether the GPS receiver and its output are on.
    #[must_use]
    pub const fn gps(&self) -> GpsSettings {
        self.gps
    }

    /// Whether Bluetooth is on.
    #[must_use]
    pub const fn bluetooth(&self) -> bool {
        self.bluetooth
    }

    /// Whether the microSD card can be used. [`Radio::get_memory_card_ready`] says
    /// which card that is, and when it cannot.
    #[must_use]
    pub const fn memory_card_ready(&self) -> bool {
        self.memory_card
    }
}

impl fmt::Display for Status {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for band in [Band::A, Band::B] {
            let roles = match (self.control_band() == band, self.ptt_band() == band) {
                (true, true) => " (control and PTT)",
                (true, false) => " (control)",
                (false, true) => " (PTT)",
                (false, false) => "",
            };
            writeln!(formatter, "Band {band}{roles}")?;
            for line in self.band(band).to_string().lines() {
                writeln!(formatter, "  {line}")?;
            }
        }
        writeln!(formatter, "Display: {}", self.display)?;
        writeln!(formatter, "TNC: {}", self.tnc)?;
        writeln!(formatter, "Beacon: {}", self.beacon)?;
        writeln!(formatter, "VOX: {}", self.vox)?;
        writeln!(formatter, "DV Gateway: {}", self.gateway)?;
        writeln!(formatter, "GPS: {}", gps_text(self.gps))?;
        writeln!(formatter, "Bluetooth: {}", on_off(self.bluetooth))?;
        write!(
            formatter,
            "microSD card: {}",
            ready_or_not(self.memory_card)
        )
    }
}

/// What one band is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BandStatus {
    details: CatChannelRecord,
    tuning: TuningMode,
    channel: Option<CurrentMemorySelector>,
    busy: bool,
    signal: SMeterReading,
    power: PowerLevel,
    squelch: SquelchLevel,
    volume: VolumeLevel,
    attenuator: bool,
}

impl BandStatus {
    /// The frequency that the band receives.
    #[must_use]
    pub const fn frequency(&self) -> Frequency {
        self.details.receive_frequency
    }

    /// FM, DV, AM, narrow FM or DR.
    #[must_use]
    pub const fn mode(&self) -> OperatingMode {
        self.details.mode
    }

    /// Everything that belongs to the frequency in use: its step, transmit offset,
    /// tones, digital squelch and UR callsign.
    #[must_use]
    pub const fn details(&self) -> &CatChannelRecord {
        &self.details
    }

    /// Whether the band is on a VFO, a memory channel, a CALL channel or the
    /// D-STAR repeater list.
    #[must_use]
    pub const fn tuning(&self) -> TuningMode {
        self.tuning
    }

    /// The memory channel in use, or `None` when the band is on none.
    #[must_use]
    pub const fn channel(&self) -> Option<CurrentMemorySelector> {
        self.channel
    }

    /// Whether the squelch is open, as when the band hears something.
    #[must_use]
    pub const fn busy(&self) -> bool {
        self.busy
    }

    /// How strong the received signal is.
    #[must_use]
    pub const fn signal(&self) -> SMeterReading {
        self.signal
    }

    /// The power that the band transmits with.
    #[must_use]
    pub const fn power(&self) -> PowerLevel {
        self.power
    }

    /// The squelch level that is set.
    #[must_use]
    pub const fn squelch(&self) -> SquelchLevel {
        self.squelch
    }

    /// The volume that is set.
    #[must_use]
    pub const fn volume(&self) -> VolumeLevel {
        self.volume
    }

    /// Whether the attenuator is on.
    #[must_use]
    pub const fn attenuator(&self) -> bool {
        self.attenuator
    }
}

impl fmt::Display for BandStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.details)?;
        let ur_call = self.details.ur_call.as_str();
        if matches!(self.mode(), OperatingMode::Dv | OperatingMode::Dr) && !ur_call.is_empty() {
            write!(formatter, ", UR {ur_call}")?;
        }
        write!(formatter, "\n{}", self.tuning)?;
        if let Some(channel) = self.channel {
            write!(formatter, " {channel}")?;
        }
        let squelch = if self.busy { "open" } else { "closed" };
        writeln!(formatter, ", squelch {squelch}, signal {}", self.signal)?;
        write!(
            formatter,
            "power {}, squelch level {}, volume {}, attenuator {}",
            self.power,
            self.squelch,
            self.volume,
            on_off(self.attenuator),
        )
    }
}

const fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

const fn ready_or_not(ready: bool) -> &'static str {
    if ready { "ready" } else { "not ready" }
}

fn gps_text(gps: GpsSettings) -> String {
    let (receiver, output) = (on_off(gps.gps_enabled), on_off(gps.pc_output));
    format!("{receiver}, PC output {output}")
}

impl<T: Transport> Radio<T> {
    /// Read what the radio is doing now.
    ///
    /// This takes about 25 commands and leaves the radio in operation.
    /// [`Self::watch`] reports every change from there.
    ///
    /// # Errors
    ///
    /// Returns the error of the first command that fails, as the `get` methods of
    /// this type do.
    pub async fn read_status(&mut self) -> Result<Status, Error> {
        Ok(Status {
            a: self.read_band(Band::A).await?,
            b: self.read_band(Band::B).await?,
            roles: self.get_band_control().await?,
            display: self.get_band_display().await?,
            tnc: self.get_tnc_mode().await?,
            beacon: self.get_beacon_method().await?,
            vox: self.get_vox().await?,
            gateway: self.get_dv_gateway_mode().await?,
            gps: self.get_gps_settings().await?,
            bluetooth: self.get_bluetooth().await?,
            memory_card: self.get_memory_card_ready().await?,
        })
    }

    async fn read_band(&mut self, band: Band) -> Result<BandStatus, Error> {
        // In this order, because of `Item::can_end_a_transfer`.
        let (tuning, channel) = self.read_tuning(band).await?;
        let details = self.get_channel_record(band).await?;
        Ok(BandStatus {
            details,
            tuning,
            channel,
            busy: self.get_busy(band).await?,
            signal: self.get_smeter(band).await?,
            power: self.get_power_level(band).await?,
            squelch: self.get_squelch(band).await?,
            volume: self.get_volume(band).await?,
            attenuator: self.get_attenuator(band).await?,
        })
    }
}

/// One thing to read, short enough to wait for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Item {
    Details(Band),
    Tuning(Band),
    Busy(Band),
    Signal(Band),
    Power(Band),
    Squelch(Band),
    Volume(Band),
    Attenuator(Band),
    Roles,
    Display,
    Tnc,
    Beacon,
    Vox,
    Gateway,
    Gps,
    Bluetooth,
    MemoryCard,
}

impl Item {
    /// What an operator changes all the time.
    const OFTEN: [Self; 8] = [
        Self::Tuning(Band::A),
        Self::Details(Band::A),
        Self::Busy(Band::A),
        Self::Signal(Band::A),
        Self::Tuning(Band::B),
        Self::Details(Band::B),
        Self::Busy(Band::B),
        Self::Signal(Band::B),
    ];

    /// Everything else.
    const IN_TURN: [Self; 17] = [
        Self::Volume(Band::A),
        Self::Volume(Band::B),
        Self::Squelch(Band::A),
        Self::Squelch(Band::B),
        Self::Power(Band::A),
        Self::Power(Band::B),
        Self::Attenuator(Band::A),
        Self::Attenuator(Band::B),
        Self::Roles,
        Self::Display,
        Self::Tnc,
        Self::Beacon,
        Self::Vox,
        Self::Gateway,
        Self::Gps,
        Self::Bluetooth,
        Self::MemoryCard,
    ];

    /// Whether its command can end or disturb the transfer of another program that
    /// has the radio in programming mode.
    ///
    /// The radio then takes the bytes of all its ports for one transfer, in which
    /// an `F` (in `FO`) ends the session and an `R` (in `RA`) asks for a page. It
    /// ignores the other commands here.
    const fn can_end_a_transfer(self) -> bool {
        matches!(self, Self::Details(_) | Self::Attenuator(_))
    }

    /// Read it and put it into `status`.
    async fn read<T: Transport>(
        self,
        radio: &mut Radio<T>,
        status: &mut Status,
    ) -> Result<(), Error> {
        match self {
            Self::Details(band) => {
                status.band_mut(band).details = radio.get_channel_record(band).await?;
            }
            Self::Tuning(band) => {
                let (tuning, channel) = radio.read_tuning(band).await?;
                let band = status.band_mut(band);
                band.tuning = tuning;
                band.channel = channel;
            }
            Self::Busy(band) => status.band_mut(band).busy = radio.get_busy(band).await?,
            Self::Signal(band) => status.band_mut(band).signal = radio.get_smeter(band).await?,
            Self::Power(band) => {
                status.band_mut(band).power = radio.get_power_level(band).await?;
            }
            Self::Squelch(band) => status.band_mut(band).squelch = radio.get_squelch(band).await?,
            Self::Volume(band) => status.band_mut(band).volume = radio.get_volume(band).await?,
            Self::Attenuator(band) => {
                status.band_mut(band).attenuator = radio.get_attenuator(band).await?;
            }
            Self::Roles => status.roles = radio.get_band_control().await?,
            Self::Display => status.display = radio.get_band_display().await?,
            Self::Tnc => status.tnc = radio.get_tnc_mode().await?,
            Self::Beacon => status.beacon = radio.get_beacon_method().await?,
            Self::Vox => status.vox = radio.get_vox().await?,
            Self::Gateway => status.gateway = radio.get_dv_gateway_mode().await?,
            Self::Gps => status.gps = radio.get_gps_settings().await?,
            Self::Bluetooth => status.bluetooth = radio.get_bluetooth().await?,
            Self::MemoryCard => status.memory_card = radio.get_memory_card_ready().await?,
        }
        Ok(())
    }
}
