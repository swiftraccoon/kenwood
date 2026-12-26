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
//! # Ok::<(), kenwood_tmd750::ValidationError>(())
//! ```
//!
//! Some types have a variant `Unnamed`. It holds what the radio reports and
//! this crate has no name for.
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
pub use stored::{
    BandCode, CHANNEL_NAME_SIZE, CHANNEL_RECORD_SIZE, ChannelModeBits, ChannelName,
    ChannelRepeater, FLAG_RECORD_SIZE, PHYSICAL_CHANNEL_COUNT, PhysicalChannel, RepeaterRoute,
    StoredCallsign, StoredChannel, StoredChannelEntry, StoredChannelFlag, StoredMode, StoredTone,
};
pub use tune::{ChannelTone, ChannelTransmit, Tuning};
pub use tuning::{
    BandControl, ChannelSelector, CurrentMemorySelector, MemoryChannelAddress, ProgramScanIndex,
    RegularChannel, ShiftDirection, StepCount, StepDirection, Stepped, TuningMode, UnnamedChannel,
    WeatherChannel,
};

pub mod address;
pub mod channel;
pub mod coordinate;
mod dstar_callsign;
pub mod frequency;
pub mod identity;
pub mod mode;
pub mod profile;
pub mod settings;
pub mod signaling;
pub mod stored;
pub mod tune;
pub mod tuning;
