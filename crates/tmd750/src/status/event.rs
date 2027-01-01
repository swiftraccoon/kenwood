//! What changed between two readings of the status.

use std::fmt;

use super::{Status, gps_text, on_off, ready_or_not};
use crate::pc_output::PcOutput;
use crate::types::{
    Band, BandDisplay, BeaconMethod, CatChannelRecord, CurrentMemorySelector, DvGatewayMode,
    Frequency, GpsSettings, OperatingMode, PowerLevel, SMeterReading, ShiftDirection, SquelchLevel,
    TncState, TuningMode, VolumeLevel, VoxMode,
};

/// Defines the events, from a list with one row for each: its documentation,
/// its name, the type of its value, the method of
/// [`BandStatus`](super::BandStatus) or [`Status`] that has the value, the
/// words for it in a line of text and, for a value that cannot write itself,
/// the function that does.
///
/// Two events are defined here and not in the list: [`StatusEvent::Details`],
/// whose value holds two others that have an event of their own, and
/// [`StatusEvent::Output`], which is no change of a value.
macro_rules! status_events {
    (
        bands { $(
            $(#[$band_doc:meta])+
            $band_event:ident($band_value:ty) = $band_source:ident, $band_words:literal
                $(as $band_text:ident)?;
        )+ }
        radio { $(
            $(#[$doc:meta])+
            $event:ident($value:ty) = $source:ident, $words:literal $(as $text:ident)?;
        )+ }
    ) => {
        /// One thing about the radio that changed, with its value before and after, or
        /// something that it sent by itself.
        ///
        /// What belongs to one of the two bands names it in `band`. The `Display`
        /// of an event is one line of text, such as
        /// `Band A frequency: 145.190000 MHz -> 146.520000 MHz`.
        #[derive(Debug, Clone, PartialEq)]
        #[non_exhaustive]
        pub enum StatusEvent {
            $(
                $(#[$band_doc])+
                $band_event {
                    /// The band.
                    band: Band,
                    /// The value before.
                    from: $band_value,
                    /// The value now.
                    to: $band_value,
                },
            )+
            /// Something else that belongs to the frequency of a band changed: its
            /// step, transmit offset, tones, digital squelch or UR callsign.
            Details {
                /// The band.
                band: Band,
                /// Everything that belonged to the frequency before.
                from: CatChannelRecord,
                /// Everything that belongs to the frequency now.
                to: CatChannelRecord,
            },
            $(
                $(#[$doc])+
                $event {
                    /// The value before.
                    from: $value,
                    /// The value now.
                    to: $value,
                },
            )+
            /// The radio sent GPS data, a received packet, a waypoint or the data of a
            /// D-STAR call.
            ///
            /// The radio does so only when it is set to; [`PcOutput`] says how.
            Output(PcOutput),
        }

        impl StatusEvent {
            /// The band that the event is about, or `None` for the whole radio.
            #[must_use]
            pub const fn band(&self) -> Option<Band> {
                match self {
                    $( Self::$band_event { band, .. } )|+ | Self::Details { band, .. } => {
                        Some(*band)
                    }
                    $( Self::$event { .. } )|+ | Self::Output(_) => None,
                }
            }
        }

        impl fmt::Display for StatusEvent {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    $( Self::$band_event { band, from, to } => write!(
                        formatter,
                        concat!("Band {} ", $band_words, ": {} -> {}"),
                        band,
                        written!(from $(as $band_text)?),
                        written!(to $(as $band_text)?),
                    ), )+
                    Self::Details { band, from, to } => {
                        write!(formatter, "Band {band} {}", different_details(from, to))
                    }
                    $( Self::$event { from, to } => write!(
                        formatter,
                        concat!($words, ": {} -> {}"),
                        written!(from $(as $text)?),
                        written!(to $(as $text)?),
                    ), )+
                    Self::Output(output) => output.fmt(formatter),
                }
            }
        }

        impl Status {
            /// What is different in `later`: first for band A, then for band B and
            /// then for the whole radio.
            ///
            /// [`LiveStatus`](super::LiveStatus) reports these events by itself.
            #[must_use]
            pub fn differences(&self, later: &Self) -> Vec<StatusEvent> {
                let mut events = Vec::new();
                for band in [Band::A, Band::B] {
                    let (before, now) = (self.band(band), later.band(band));
                    $(
                        let (from, to) = (before.$band_source(), now.$band_source());
                        if from != to {
                            events.push(StatusEvent::$band_event { band, from, to });
                        }
                    )+
                    let (from, to) = (before.details(), now.details());
                    if details_differ(from, to) {
                        events.push(StatusEvent::Details {
                            band,
                            from: from.clone(),
                            to: to.clone(),
                        });
                    }
                }
                $(
                    let (from, to) = (self.$source(), later.$source());
                    if from != to {
                        events.push(StatusEvent::$event { from, to });
                    }
                )+
                events
            }
        }
    };
}

/// A value of an event as it stands in a line of text.
macro_rules! written {
    ($value:ident) => {
        $value
    };
    ($value:ident as $text:ident) => {
        $text(*$value)
    };
}

status_events! {
    bands {
        /// A band receives another frequency.
        Frequency(Frequency) = frequency, "frequency";
        /// A band changed between FM, DV, AM, narrow FM and DR.
        Mode(OperatingMode) = mode, "mode";
        /// A band changed between its VFO, a memory channel, a CALL channel and the
        /// D-STAR repeater list.
        Tuning(TuningMode) = tuning, "tuning";
        /// A band is on another memory channel, or came to or left the memory
        /// channels.
        Channel(Option<CurrentMemorySelector>) = channel, "channel" as name_or_none;
        /// The squelch of a band opened (`true`) or closed (`false`): the band
        /// began or ceased to hear something.
        Busy(bool) = busy, "squelch" as open_or_closed;
        /// The strength of what a band receives changed.
        Signal(SMeterReading) = signal, "signal";
        /// A band was set to another transmit power.
        Power(PowerLevel) = power, "power";
        /// A band was set to another squelch level.
        Squelch(SquelchLevel) = squelch, "squelch level";
        /// A band was set to another volume.
        Volume(VolumeLevel) = volume, "volume";
        /// The attenuator of a band was turned on (`true`) or off (`false`).
        Attenuator(bool) = attenuator, "attenuator" as on_off;
    }
    radio {
        /// The controls of the panel act on the other band.
        ControlBand(Band) = control_band, "Control band";
        /// The radio names the other band as the one of the PTT. It also does so
        /// after a packet on that band, as [`Status::ptt_band`] says.
        PttBand(Band) = ptt_band, "PTT band";
        /// The display changed between both bands and one.
        Display(BandDisplay) = display, "Display";
        /// The TNC changed between off, APRS and KISS, or to another data band.
        Tnc(TncState) = tnc, "TNC";
        /// The APRS beacon was set to go out on another occasion.
        Beacon(BeaconMethod) = beacon, "Beacon";
        /// VOX was turned on or off.
        Vox(VoxMode) = vox, "VOX";
        /// DV Gateway Mode was turned on or off (Menu 650).
        Gateway(DvGatewayMode) = gateway, "DV Gateway";
        /// The GPS receiver or its output was turned on or off.
        Gps(GpsSettings) = gps, "GPS" as gps_text;
        /// Bluetooth was turned on (`true`) or off (`false`).
        Bluetooth(bool) = bluetooth, "Bluetooth" as on_off;
        /// The microSD card became ready (`true`), or cannot be used any more
        /// (`false`).
        MemoryCard(bool) = memory_card_ready, "microSD card" as ready_or_not;
    }
}

fn name_or_none(channel: Option<CurrentMemorySelector>) -> String {
    channel.map_or_else(|| "none".to_owned(), |channel| channel.to_string())
}

const fn open_or_closed(open: bool) -> &'static str {
    if open { "open" } else { "closed" }
}

/// The name of a shift, because its sign is hard to read beside an arrow.
const fn shift_name(shift: ShiftDirection) -> &'static str {
    match shift {
        ShiftDirection::Simplex => "simplex",
        ShiftDirection::Plus => "plus",
        ShiftDirection::Minus => "minus",
        ShiftDirection::Minus7Point6MHz => "minus 7.6 MHz",
    }
}

/// Whether two records differ in more than the frequency and the mode.
fn details_differ(from: &CatChannelRecord, to: &CatChannelRecord) -> bool {
    let mut otherwise_equal = to.clone();
    otherwise_equal.receive_frequency = from.receive_frequency;
    otherwise_equal.mode = from.mode;
    *from != otherwise_equal
}

/// Each part in which two records differ, with its value in both.
fn different_details(from: &CatChannelRecord, to: &CatChannelRecord) -> String {
    let parts = details(from).into_iter().zip(details(to));
    let different: Vec<String> = parts
        .filter(|(from, to)| from != to)
        .map(|((words, from), (_, to))| format!("{words}: {from} -> {to}"))
        .collect();
    different.join(", ")
}

/// Every part of a record but the frequency and the mode, as text.
fn details(record: &CatChannelRecord) -> [(&'static str, String); 13] {
    let ur_call = match record.ur_call.as_str() {
        "" => "none",
        callsign => callsign,
    };
    [
        ("step", record.receive_step.to_string()),
        ("transmit step", record.transmit_step.to_string()),
        ("shift", shift_name(record.shift()).to_owned()),
        ("transmit", record.transmit().to_string()),
        ("reverse", on_off(record.reverse()).to_owned()),
        ("tone signaling", record.tone_mode.to_string()),
        ("tone", record.tone_code.to_string()),
        ("CTCSS", record.ctcss_code.to_string()),
        ("DCS", record.dcs_code.to_string()),
        ("cross tone", record.cross_tone.to_string()),
        ("UR call", ur_call.to_owned()),
        ("digital squelch", record.digital_squelch.to_string()),
        ("digital code", record.digital_code.to_string()),
    ]
}
