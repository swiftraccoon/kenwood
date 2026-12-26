#![doc = include_str!("../README.md")]

pub use codec::{
    BooleanDecoding, CodecError, CodecSpec, DecodeOptions, DecodedFieldValue, Endian, FieldCodec,
    FieldValue, StringEncoding, TextPolicy, ValueDomain, ValueKind,
};
pub use domain::{ChoiceError, validate_choices};
pub use patch::{ByteClaims, MaskedByte, PatchError};
pub use setting::{MenuOption, StorageTransform};
pub use signaling::{CTCSS_DECIHERTZ, DCS_CODES, ctcss_decihertz, dcs_code};

mod codec;
mod domain;
mod patch;
mod setting;
mod signaling;
