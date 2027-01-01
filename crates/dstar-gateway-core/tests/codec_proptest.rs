//! Properties of the codec: what it writes it reads back, and no datagram makes
//! it panic.

use checked_newtype as _;
use thiserror as _;
use tracing as _;
use trybuild as _;

use dstar_gateway_core::codec::dplus::AuthResponseError;
use dstar_gateway_core::codec::{
    DecodeError, Link2Result, Packet, Poll, StreamEncoder, VoicePacket, dcs, dextra, dplus,
    encode_link_ack, encode_link_nak,
};
use dstar_gateway_core::{
    Callsign, DcsReflector, DstarHeader, ENCODED_LEN, FrameSequence, HeaderFlags, Module, NullSink,
    ProtocolKind, RepeaterIdentity, RoutingCallsign, StreamId, VoiceFrame,
};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

fn any_protocol() -> impl Strategy<Value = ProtocolKind> {
    prop::sample::select(ProtocolKind::ALL.to_vec())
}

fn any_module() -> impl Strategy<Value = Module> {
    "[A-Z]".prop_filter_map("a letter", |letter| letter.parse().ok())
}

prop_compose! {
    /// Any station that a link request can name.
    fn any_station()(
        callsign in "[ -~]{0,6}[!-~]".prop_filter_map("a callsign", |text| {
            text.parse::<RoutingCallsign>().ok()
        }),
        module in any_module(),
    ) -> RepeaterIdentity {
        RepeaterIdentity { callsign, module }
    }
}

fn any_reflector() -> impl Strategy<Value = DcsReflector> {
    "DCS[0-9]{0,4}".prop_filter_map("a DCS reflector", |name| name.parse().ok())
}

fn any_sequence() -> impl Strategy<Value = FrameSequence> {
    (0..=20_u8).prop_filter_map("a number of a frame", FrameSequence::new)
}

prop_compose! {
    /// Any stream with zeros in place of the flags, as `DPlus` and `DExtra`
    /// send them.
    fn any_stream()(
        protocol in any_protocol(),
        stream_id in any::<u16>().prop_map(StreamId::from_seed),
        header in any::<[[u8; 8]; 5]>(),
    ) -> StreamEncoder {
        let mut bytes = [0; ENCODED_LEN];
        for (place, byte) in bytes.iter_mut().zip(header.as_flattened()) {
            *place = *byte;
        }
        let header = DstarHeader::decode(&bytes).with_flags(HeaderFlags::NONE);
        StreamEncoder { protocol, stream_id, header }
    }
}

fn decode(protocol: ProtocolKind, datagram: &[u8]) -> Result<Packet, TestCaseError> {
    let mut diagnostics = Vec::new();
    let packet = Packet::decode(protocol, datagram, &mut diagnostics)
        .map_err(|error| TestCaseError::fail(error.to_string()))?;
    prop_assert_eq!(diagnostics, [], "nothing is unusual in a written packet");
    Ok(packet)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn a_link_request_and_its_answers_name_the_same_station(
        station in any_station(),
        reflector_module in any_module(),
        reflector in any_reflector(),
    ) {
        let unlink = Packet::Unlink { station: Some(station) };
        let dcs_link =
            dcs::encode_link(station, reflector_module, reflector, dcs::GatewayType::Dongle);
        for (protocol, request, end) in [
            (
                ProtocolKind::DExtra,
                dextra::encode_link(station, reflector_module).to_vec(),
                dextra::encode_unlink(station).to_vec(),
            ),
            (
                ProtocolKind::Dcs,
                dcs_link.to_vec(),
                dcs::encode_unlink(station, reflector).to_vec(),
            ),
        ] {
            let wants_unlinked = protocol == ProtocolKind::DExtra;
            prop_assert_eq!(
                decode(protocol, &request)?,
                Packet::Link { station, reflector_module, wants_unlinked },
                "request of {}", protocol
            );
            prop_assert_eq!(decode(protocol, &end)?, unlink, "end in {}", protocol);
            prop_assert_eq!(
                decode(protocol, &encode_link_ack(station, reflector_module))?,
                Packet::LinkAck { station, reflector_module },
                "acceptance of {}", protocol
            );
            for reflector_module in [Some(reflector_module), None] {
                prop_assert_eq!(
                    decode(protocol, &encode_link_nak(station, reflector_module))?,
                    Packet::LinkNak { station, reflector_module },
                    "refusal of {}", protocol
                );
            }
        }
    }

    #[test]
    fn the_second_dplus_request_names_the_station(station in any_station(), reply in any::<[u8; 4]>()) {
        prop_assert_eq!(
            decode(ProtocolKind::DPlus, &dplus::encode_link2(station.callsign))?,
            Packet::Link2 { callsign: station.callsign.into() },
            "second request"
        );
        prop_assume!(reply != *b"OKRW" && reply != *b"BUSY");
        let result = Link2Result::Unknown { reply };
        prop_assert_eq!(
            decode(ProtocolKind::DPlus, &dplus::encode_link2_reply(result))?,
            Packet::Link2Reply { result },
            "answer with an unknown word"
        );
    }

    #[test]
    fn a_poll_is_returned_as_it_came(protocol in any_protocol(), names in any::<[[u8; 8]; 2]>()) {
        let [callsign, reflector] = names.map(Callsign::from_wire_bytes);
        let poll = match protocol {
            ProtocolKind::DPlus => Poll::DPlus,
            ProtocolKind::DExtra => Poll::DExtra { callsign },
            ProtocolKind::Dcs => Poll::Dcs { callsign, reflector },
        };
        prop_assert_eq!(decode(protocol, &poll.encode())?, Packet::Poll(poll), "poll");
    }

    #[test]
    fn a_stream_is_heard_as_it_was_sent(
        stream in any_stream(),
        sequence in any_sequence(),
        ambe in any::<[u8; 9]>(),
        slow_data in any::<[u8; 3]>(),
    ) {
        let StreamEncoder { protocol, stream_id, header } = stream;
        let in_every_packet = protocol == ProtocolKind::Dcs;
        match stream.encode_header() {
            Some(packet) => prop_assert_eq!(
                decode(protocol, &packet)?,
                Packet::Voice(VoicePacket::Header { stream_id, header }),
                "header"
            ),
            None => prop_assert!(in_every_packet, "only DCS has no header packet"),
        }
        prop_assert_eq!(
            decode(protocol, &stream.encode_end(sequence))?,
            Packet::Voice(VoicePacket::End { stream_id, seq: sequence.get() | 0x40 }),
            "end"
        );
        // This slow data marks the end of a DCS stream.
        prop_assume!(!in_every_packet || slow_data != [0x55; 3]);
        let frame = VoiceFrame { ambe, slow_data };
        prop_assert_eq!(
            decode(protocol, &stream.encode_frame(sequence, &frame))?,
            Packet::Voice(VoicePacket::Frame {
                stream_id,
                header: in_every_packet.then_some(header),
                seq: sequence.get(),
                frame,
            }),
            "frame"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(5000))]

    #[test]
    fn no_datagram_makes_a_decoder_panic(
        datagram in prop_oneof![
            prop::collection::vec(any::<u8>(), 0..600),
            // A length that some protocol knows.
            prop::sample::select(vec![3, 5, 8, 9, 11, 12, 14, 17, 19, 22, 27, 28, 29, 32, 56, 58, 100, 519])
                .prop_flat_map(|length| prop::collection::vec(any::<u8>(), length)),
        ],
    ) {
        for protocol in ProtocolKind::ALL {
            if let Err(DecodeError::UnknownPacket { length }) =
                Packet::decode(protocol, &datagram, &mut NullSink)
            {
                prop_assert_eq!(length, datagram.len(), "length in the error of {}", protocol);
            }
        }
    }

    #[test]
    fn no_answer_of_the_login_server_makes_its_reader_panic(
        answer in prop::collection::vec(any::<u8>(), 0..2048),
    ) {
        if let Err(AuthResponseError::Truncated { offset, need, have }) =
            dplus::parse_auth_response(&answer, &mut NullSink)
        {
            prop_assert_eq!(offset + have, answer.len(), "the last chunk reaches to the end");
            prop_assert!(need > have, "{} of {} bytes are there", have, need);
        }
    }
}
