#![doc = include_str!("../README.md")]

#[cfg(test)]
use proptest as _;

pub use constellation::Constellation;
pub use error::{NmeaError, SentenceField, SentenceKind};
pub use fix::{Fix, FixReader};
pub use gga::Gga;
pub use grid::GridLocator;
pub use gsa::{DimensionChoice, FixDimensions, Gsa};
pub use gsv::{Gsv, SatelliteInView};
pub use kind::FixKind;
pub use position::{CoordinateError, Latitude, Longitude, Position};
pub use raw::{MAX_SENTENCE_LENGTH, RawSentence};
pub use reader::{SentenceReader, read_log, read_track};
pub use rmc::{NavigationStatus, Rmc, RmcStatus};
pub use sentence::Sentence;
pub use time::{UtcDate, UtcTime};
pub use waypoint::Waypoint;

mod constellation;
mod error;
mod fields;
mod fix;
mod gga;
mod grid;
mod gsa;
mod gsv;
mod kind;
mod position;
mod raw;
mod reader;
mod rmc;
mod sentence;
mod time;
mod waypoint;
