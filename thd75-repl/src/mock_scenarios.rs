//! Mock radio scenarios for integration tests.
//!
//! The `testing` Cargo feature enables this module in any build profile.
//! Each scenario is a scripted
//! sequence of `(request_bytes, response_bytes)` pairs that drive a
//! [`MockTransport`](kenwood_transport::MockTransport) through
//! a known exchange.
//!
//! Used by the `--mock-radio <name>` CLI flag, which is also gated
//! behind the same `testing` feature.
//!
//! ## Coverage
//!
//! CAT, APRS, binary-mode diagnosis and TH-D75 Terminal modem checks use
//! deterministic transport scripts.

use kenwood_transport::MockTransport;

/// Build a named mock scenario.
///
/// Returns `None` if `name` does not match a known scenario. Known
/// names: `"simple"` (minimal CAT identification flow), `"empty"`
/// (empty mock that rejects every write), `"mmdvm"` (failed CAT identification
/// followed by valid MMDVM replies, selecting the binary connection guard), and
/// `"mmdvm_takeover"` (CAT preparation succeeds before the radio switches to
/// persistent MMDVM during startup qualification), `"dstar"` (TH-D75
/// Terminal check), `"dstar_idle"` (mode ACK without a change),
/// `"dstar_foreign"` (foreign modem), `"startup"` (CAT identity
/// followed by idle input), `"monitor"` (one Band B opening, meter and
/// auto-information restoration), `"battery"` (two samples and a failed
/// read), `"diagnose"` (read-only inspection) and
/// `"aprs"` (APRS entry and transmit commands).
#[must_use]
pub fn build(name: &str) -> Option<MockTransport> {
    match name {
        "diagnose" => {
            let mut mock = MockTransport::new();
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"FV\r", b"FV 1.03.AZM\r");
            mock.expect(b"AE\r", b"AE SYN00001,K01\r");
            mock.expect(b"BT\r", b"BT 1\r");
            mock.expect(b"TN\r", b"TN 0,1\r");
            Some(mock)
        }
        "simple" => Some(simple_scenario()),
        "empty" => Some(MockTransport::new()),
        "mmdvm" => Some(mmdvm_scenario()),
        "mmdvm_takeover" => Some(mmdvm_takeover_scenario()),
        "dstar" | "dstar_idle" => {
            let mut mock = dstar_probe(b"\xe0\x12\x00\x01TH-D75 RTM1.00");
            mock.expect(
                b"\xe0\x0a\x02\x00\x01\x00\x00\x80\x80\x00",
                b"\xe0\x04\x70\x02",
            );
            mock.expect(b"\xe0\x04\x03\x01", b"\xe0\x04\x70\x03");
            let status = if name == "dstar_idle" {
                b"\xe0\x0a\x01\x01\x00\x00\x00\x00\x00\x00"
            } else {
                b"\xe0\x0a\x01\x01\x01\x00\x7f\x00\x00\x00"
            };
            mock.expect(b"\xe0\x03\x01", status);
            mock.expect(b"\xe0\x03\x01", status);
            Some(mock)
        }
        "dstar_foreign" => Some(dstar_probe(b"\xe0\x0e\x00\x01MMDVM 2018")),
        "startup" => Some(startup_scenario()),
        "monitor" => {
            let mut mock = startup_scenario();
            mock.expect(b"AI\r", b"AI 0\r");
            mock.expect(b"AI 1\r", b"AI 1\rBY 1,1\r");
            mock.expect(b"SM 1\r", b"SM 1,0003\r");
            mock.expect(b"AI 0\r", b"AI 0\r");
            mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
            Some(mock)
        }
        "battery" => {
            let mut mock = startup_scenario();
            mock.expect(b"BL\r", b"BL 3\r");
            mock.expect(b"BL\r", b"BL 4\r");
            mock.expect(b"BL\r", b"?\r");
            mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
            Some(mock)
        }
        "aprs" => Some(aprs_scenario()),
        _ => None,
    }
}

/// A scripted check probes after a failed CAT read, skipping the packet
/// recovery preamble. Modem startup then requests version and status.
fn dstar_probe(version: &[u8]) -> MockTransport {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"ID\r", b"?\r");
    mock.expect(b"\xe0\x03\x00", version);
    mock.expect(b"\xe0\x03\x00", version);
    // Before SET_MODE the modem still reports Idle.
    mock.expect(b"\xe0\x03\x01", b"\xe0\x0a\x01\x01\x00\x00\x00\x00\x00\x00");
    mock
}

/// CAT startup with model, firmware and serial identity, then idle input.
fn startup_scenario() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.00\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    mock.pend_when_empty();
    mock
}

/// Minimal scenario covering the read-only CAT startup proof plus one
/// model, firmware and serial-information round-trips.
///
/// An exact `ID TH-D75` response takes the CAT-preserving fast path, so startup
/// must not send the packet-mode recovery preamble. The subsequent CAT reads
/// match the `ID\r`, `FV\r` and `AE\r` commands issued by the REPL startup.
fn simple_scenario() -> MockTransport {
    let mut mock = MockTransport::new();

    // The first exact identity is the read-only CAT preparation fast path.
    // Its success proves that no packet-mode recovery write is needed.
    mock.expect(b"ID\r", b"ID TH-D75\r");

    // CAT identification round-trips. The REPL startup calls
    // radio.identify(), get_firmware_version(), then get_serial_information().
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.00\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");

    // Scripted command round-trips (cat_basics.txt), in script order.
    mock.expect(b"BC\r", b"BC 0\r");
    mock.expect(b"IO\r", b"IO 0\r");

    // The final scripted `id` command performs another complete CAT
    // exchange. Keep the idle transport pending afterward, matching a
    // connected serial device with no unsolicited bytes.
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.pend_when_empty();

    mock
}

/// Radio that identifies normally, then accepts a KISS-mode entry so
/// the APRS transmit commands can be driven end-to-end.
///
/// Extends the [`simple_scenario`] startup (`ID`, `FV` and `AE`)
/// with the `TN 2,0\r` KISS-entry echo that
/// [`AprsClient::start`](kenwood_thd75::AprsClient) waits for at the
/// default 1200 bps. After that, [`MockTransport::expect_any_write`]
/// absorbs every KISS frame the transmit commands emit (they are
/// write-only) while a later exact identity exchange proves CAT restoration,
/// so an integration test can exercise `position`,
/// `compressed`, `mice`, `object`, `status`, and `motion` without
/// predicting exact wire bytes; the per-format wire encodings are
/// already pinned by the `kenwood-thd75` and `aprs` unit tests.
fn aprs_scenario() -> MockTransport {
    let mut mock = MockTransport::new();

    // Exact CAT identity takes the read-only startup fast path. The absence of
    // recovery-preamble expectations makes an unnecessary mode write fail.
    mock.expect(b"ID\r", b"ID TH-D75\r");

    // Startup identification, so the REPL enters normal CAT mode.
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.00\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");

    // `aprs start` enters KISS mode on TNC data Band A (wire value 0), which
    // sends `TN 2,0\r` and waits for the echo. Packet speed is configured
    // separately through the KISS Set Hardware command.
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");

    // Every subsequent KISS transmit frame and the KISS-exit frame from
    // `aprs stop` are write-only; absorb them without validation. The exact
    // ID exchange remains queued until restore_cat_after_mode_exit sends it.
    mock.expect_any_write();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    // CAT restoration proves a quiet boundary both before and after the
    // identity exchange. An idle serial link waits; it does not report a
    // read error merely because no byte is immediately available.
    mock.pend_when_empty();

    mock
}

/// Binary connection: both the read-only CAT
/// proof and the exact proof after packet-mode fallback fail because the radio
/// speaks MMDVM binary, not CAT. The subsequent MMDVM `GET_VERSION` probe
/// answers, so `Radio::probe_silent_link` classifies the retained link as
/// [`kenwood_thd75::LinkDiagnosis::MmdvmMode`] and the REPL takes the
/// terminal-mode startup path.
///
/// Used by the integration test that asserts the terminal-ready state
/// intercepts CAT commands with guidance instead of letting each one block for
/// the full command timeout.
fn mmdvm_scenario() -> MockTransport {
    let mut mock = MockTransport::new();

    // Persistent MMDVM cannot answer the read-only CAT fast path.
    mock.expect(b"ID\r", b"?\r");

    // The bounded packet-mode fallback still runs, but cannot disable the
    // persistent mode selected by Menu 650.
    mock.expect(b"\r", b"");
    mock.expect(b"\r", b"");
    mock.expect(&[0x03], b"");
    mock.expect(&[0xC0, 0xFF, 0xC0], b"");
    mock.expect(b"\rTC 1\r", b"");
    mock.expect(b"TN 0,0\r", b"");

    // The required post-fallback CAT proof also fails. The retained Radio
    // owner can then perform the explicit MMDVM diagnosis below.
    mock.expect(b"ID\r", b"?\r");

    // probe_silent_link() sends the MMDVM GET_VERSION frame and an
    // 0xE0-framed reply is positive proof of a DV Gateway mode.
    mock.expect(b"\xE0\x03\x00", b"\xE0\x0E\x00\x01MMDVM 2018");

    // A connected but idle serial link blocks while the strict CAT proof checks
    // for quiet and after the MMDVM response has been consumed. It does not
    // report WouldBlock merely because no unsolicited byte is ready.
    mock.pend_when_empty();

    mock
}

/// Radio that switches from proved CAT to persistent MMDVM during startup.
///
/// This pins the real transition window where CAT preparation succeeds, the
/// following model and firmware qualification begins, and Menu 650 takes over
/// the transport before startup publishes a CAT owner.
fn mmdvm_takeover_scenario() -> MockTransport {
    let mut mock = MockTransport::new();

    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"?\r");
    mock.expect(b"\xE0\x03\x00", b"\xE0\x0E\x00\x01MMDVM 2018");
    mock.pend_when_empty();

    mock
}
