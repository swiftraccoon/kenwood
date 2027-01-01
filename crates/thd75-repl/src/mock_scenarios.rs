//! Scripted radios for the tests of the program.
//!
//! `--mock-radio NAME` takes one in place of a port. The option and this module
//! exist only with the Cargo feature `testing`. A scenario lists what the
//! program has to send, in this order, and the answers. Anything else fails.

use kenwood_thd75::protocol::programming::{
    ACK, ENTER_PROGRAMMING, ENTER_RESPONSE, EXIT, PAGE_SIZE,
};
use kenwood_transport::MockTransport;

/// The scenarios that [`build`] knows.
pub(crate) const NAMES: [&str; 25] = [
    "aprs",
    "aprs_by_radio",
    "battery",
    "callsigns",
    "channels",
    "diagnose",
    "dstar",
    "dstar_foreign",
    "dstar_idle",
    "dstar_other_version",
    "dstar_silent",
    "empty",
    "fm",
    "gateway_silent",
    "mmdvm",
    "mmdvm_takeover",
    "monitor",
    "other_model",
    "refusal",
    "session",
    "silent",
    "simple",
    "startup",
    "status",
    "tnc",
];

/// The radio of a scenario.
#[must_use]
pub(crate) fn build(name: &str) -> Option<MockTransport> {
    Some(match name {
        "aprs" => aprs(("TN", "TN 0,0"), &[("TN", "TN 0,0")]),
        // It did APRS by itself on band B before.
        "aprs_by_radio" => aprs(
            ("TN", "TN 1,1"),
            &[("TN", "TN 0,0"), ("TN 0,1", "TN 0,1"), ("TN 1,1", "TN 1,1")],
        ),
        // Two readings, then a refusal.
        "battery" => connected(&[
            ("BL", "BL 3"),
            ("BL", "BL 4"),
            ("BL", "?"),
            ("FQ 0", "FQ 0,0145000000"),
        ]),
        // Band A gives no channel record and band B has a destination.
        "callsigns" => connected(&[
            ("DC 1", "DC 1,N0CALL  ,D75A"),
            ("DC 3", "DC 3,        ,    "),
            ("DC 1,W1AW    ,ID75", "DC 1,W1AW    ,ID75"),
            ("DC 2,W1AW    ,    ", "DC 2,W1AW    ,    "),
            ("DC 6,        ,    ", "DC 6,        ,    "),
            ("DS", "DS 1"),
            ("DS 2", "DS 2"),
            ("FO 0", "N"),
            (
                "FO 1",
                "FO 1,0446000000,0005000000,0,0,1,0,0,0,0,0,0,0,0,08,08,000,0,REF030CL,0,00",
            ),
        ]),
        "channels" => channels(),
        "diagnose" => script(&[
            ("ID", "ID TH-D75"),
            ("FV", "FV 1.03.AZM"),
            ("AE", "AE SYN00001,K01"),
            ("BT", "BT 1"),
            ("TN", "TN 0,1"),
        ]),
        "dstar" => dstar(b"\xe0\x0a\x01\x01\x01\x00\x7f\x00\x00\x00"),
        // The modem takes the mode but does not change to it.
        "dstar_idle" => dstar(b"\xe0\x0a\x01\x01\x00\x00\x00\x00\x00\x00"),
        // The modem of another device. It is asked for its version only once.
        "dstar_foreign" => {
            let mut mock = script(&[("ID", "?")]);
            mock.pend_when_empty();
            mock.expect(b"\xe0\x03\x00", b"\xe0\x0e\x00\x01MMDVM 2018");
            mock
        }
        // A TH-D75 with another version of the modem than `dstar start` knows.
        "dstar_other_version" => dstar_probe(b"\xe0\x12\x00\x01TH-D75 RTM2.00"),
        "dstar_silent" => then_silent(dstar_probe(b"\xe0\x12\x00\x01TH-D75 RTM1.00")),
        "empty" => MockTransport::new(),
        "fm" => fm(),
        // A modem over Bluetooth whose USB connection falls silent.
        "gateway_silent" => then_silent(script(&[
            ("ID", "ID TH-D75"),
            ("FV", "FV 1.03"),
            ("AE", "AE SYN00001,K01"),
            ("GW", "GW 1"),
        ])),
        "mmdvm" => modem(),
        // The radio turns into a modem while the session starts.
        "mmdvm_takeover" => {
            let mut mock = script(&[("ID", "ID TH-D75"), ("ID", "ID TH-D75"), ("FV", "?")]);
            mock.expect(b"\xE0\x03\x00", b"\xE0\x12\x00\x01TH-D75 RTM1.00");
            mock.pend_when_empty();
            mock
        }
        // Band B opens once while the program listens.
        "monitor" => connected(&[
            ("AI", "AI 0"),
            ("AI 1", "AI 1\rBY 1,1"),
            ("SM 1", "SM 1,0003"),
            ("AI 0", "AI 0"),
            ("FQ 0", "FQ 0,0145000000"),
        ]),
        // It takes no other question.
        "other_model" => {
            let mut mock = script(&[("ID", "ID TM-D750")]);
            mock.pend_when_empty();
            mock
        }
        // It gives no frequency of band B at the moment.
        "refusal" => connected(&[("FQ 1", "N"), ("BC", "BC 0")]),
        "session" => session(),
        // It answers the start and the commands of `monitor`.
        "silent" => then_silent(session_with(
            "FV 1.03.AZM",
            &[("AI", "AI 0"), ("AI 1", "AI 1"), ("AI 0", "AI 0")],
        )),
        "simple" => connected(&[("BC", "BC 0"), ("IO", "IO 0"), ("ID", "ID TH-D75")]),
        "startup" => connected(&[]),
        "status" => status(),
        "tnc" => tnc(),
        _ => return None,
    })
}

/// A radio that answers these commands, each ended by a carriage return.
fn script(answers: &[(&str, &str)]) -> MockTransport {
    let mut mock = MockTransport::new();
    expect_commands(&mut mock, answers);
    mock
}

/// Adds these commands and their answers to the script of a radio.
fn expect_commands(mock: &mut MockTransport, answers: &[(&str, &str)]) {
    for (command, answer) in answers {
        mock.expect(
            format!("{command}\r").into_bytes(),
            format!("{answer}\r").into_bytes(),
        );
    }
}

/// A radio that takes commands: it answers the start of a session, then
/// `answers`, and then it waits.
fn connected(answers: &[(&str, &str)]) -> MockTransport {
    session_with("FV 1.03", answers)
}

/// [`connected`] with another firmware.
fn session_with(firmware: &str, answers: &[(&str, &str)]) -> MockTransport {
    let start = [
        ("ID", "ID TH-D75"),
        ("ID", "ID TH-D75"),
        ("FV", firmware),
        ("AE", "AE SYN00001,K01"),
    ];
    let mut mock = script(&[&start, answers].concat());
    mock.pend_when_empty();
    mock
}

/// This radio, but it takes everything else, too, and does not answer to it.
const fn then_silent(mut mock: MockTransport) -> MockTransport {
    mock.expect_any_write();
    mock.pend_when_empty();
    mock
}

/// A radio whose FM broadcast receiver is turned on. The setting (Menu 700) is
/// a byte of a page of its memory.
fn fm() -> MockTransport {
    const READ: &[u8] = b"R\x00\x10\x00\x00";
    const PAGE: &[u8] = b"W\x00\x10\x00\x00";
    const SETTING: usize = 0x40;

    let page = |on: u8| {
        let mut page = PAGE.to_vec();
        page.extend((0..PAGE_SIZE).map(|byte| if byte == SETTING { on } else { 0 }));
        page
    };
    let identity = [
        ("ID", "ID TH-D75"),
        ("FV", "FV 1.03"),
        ("AE", "AE SYN00001,K01"),
    ];
    let mut mock = connected(&identity);
    mock.expect(ENTER_PROGRAMMING, ENTER_RESPONSE);
    mock.expect(READ, page(0));
    mock.expect(&[ACK], &[ACK]);
    mock.expect(page(1), &[ACK]);
    mock.expect(READ, page(1));
    mock.expect(&[ACK], &[ACK]);
    mock.expect(&[EXIT], &[ACK]);
    mock.expect_reopen(Ok(()));
    expect_commands(&mut mock, &[("ID", "ID TH-D75"), ("AE", "AE SYN00001,K01")]);
    mock
}

/// The session that the README shows.
fn session() -> MockTransport {
    connected(&[
        ("BC", "BC 1"),
        ("VM 1", "VM 1,0"),
        ("FQ 1", "FQ 1,0446000000"),
        ("SF 1", "SF 1,8"),
        ("UP", "UP"),
        ("FQ 1", "FQ 1,0446025000"),
        ("UP", "UP"),
        ("FQ 1", "FQ 1,0446050000"),
        ("UP", "UP"),
        ("FQ 1", "FQ 1,0446075000"),
        ("UP", "UP"),
        ("FQ 1", "FQ 1,0446100000"),
        ("MD 1,0", "MD 1,0"),
        ("AI", "AI 0"),
        ("AI 1", "AI 1\rBY 1,1"),
        ("SM 1", "SM 1,0003"),
        ("AI 0", "AI 0"),
    ])
}

/// The radio whose status the README shows.
fn status() -> MockTransport {
    connected(&[
        ("ID", "ID TH-D75"),
        ("FV", "FV 1.03"),
        ("BL", "BL 3"),
        ("RT", "RT 260704183000"),
        ("DL", "DL 0"),
        ("BT", "BT 0"),
        ("VX", "VX 0"),
        ("FQ 0", "FQ 0,0146520000"),
        ("MD 0", "MD 0,0"),
        ("PC 0", "PC 0,0"),
        ("SQ 0", "SQ 0,2"),
        ("RA 0", "RA 0,0"),
        ("SM 0", "SM 0,0000"),
        ("FQ 1", "FQ 1,0446000000"),
        ("MD 1", "MD 1,1"),
        ("PC 1", "PC 1,2"),
        ("SQ 1", "SQ 1,2"),
        ("RA 1", "RA 1,0"),
        ("SM 1", "SM 1,0005"),
    ])
}

/// A radio that has the channels 5 and 999, and whose band B goes to channel 5.
fn channels() -> MockTransport {
    let five = "ME 005,0446000000,0005000000,5,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0";
    let last = "ME 999,0145500000,0000600000,5,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0";
    connected(&[
        ("ME 005", five),
        ("ME 998", "N"),
        ("ME 999", last),
        ("ME 005", five),
        ("VM 1", "VM 1,0"),
        ("VM 1,1", "VM 1,1"),
        ("MR 1,005", "MR 1,005"),
    ])
}

/// A radio that enters APRS mode, takes every packet and comes back.
///
/// `before` is what its TNC does at first. The program turns KISS mode on, off
/// and on again, sets 1200 bits per second, and turns it off at the end. Then
/// follow the commands `after`.
fn aprs(before: (&str, &str), after: &[(&str, &str)]) -> MockTransport {
    let mut mock = connected(&[before, ("TN 2,0", "TN 2,0")]);
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(b"\xC0\x06\x00\xC0", b"");
    // The packets.
    mock.expect_any_write();
    mock.expect(b"\xC0\xFF\xC0", b"");
    expect_commands(&mut mock, after);
    mock
}

/// A radio whose TNC is changed. Its KISS mode is for the other interface at
/// first, and then for this one.
fn tnc() -> MockTransport {
    let mut mock = connected(&[
        ("TN", "TN 0,0"),
        ("TN 1,1", "TN 1,1"),
        ("TN", "TN 1,1"),
        ("TN", "TN 1,1"),
        ("TN 2,1", "TN 2,1"),
    ]);
    mock.expect(b"\xC0\xFF\xC0", b"");
    // The first question ends the line that those bytes began.
    let other_interface = [
        ("TN", "?"),
        ("TN", "TN 2,1"),
        ("TN 0,0", "TN 0,0"),
        ("TN", "TN 0,0"),
        ("TN 2,0", "TN 2,0"),
    ];
    expect_commands(&mut mock, &other_interface);
    mock.expect(b"\xC0\xFF\xC0", b"");
    let this_interface = [("TN", "TN 0,0"), ("TN 0,0", "TN 0,0")];
    expect_commands(&mut mock, &this_interface);
    mock
}

/// A radio that takes no commands but answers as a modem.
///
/// The program first ends KISS mode, which does not help here.
fn modem() -> MockTransport {
    let mut mock = script(&[("ID", "?")]);
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"ID\r", b"?\r");
    mock.expect(b"\xE0\x03\x00", b"\xE0\x12\x00\x01TH-D75 RTM1.00");
    mock.pend_when_empty();
    mock
}

/// The modem that `dstar start` expects, with its status after the start.
fn dstar(status: &[u8]) -> MockTransport {
    let mut mock = dstar_probe(b"\xe0\x12\x00\x01TH-D75 RTM1.00");
    mock.expect(
        b"\xe0\x0a\x02\x00\x01\x00\x00\x80\x80\x00",
        b"\xe0\x04\x70\x02",
    );
    mock.expect(b"\xe0\x04\x03\x01", b"\xe0\x04\x70\x03");
    mock.expect(b"\xe0\x03\x01", status);
    mock.expect(b"\xe0\x03\x01", status);
    mock
}

/// A modem that is asked for its version twice and for its status, which is
/// idle. For `dstar start` nothing is sent that ends a mode.
fn dstar_probe(version: &[u8]) -> MockTransport {
    let mut mock = script(&[("ID", "?")]);
    mock.pend_when_empty();
    mock.expect(b"\xe0\x03\x00", version);
    mock.expect(b"\xe0\x03\x00", version);
    mock.expect(b"\xe0\x03\x01", b"\xe0\x0a\x01\x01\x00\x00\x00\x00\x00\x00");
    mock
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_a_scenario() {
        for name in NAMES {
            assert!(build(name).is_some(), "{name} is listed but not known");
        }
        assert!(build("nosuch").is_none(), "an unknown name has no scenario");
    }
}
