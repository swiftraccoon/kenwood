//! What the destination field of a header asks a gateway for.

use super::{Callsign, Module, ReflectorCallsign};

/// What a station asks for with the destination field (URCALL) of its header.
///
/// | Field | Meaning |
/// |---|---|
/// | `CQCQCQ`, or another text that begins with `CQCQ` | [`Self::Cq`] |
/// | `REF001AL` | [`Self::Link`]: module A of reflector `REF001` |
/// | seven spaces and `L` | [`Self::LinkStartup`] |
/// | `U` in the last place, usually after seven spaces | [`Self::Unlink`] |
/// | seven spaces and `E` | [`Self::Echo`] |
/// | seven spaces and `I` | [`Self::Info`] |
/// | everything else | [`Self::Callsign`] |
///
/// Reference: `ircDDBGateway/Common/RepeaterHandler.cpp` (`processRepeater`,
/// `reflectorCommandHandler`).
///
/// ```
/// use dstar_gateway_core::{Callsign, Module, UrCallAction};
///
/// let field = Callsign::from_wire_bytes(*b"REF030CL");
/// let UrCallAction::Link { reflector, module } = UrCallAction::from(field) else {
///     return Err("a link request was expected".into());
/// };
/// assert_eq!(reflector.to_string(), "REF030");
/// assert_eq!(module, Module::C);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UrCallAction {
    /// Call everybody.
    Cq,
    /// Link a reflector.
    Link {
        /// The name of the reflector, which has at most six characters.
        reflector: ReflectorCallsign,
        /// The module of the reflector.
        module: Module,
    },
    /// Link the reflector that the gateway links by itself when it starts.
    LinkStartup,
    /// End the link to a reflector.
    Unlink,
    /// Send this transmission back.
    Echo,
    /// Say what the gateway is linked to.
    Info,
    /// Call the station or repeater in this field.
    ///
    /// A field that is no text, or only resembles one of the others, is here
    /// too, with all its bytes.
    Callsign(Callsign),
}

impl From<Callsign> for UrCallAction {
    fn from(field: Callsign) -> Self {
        match field.as_bytes() {
            [b'C', b'Q', b'C', b'Q', ..] => Self::Cq,
            b"       E" => Self::Echo,
            b"       I" => Self::Info,
            b"       L" => Self::LinkStartup,
            [name @ .., module, b'L'] => link(*name, *module).unwrap_or(Self::Callsign(field)),
            [.., b'U'] => Self::Unlink,
            _ => Self::Callsign(field),
        }
    }
}

/// The request to link `module` of the reflector with a certain name, or `None`
/// when one of them is none.
fn link(name: [u8; 6], module: u8) -> Option<UrCallAction> {
    let name = str::from_utf8(&name).ok()?.trim_end_matches(' ');
    if !name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    Some(UrCallAction::Link {
        reflector: name.parse().ok()?,
        module: module.try_into().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn action(field: [u8; 8]) -> UrCallAction {
        UrCallAction::from(Callsign::from_wire_bytes(field))
    }

    #[test]
    fn a_link_request_has_a_name_a_module_and_the_letter_l() -> TestResult {
        for (field, reflector, module) in [
            (*b"REF001AL", "REF001", Module::A),
            (*b"XRF012CL", "XRF012", Module::C),
            (*b"DCS003BL", "DCS003", Module::B),
            (*b"XLX9ZZZL", "XLX9ZZ", Module::Z),
            (*b"REF01 LL", "REF01", Module::L),
        ] {
            assert_eq!(
                action(field),
                UrCallAction::Link {
                    reflector: reflector.parse()?,
                    module,
                },
                "{:?}",
                Callsign::from_wire_bytes(field)
            );
        }
        Ok(())
    }

    #[test]
    fn a_general_call_and_a_single_letter_have_their_own_meaning() {
        for (field, expected) in [
            (*b"CQCQCQ  ", UrCallAction::Cq),
            (*b"CQCQCQ X", UrCallAction::Cq),
            (*b"       L", UrCallAction::LinkStartup),
            (*b"       U", UrCallAction::Unlink),
            (*b"REF001AU", UrCallAction::Unlink),
            (*b"       E", UrCallAction::Echo),
            (*b"       I", UrCallAction::Info),
        ] {
            assert_eq!(
                action(field),
                expected,
                "{:?}",
                Callsign::from_wire_bytes(field)
            );
        }
    }

    #[test]
    fn every_other_field_is_a_callsign_with_all_its_bytes() {
        for field in [
            *b"W1AW    ",
            *b"W1AW   B",
            // The name of a reflector as a header has it, not a request.
            *b"REF001 A",
            // The name of a station, not of a reflector.
            *b"W1AW  AL",
            *b"REF001 L",
            *b"REF001aL",
            *b"REF001AX",
            *b"REF 01AL",
            *b" REF01AL",
            *b"       X",
            *b"CQ      ",
            [b'R', b'E', b'F', 0xFF, b'0', b'1', b'A', b'L'],
            [b'R', b'E', b'F', 0, b'0', b'1', b'A', b'L'],
        ] {
            let callsign = Callsign::from_wire_bytes(field);
            assert_eq!(
                action(field),
                UrCallAction::Callsign(callsign),
                "{callsign:?}"
            );
        }
    }
}
