//! GSV: the satellites in view.

use crate::constellation::Constellation;
use crate::error::{NmeaError, SentenceField, SentenceKind};
use crate::fields::{Fields, hexadecimal_digit, integer, signed};
use crate::raw::RawSentence;

/// The fields in front of the first satellite.
const HEAD: usize = 3;

/// The fields of one satellite.
const SATELLITE: usize = 4;

/// A GSV sentence: up to four of the satellites that the receiver has in view.
///
/// More satellites need a group of sentences. A receiver sends a group for each
/// satellite system, and some send one for each signal of a system.
///
/// ```
/// use nmea_codec::{Constellation, Sentence};
///
/// let Sentence::Gsv(gsv) = Sentence::parse("$GPGSV,1,1,01,05,45,180,32*44")? else {
///     return Err("another sentence".into());
/// };
/// assert_eq!(gsv.constellation(), Some(Constellation::Gps));
/// for satellite in gsv.satellites() {
///     assert_eq!(satellite.number(), 5);
///     assert_eq!(satellite.elevation_degrees(), Some(45));
///     assert_eq!(satellite.azimuth_degrees(), Some(180));
///     assert_eq!(satellite.snr_db(), Some(32));
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Gsv {
    raw: RawSentence,
    sentence_count: u8,
    sentence_number: u8,
    satellites_in_view: Option<u8>,
    satellites: Vec<SatelliteInView>,
    signal_id: Option<u8>,
}

impl Gsv {
    pub(crate) fn decode(raw: RawSentence) -> Result<Self, NmeaError> {
        let fields = Fields::new(SentenceKind::Gsv, raw.fields(), HEAD)?;
        // One field more than whole satellites is the signal ID.
        let has_signal = (fields.count() - HEAD) % SATELLITE == 1;
        let end = fields.count() - usize::from(has_signal);
        let mut satellites = Vec::new();
        for index in (HEAD..end).step_by(SATELLITE) {
            satellites.extend(SatelliteInView::decode(&fields, index)?);
        }
        let signal_id = if has_signal {
            fields.optional(end, SentenceField::SignalId, hexadecimal_digit)?
        } else {
            None
        };
        Ok(Self {
            sentence_count: fields.required(0, SentenceField::SentenceCount, integer)?,
            sentence_number: fields.required(1, SentenceField::SentenceNumber, integer)?,
            satellites_in_view: fields.optional(2, SentenceField::Satellites, integer)?,
            satellites,
            signal_id,
            raw,
        })
    }

    /// The sentence as it came.
    #[must_use]
    pub const fn raw(&self) -> &RawSentence {
        &self.raw
    }

    /// How many sentences the group has.
    #[must_use]
    pub const fn sentence_count(&self) -> u8 {
        self.sentence_count
    }

    /// Which sentence of the group this is, counted from 1.
    #[must_use]
    pub const fn sentence_number(&self) -> u8 {
        self.sentence_number
    }

    /// How many satellites the whole group has.
    #[must_use]
    pub const fn satellites_in_view(&self) -> Option<u8> {
        self.satellites_in_view
    }

    /// The satellites in this sentence.
    #[must_use]
    pub const fn satellites(&self) -> &[SatelliteInView] {
        self.satellites.as_slice()
    }

    /// The system that the satellites belong to, by the talker of the sentence.
    #[must_use]
    pub fn constellation(&self) -> Option<Constellation> {
        self.raw.talker().and_then(Constellation::from_talker)
    }

    /// Which signal of the satellites the group is about, 0 to 15, by the
    /// [table of NMEA 0183](https://gpsd.gitlab.io/gpsd/NMEA.html#_nmea_4_11_system_id_and_signal_id),
    /// which has it from version 4.1.
    #[must_use]
    pub const fn signal_id(&self) -> Option<u8> {
        self.signal_id
    }
}

/// A satellite that a receiver has in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SatelliteInView {
    number: u16,
    elevation_degrees: Option<i8>,
    azimuth_degrees: Option<u16>,
    snr_db: Option<u8>,
}

impl SatelliteInView {
    /// Read the satellite in the four fields from `index` on. There is none when
    /// all of them are empty.
    fn decode(fields: &Fields<'_>, index: usize) -> Result<Option<Self>, NmeaError> {
        if (index..index + SATELLITE).all(|index| fields.text(index).is_empty()) {
            return Ok(None);
        }
        Ok(Some(Self {
            number: fields.required(index, SentenceField::SatelliteNumber, integer)?,
            elevation_degrees: fields.optional(index + 1, SentenceField::Elevation, |text| {
                signed(text).filter(|degrees| (-90..=90).contains(degrees))
            })?,
            azimuth_degrees: fields.optional(index + 2, SentenceField::Azimuth, |text| {
                integer(text).filter(|degrees| *degrees < 360)
            })?,
            snr_db: fields.optional(index + 3, SentenceField::Snr, |text| {
                integer(text).filter(|decibels| *decibels < 100)
            })?,
        }))
    }

    /// Its number: 1 to 32 for GPS and 33 to 64 for SBAS. Receivers count the
    /// satellites of the other systems in different ways.
    #[must_use]
    #[doc(alias = "PRN")]
    pub const fn number(self) -> u16 {
        self.number
    }

    /// How high it stands above the horizon, −90 to 90.
    #[must_use]
    pub const fn elevation_degrees(self) -> Option<i8> {
        self.elevation_degrees
    }

    /// Its direction, clockwise from true north, less than 360.
    #[must_use]
    pub const fn azimuth_degrees(self) -> Option<u16> {
        self.azimuth_degrees
    }

    /// How strong its signal is, 0 to 99, or `None` when the receiver does not
    /// track it.
    #[must_use]
    pub const fn snr_db(self) -> Option<u8> {
        self.snr_db
    }
}
