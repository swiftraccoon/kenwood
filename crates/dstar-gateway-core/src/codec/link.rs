//! Link requests of `DExtra` and `DCS`, and the answers to them.
//!
//! | Bytes | Request | Answer |
//! |-------|---------|--------|
//! | 0..7 | callsign of the station | the same |
//! | 7 | space | space |
//! | 8 | module of the station | the same |
//! | 9 | module of the reflector, or a space to unlink | the same |
//! | 10.. | zero, or 11 in some requests of `DExtra` | `ACK` or `NAK`, zero |
//!
//! `ircDDBGateway/Common/ConnectData.cpp:278-316` (`DExtra`) and `:323-393`
//! (`DCS`).

use crate::bytes::joined;
use crate::types::{Callsign, Module, RepeaterIdentity, RoutingCallsign};

use super::reader::Reader;
use super::{DecodeError, Packet};

const ACK: [u8; 3] = *b"ACK";
const NAK: [u8; 3] = *b"NAK";

/// What stands in place of a reflector module when there is none.
const NO_MODULE: u8 = b' ';

/// Position of the module of the station, and of the reflector behind it.
const STATION_MODULE: usize = 8;
const REFLECTOR_MODULE: usize = 9;

/// The whole request of `DExtra`, and the start of the one of `DCS`.
pub(super) const fn request(
    station: RepeaterIdentity,
    reflector_module: Option<Module>,
) -> [u8; 11] {
    let reflector_module = match reflector_module {
        Some(module) => module.as_byte(),
        None => NO_MODULE,
    };
    joined(&[
        station.callsign.as_bytes(),
        &[b' ', station.module.as_byte(), reflector_module],
    ])
}

const fn reply(station: RepeaterIdentity, module: Option<Module>, word: [u8; 3]) -> [u8; 14] {
    let [names @ .., _] = request(station, module);
    joined(&[&names, &word])
}

/// A `DExtra` or `DCS` reflector accepts the link request of a station.
///
/// `ircDDBGateway/Common/ConnectData.cpp:302-308` and `:374-380`.
#[must_use]
pub const fn encode_link_ack(station: RepeaterIdentity, reflector_module: Module) -> [u8; 14] {
    reply(station, Some(reflector_module), ACK)
}

/// A `DExtra` or `DCS` reflector refuses the link request of a station.
///
/// Without a module, it confirms to a `DCS` station that its link has ended.
///
/// `ircDDBGateway/Common/ConnectData.cpp:310-316` and `:382-388`;
/// `xlxd/src/cdcsprotocol.cpp`, `EncodeConnectNackPacket`.
#[must_use]
pub const fn encode_link_nak(
    station: RepeaterIdentity,
    reflector_module: Option<Module>,
) -> [u8; 14] {
    reply(station, reflector_module, NAK)
}

/// Reads the nine bytes that name the station.
fn take_station(fields: &mut Reader<'_>) -> Result<RepeaterIdentity, DecodeError> {
    let callsign = Callsign::from_wire_bytes(fields.take()?);
    let [module] = fields.take()?;
    let module = module_at(STATION_MODULE, module)?;
    let callsign = RoutingCallsign::try_from(callsign)
        .map_err(|_error| DecodeError::InvalidCallsign { callsign })?;
    Ok(RepeaterIdentity { callsign, module })
}

/// Reads the byte with the module of the reflector.
fn take_reflector_module(fields: &mut Reader<'_>) -> Result<Option<Module>, DecodeError> {
    match fields.take()? {
        [NO_MODULE] => Ok(None),
        [letter] => module_at(REFLECTOR_MODULE, letter).map(Some),
    }
}

fn module_at(offset: usize, byte: u8) -> Result<Module, DecodeError> {
    Module::try_from(byte).map_err(|_error| DecodeError::InvalidModule { offset, byte })
}

const NO_REFLECTOR_MODULE: DecodeError = DecodeError::InvalidModule {
    offset: REFLECTOR_MODULE,
    byte: NO_MODULE,
};

/// Reads a link request.
pub(super) fn decode_link(
    mut fields: Reader<'_>,
    wants_unlinked: bool,
) -> Result<Packet, DecodeError> {
    Ok(Packet::Link {
        station: take_station(&mut fields)?,
        reflector_module: take_reflector_module(&mut fields)?.ok_or(NO_REFLECTOR_MODULE)?,
        wants_unlinked,
    })
}

/// Reads the end of a link.
///
/// `xlxd` writes a zero in place of the module when it ends a `DCS` link
/// (`xlxd/src/cdcsprotocol.cpp:524-533`).
pub(super) fn decode_unlink(mut fields: Reader<'_>) -> Result<Packet, DecodeError> {
    let station = Some(take_station(&mut fields)?);
    match fields.take()? {
        [NO_MODULE | 0] => Ok(Packet::Unlink { station }),
        [byte] => Err(DecodeError::InvalidModule {
            offset: REFLECTOR_MODULE,
            byte,
        }),
    }
}

/// Reads the answer to a request.
pub(super) fn decode_reply(mut fields: Reader<'_>) -> Result<Packet, DecodeError> {
    let station = take_station(&mut fields)?;
    let reflector_module = take_reflector_module(&mut fields)?;
    match fields.take()? {
        ACK => Ok(Packet::LinkAck {
            station,
            reflector_module: reflector_module.ok_or(NO_REFLECTOR_MODULE)?,
        }),
        NAK => Ok(Packet::LinkNak {
            station,
            reflector_module,
        }),
        word => Err(DecodeError::UnknownLinkReply { word }),
    }
}
