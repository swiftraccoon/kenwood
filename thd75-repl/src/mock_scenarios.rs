//! Scripted radios for the tests of the program.
//!
//! `--mock-radio NAME` takes one in place of a port. The option and this module
//! exist only with the Cargo feature `testing`. A scenario lists what the
//! program has to send, in this order, and the answers. Anything else fails.

use kenwood_transport::MockTransport;

/// The scenarios that [`build`] knows.
pub(crate) const NAMES: [&str; 17] = [
    "aprs",
    "battery",
    "callsigns",
    "diagnose",
    "dstar",
    "dstar_foreign",
    "dstar_idle",
    "dstar_other_version",
    "empty",
    "mmdvm",
    "mmdvm_takeover",
    "monitor",
    "session",
    "simple",
    "startup",
    "status",
    "tnc",
];

/// The radio of a scenario.
#[must_use]
pub(crate) fn build(name: &str) -> Option<MockTransport> {
    Some(match name {
        "aprs" => aprs(),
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
        "empty" => MockTransport::new(),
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
        // The session that the README shows.
        "session" => connected(&[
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
        ]),
        "simple" => connected(&[("BC", "BC 0"), ("IO", "IO 0"), ("ID", "ID TH-D75")]),
        "startup" => connected(&[]),
        // The radio that the README shows.
        "status" => connected(&[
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
        ]),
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
    let start = [
        ("ID", "ID TH-D75"),
        ("ID", "ID TH-D75"),
        ("FV", "FV 1.03"),
        ("AE", "AE SYN00001,K01"),
    ];
    let mut mock = script(&[&start, answers].concat());
    mock.pend_when_empty();
    mock
}

/// A radio that enters APRS mode, takes every packet and comes back.
///
/// The program turns KISS mode on, off and on again, sets 1200 bits per second,
/// and turns it off at the end.
fn aprs() -> MockTransport {
    let mut mock = connected(&[("TN", "TN 0,0"), ("TN 2,0", "TN 2,0")]);
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(b"\xC0\x06\x00\xC0", b"");
    // The packets.
    mock.expect_any_write();
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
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
