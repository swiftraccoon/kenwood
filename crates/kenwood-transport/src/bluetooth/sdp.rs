//! The question for the channel of a serial port, and the answer to it, in the
//! Service Discovery Protocol. Nothing here uses Bluetooth.
//!
//! The numbers are those of the Bluetooth Core Specification, volume 3, part B.

use super::RfcommChannel;

/// The bytes before the parameters: the kind of the packet, the number of the
/// question, and the length of the parameters.
const HEADER: usize = 5;

/// `SDP_ServiceSearchAttributeRequest`.
const REQUEST: u8 = 0x06;
/// `SDP_ServiceSearchAttributeResponse`.
const RESPONSE: u8 = 0x07;

/// What to look for, for how many bytes of it, and what to tell about it: the
/// protocols (attribute 4) of the services with the UUID 0x1101, Serial Port.
const QUESTION: [u8; 12] = [
    0x35, 3, 0x19, 0x11, 0x01, 0xFF, 0xFF, 0x35, 3, 0x09, 0x00, 0x04,
];

/// The attribute with the protocols of a service.
const PROTOCOLS: [u8; 2] = [0x00, 0x04];

/// The kinds of a data element.
const UNSIGNED: u8 = 1;
const UUID: u8 = 3;
const SEQUENCE: u8 = 6;

/// The UUID of the protocol RFCOMM in its three lengths.
const RFCOMM: [&[u8]; 3] = [
    &[0, 3],
    &[0, 0, 0, 3],
    &[
        0, 0, 0, 3, 0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB,
    ],
];

/// One packet of an answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Part {
    /// The next bytes of the list of services.
    pub(super) list: Vec<u8>,
    /// What the next question has to contain to get the next part. Empty after the
    /// last one.
    pub(super) continuation: Vec<u8>,
}

/// The question with this number. `continuation` is from the part before, and
/// empty in the first question.
pub(super) fn question(number: u16, continuation: &[u8]) -> Vec<u8> {
    // A device never sends more than 16 bytes, which `part` checks.
    let length = u8::try_from(continuation.len()).unwrap_or_default();
    let parameters = [&QUESTION, [length].as_slice(), continuation].concat();
    let size = u16::try_from(parameters.len()).unwrap_or_default();
    let mut packet = vec![REQUEST];
    packet.extend(number.to_be_bytes());
    packet.extend(size.to_be_bytes());
    packet.extend(parameters);
    packet
}

/// The part of the answer to the question `number` that is in `packet`. `None`
/// when it is something else.
pub(super) fn part(packet: &[u8], number: u16) -> Option<Part> {
    let ([kind, number_high, number_low, size_high, size_low], parameters) =
        packet.split_first_chunk::<HEADER>()?;
    let is_answer = *kind == RESPONSE && u16::from_be_bytes([*number_high, *number_low]) == number;
    let size = usize::from(u16::from_be_bytes([*size_high, *size_low]));
    if !is_answer || size != parameters.len() {
        return None;
    }
    let (count, rest) = parameters.split_first_chunk::<2>()?;
    let (list, rest) = rest.split_at_checked(usize::from(u16::from_be_bytes(*count)))?;
    let (length, continuation) = rest.split_first()?;
    let is_whole = *length <= 16 && usize::from(*length) == continuation.len();
    is_whole.then(|| Part {
        list: list.to_vec(),
        continuation: continuation.to_vec(),
    })
}

/// The RFCOMM channel of each service in `list`, a whole answer. `None` when
/// the list cannot be read or a channel is not one.
pub(super) fn channels(list: &[u8]) -> Option<Vec<RfcommChannel>> {
    let [(SEQUENCE, services)] = elements(list)?[..] else {
        return None;
    };
    let mut channels = Vec::new();
    for (_, service) in elements(services)? {
        let attributes = elements(service)?;
        for attribute in attributes.as_chunks::<2>().0 {
            if let [(UNSIGNED, id), (SEQUENCE, protocols)] = *attribute
                && id == PROTOCOLS
            {
                channels.extend(channels_of(protocols)?);
            }
        }
    }
    Some(channels)
}

/// The RFCOMM channels in the list of protocols of one service. A service that
/// does not use RFCOMM has none.
fn channels_of(protocols: &[u8]) -> Option<Vec<RfcommChannel>> {
    let mut channels = Vec::new();
    for (_, protocol) in elements(protocols)? {
        if let [(UUID, uuid), (UNSIGNED, [channel]), ..] = elements(protocol)?[..]
            && RFCOMM.contains(&uuid)
        {
            channels.push(RfcommChannel::new(*channel).ok()?);
        }
    }
    Some(channels)
}

/// The data elements in `bytes`, each with its kind and its content. `None`
/// when they do not end with `bytes`.
fn elements(mut bytes: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut found = Vec::new();
    while let Some((descriptor, rest)) = bytes.split_first() {
        let kind = descriptor >> 3;
        let (length, rest) = match descriptor & 7 {
            0 if kind == 0 => (0, rest),
            power @ 0..=4 => (1 << power, rest),
            5 => {
                let (length, rest) = rest.split_first()?;
                (usize::from(*length), rest)
            }
            6 => {
                let (length, rest) = rest.split_first_chunk()?;
                (usize::from(u16::from_be_bytes(*length)), rest)
            }
            _ => {
                let (length, rest) = rest.split_first_chunk()?;
                (usize::try_from(u32::from_be_bytes(*length)).ok()?, rest)
            }
        };
        let (content, rest) = rest.split_at_checked(length)?;
        found.push((kind, content));
        bytes = rest;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A service with the serial port on channel 27, with short lengths.
    const SERIAL_PORT: [u8; 19] = [
        0x35, 17, 0x09, 0, 4, // its protocols
        0x35, 12, 0x35, 3, 0x19, 1, 0, // L2CAP
        0x35, 5, 0x19, 0, 3, 0x08, 27, // RFCOMM
    ];

    /// `content` as a sequence, with a length of two bytes.
    fn sequence(content: &[u8]) -> Result<Vec<u8>, std::num::TryFromIntError> {
        let length = u16::try_from(content.len())?.to_be_bytes();
        Ok([&[0x36], length.as_slice(), content].concat())
    }

    #[test]
    fn the_question_asks_for_the_protocols_of_serial_ports() {
        let question_bytes = question(0x0102, &[]);
        assert_eq!(
            question_bytes,
            [
                6, 1, 2, 0, 13, 0x35, 3, 0x19, 0x11, 1, 0xFF, 0xFF, 0x35, 3, 9, 0, 4, 0
            ]
        );
        let next = question(2, &[0xAB, 0xCD]);
        assert!(next.ends_with(&[4, 2, 0xAB, 0xCD]), "{next:x?}");
        assert_eq!(next.get(3..5), Some([0, 15].as_slice()), "{next:x?}");
    }

    #[test]
    fn an_answer_can_come_in_parts() {
        let first = [7, 0, 1, 0, 8, 0, 3, 0x35, 19, 0x35, 2, 0xAB, 0xCD];
        let expected = Part {
            list: vec![0x35, 19, 0x35],
            continuation: vec![0xAB, 0xCD],
        };
        assert_eq!(part(&first, 1), Some(expected));
        let last = [7, 0, 2, 0, 4, 0, 1, 17, 0];
        let expected = Part {
            list: vec![17],
            continuation: Vec::new(),
        };
        assert_eq!(part(&last, 2), Some(expected));

        assert_eq!(part(&first, 2), None, "the answer to another question");
        assert_eq!(part(&[1, 0, 1, 0, 2, 0, 3], 1), None, "an error");
        for length in 0..last.len() {
            let cut = last.get(..length).unwrap_or_default();
            assert_eq!(part(cut, 2), None, "{length} bytes");
        }
        assert_eq!(
            part(&[7, 0, 2, 0, 4, 0, 2, 17, 0], 2),
            None,
            "a wrong count"
        );
    }

    #[test]
    fn the_channel_of_each_serial_port_is_found() -> TestResult {
        let on_27 = vec![RfcommChannel::new(27)?];
        let short = [&[0x35, 19], SERIAL_PORT.as_slice()].concat();
        assert_eq!(channels(&short), Some(on_27.clone()));
        assert_eq!(channels(&sequence(&SERIAL_PORT)?), Some(on_27.clone()));

        // The UUID of RFCOMM with all of its 16 bytes.
        let rfcomm = [&[0x1C], RFCOMM[2], &[0x08, 3]].concat();
        let protocols = sequence(&sequence(&rfcomm)?)?;
        let long = sequence(&[&[0x09, 0, 4], protocols.as_slice()].concat())?;
        let two = sequence(&[SERIAL_PORT.as_slice(), &long].concat())?;
        let both = [on_27, vec![RfcommChannel::new(3)?]].concat();
        assert_eq!(channels(&two), Some(both));

        assert_eq!(channels(&[0x35, 0]), Some(Vec::new()), "no service");
        let name_only = [0x35, 9, 0x35, 7, 0x09, 1, 0, 0x25, 2, b'S', b'P'];
        assert_eq!(channels(&name_only), Some(Vec::new()), "no protocols");
        Ok(())
    }

    #[test]
    fn a_damaged_list_is_no_answer() -> TestResult {
        let list = sequence(&SERIAL_PORT)?;
        for length in 0..list.len() {
            let cut = list.get(..length).unwrap_or_default();
            assert_eq!(channels(cut), None, "{length} bytes");
        }
        let mut channel_0 = list;
        if let Some(channel) = channel_0.last_mut() {
            *channel = 0;
        }
        assert_eq!(channels(&channel_0), None, "channel 0");
        Ok(())
    }
}
