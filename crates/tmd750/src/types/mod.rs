//! The values of the radio: frequencies, modes, levels, callsigns, channels.
//!
//! A value that the radio cannot have is refused when it is made:
//!
//! ```
//! use kenwood_tmd750::types::{Frequency, SquelchLevel};
//!
//! let frequency = Frequency::from_mhz_str("146.520")?;
//! assert_eq!(frequency.to_string(), "146.520000 MHz");
//! assert!(SquelchLevel::new(32).is_err());
//! # Ok::<(), kenwood_tmd750::error::ValidationError>(())
//! ```
//!
//! Some types have a variant `Unnamed`. It holds what the radio reports and
//! this crate has no name for.
//!
//! The levels and switches here are those of commands. For every setting of the
//! radio's menu, with its number, see [`settings`](crate::settings).
//!
//! What these types say about the radio holds for firmware 1.02 and 1.03.

pub use address::{
    Address, IMAGE_LENGTH, IMAGE_LENGTH_U32, PAGE_SIZE, PAGE_SIZE_U32, Page, Region,
};
pub use channel::{CHANNEL_FIELD_COUNT, CatChannelRecord, CatMemoryChannelRecord};
pub use coordinate::{
    Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere, Place,
};
pub use dstar_callsign::DstarCallsign;
pub(crate) use dstar_callsign::RESERVED_MODULES;
pub(crate) use frequency::megahertz_text_hz;
pub use frequency::{Frequency, OffsetFrequency, StepSize, TransmitSetting, WIRE_DIGITS};
pub use identity::{FirmwareIdentity, Market, RadioModel, RadioType};
pub use mode::{
    Band, DvGatewayMode, OperatingMode, SelectableMode, UnnamedDvGatewayMode, UnnamedOperatingMode,
};
pub use profile::{PROFILE_STRIDE, Profile, UnknownProfile};
pub use settings::{
    AmHighCut, AprsCallsign, BacklightControl, BandDisplay, BeaconMethod, ClockComponents,
    DstarCallsignEntry, DstarCallsignText, DstarSlot, GpsSettings, MyPositionSelection,
    NmeaSentence, NmeaSentenceIter, NmeaSentences, PacketDataRate, PowerLevel, RealTimeClock,
    ResetKind, SMeterReading, SelectableTncMode, SelectableVoxMode, SerialInformation,
    SquelchLevel, TncMode, TncState, UnnamedTncMode, UnnamedVoxMode, VolumeLevel, VoxDelay,
    VoxGain, VoxMode,
};
pub use signaling::{
    CrossTone, CrossToneField, DcsCode, DigitalCode, DigitalSquelch, ToneCode, ToneMode, UrCallsign,
};
pub(crate) use stored::EMPTY_CHANNEL_RECORD;
pub use stored::{
    BandCode, CHANNEL_NAME_SIZE, CHANNEL_RECORD_SIZE, ChannelModeBits, ChannelName,
    ChannelRepeater, FLAG_RECORD_SIZE, PHYSICAL_CHANNEL_COUNT, PhysicalChannel, RepeaterRoute,
    StoredCallsign, StoredChannel, StoredChannelEntry, StoredChannelFlag, StoredMode, StoredTone,
};
pub(crate) use tune::Duplex;
pub use tune::{ChannelTone, ChannelTransmit, Tuning};
pub use tuning::{
    BandControl, ChannelSelector, CurrentMemorySelector, MemoryChannelAddress, ProgramScanIndex,
    RegularChannel, ShiftDirection, StepCount, StepDirection, Stepped, TuningMode, UnnamedChannel,
    WeatherChannel,
};

mod address;
mod channel;
mod coordinate;
mod dstar_callsign;
mod frequency;
mod identity;
mod mode;
mod profile;
mod settings;
mod signaling;
mod stored;
mod tune;
mod tuning;
