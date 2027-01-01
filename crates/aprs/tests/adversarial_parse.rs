// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Anyone can send any bytes: reading them ends with a result or an error, and
//! never with a panic.

use aprs::frequency::FrequencyInfo;
use aprs::{AprsData, AprsPosition};
use proptest::prelude::{ProptestConfig, any, prop_assert, prop_assert_eq, proptest};

use ax25_codec as _;
use checked_newtype as _;
use nmea_codec as _;
use thiserror as _;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The destination is a part of a Mic-E report, so it is arbitrary too.
    #[test]
    fn parse_aprs_data_full_never_panics(
        info in proptest::collection::vec(any::<u8>(), 0..512),
        dest in "\\PC{0,9}",
    ) {
        let parsed = AprsData::from_bytes_with_destination(&info, &dest);
        prop_assert!(parsed.is_ok() || parsed.is_err());
    }

    #[test]
    fn parse_aprs_data_never_panics(
        info in proptest::collection::vec(any::<u8>(), 0..512),
    ) {
        let parsed = AprsData::from_bytes(&info);
        prop_assert!(parsed.is_ok() || parsed.is_err());
    }

    /// Random bytes seldom begin like a report. These always do.
    #[test]
    fn payloads_that_begin_like_a_report_never_panic(
        type_id in proptest::sample::select(vec![
            b'!', b'=', b'/', b'@', b':', b';', b')', b'>', b'T', b'_', b'*', b'$', b'<',
            b'?', b'%', b'}', b'{', b',', b'[', b'`', b'\'', 0x1C, 0x1D,
        ]),
        rest in proptest::collection::vec(any::<u8>(), 0..256),
        dest in "\\PC{0,9}",
    ) {
        let mut info = vec![type_id];
        info.extend_from_slice(&rest);
        let parsed = AprsData::from_bytes_with_destination(&info, &dest);
        prop_assert!(parsed.is_ok() || parsed.is_err());
        // Random bytes announce no frequency.
        let announced = parsed.ok().and_then(|data| data.frequency());
        prop_assert_eq!(announced, None);
    }

    /// Texts that begin like the announcement of a frequency.
    #[test]
    fn announcements_of_any_fields_never_panic(
        frequency in "[0-9A-O][0-9]{2}\\.[0-9]{2}[0-9 ]MHz",
        fields in "([ /]?[+\\-A-Za-z0-9][0-9A-Za-z]{0,7}){0,6}\\PC{0,16}",
    ) {
        let text = format!("{frequency}{fields}");
        let packets = [
            format!(">{text}"),
            format!("!4903.50N/07201.75Wr{text}"),
            format!(";{frequency:9.9}*111111z4903.50N/07201.75Wr{fields}"),
        ];
        for packet in packets {
            let parsed = AprsData::from_bytes(packet.as_bytes());
            let Some(info) = parsed.ok().and_then(|data| data.frequency()) else {
                continue;
            };
            let written = info.to_string();
            prop_assert_eq!(FrequencyInfo::from_text(&written), Some(info), "{}", written);
        }
    }

    /// Texts that look like a position, with numbers out of range.
    #[test]
    fn position_shaped_payloads_never_panic(
        body in "[0-9]{0,4}\\.?[0-9]{0,4}[NSns][/\\\\][0-9]{0,5}\\.?[0-9]{0,4}[EWew].{0,32}",
    ) {
        let mut info = vec![b'!'];
        info.extend_from_slice(body.as_bytes());
        let parsed = AprsData::from_bytes(&info);
        prop_assert!(parsed.is_ok() || parsed.is_err());
    }
}

/// A sender leaves out digits from the right (APRS 1.0.1 p.24). A space in
/// another place is no digit.
#[test]
fn spaces_are_read_only_where_ambiguity_puts_them() {
    for ambiguous in [
        "!4903.5 N/07201.7 W>",
        "!4903.  N/07201.  W>",
        "!490 .  N/0720 .  W>",
        "!49  .  N/072  .  W>",
    ] {
        let position = AprsPosition::from_bytes(ambiguous.as_bytes());
        assert!(position.is_ok(), "{ambiguous}: {position:?}");
    }
    for invalid in [
        "!49 3.50N/07201.75W>",
        "!4 03.50N/07201.75W>",
        "!4903. 0N/07201.75W>",
        "!4903.50N/07201.75W",
    ] {
        let position = AprsPosition::from_bytes(invalid.as_bytes());
        assert!(position.is_err(), "{invalid}: {position:?}");
    }
}
