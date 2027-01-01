// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The end of the recorder, with reflectors on the loopback interface.

use std::io;
use std::net::{SocketAddr, UdpSocket};

use cli_console::testing::{Program, wait_for};
use dstar_gateway_core::codec::{StreamEncoder, encode_link_ack};
use dstar_gateway_core::{
    DstarHeader, FrameSequence, Module, ProtocolKind, RelayRouting, RepeaterIdentity, StreamId,
    Suffix, VoiceFrame,
};

use crate::TestResult;
use crate::program::{SIGNALS, if_ready, stargazer};

/// A `DExtra` reflector with one module. It does not confirm the end of a link,
/// so the recorder waits two seconds for that.
struct Reflector {
    socket: UdpSocket,
    module: Module,
}

impl Reflector {
    fn new(module: Module) -> io::Result<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, module })
    }

    /// The table of the settings that records the module.
    fn settings(&self, name: &str) -> io::Result<String> {
        let port = self.socket.local_addr()?.port();
        let module = self.module.as_char();
        Ok(format!(
            r#"
[[record]]
reflector = "{name}"
protocol = "dextra"
host = "127.0.0.1"
port = {port}
modules = ["{module}"]
"#
        ))
    }

    /// Wait for the packet that asks for a link to `module`, or with a blank for
    /// the end of the link. Returns the address of the recorder.
    fn wait_for_request(&self, module: u8) -> io::Result<SocketAddr> {
        wait_for("a request of the recorder", || {
            let mut packet = [0; 256];
            let received = if_ready(self.socket.recv_from(&mut packet))?;
            Ok(received.and_then(|(length, recorder)| {
                (length == 11 && packet[9] == module).then_some(recorder)
            }))
        })
    }

    /// Wait for a link and accept it.
    fn accept(&self) -> TestResult<SocketAddr> {
        let recorder = self.wait_for_request(self.module.as_byte())?;
        let station = RepeaterIdentity {
            callsign: "N0CALL".parse()?,
            module: Module::D,
        };
        let answer = encode_link_ack(station, self.module);
        let _sent = self.socket.send_to(&answer, recorder)?;
        Ok(recorder)
    }

    /// Send the beginning of a transmission of `W1AW`.
    fn begin_transmission(&self, recorder: SocketAddr) -> TestResult {
        let routing = RelayRouting {
            operator: "N0CALL".parse()?,
            local_module: Module::B,
            reflector: "XRF002".parse()?,
            reflector_module: self.module,
        };
        let stream = StreamEncoder {
            protocol: ProtocolKind::DExtra,
            stream_id: StreamId::new(0x1234).ok_or("zero")?,
            header: DstarHeader::for_relay(routing, "W1AW".parse()?, Suffix::EMPTY),
        };
        let mut packets = Vec::from_iter(stream.encode_header());
        packets.push(stream.encode_frame(FrameSequence::ZERO, &VoiceFrame::silence()));
        for packet in packets {
            let _sent = self.socket.send_to(&packet, recorder)?;
        }
        Ok(())
    }
}

#[test]
fn a_signal_ends_the_recorder_during_a_command() -> TestResult {
    for signal in SIGNALS {
        let directory = tempfile::tempdir()?;
        let directory = directory.path();
        let quiet = Reflector::new(Module::A)?;
        let busy = Reflector::new(Module::B)?;
        let limits = "callsign = \"N0CALL\"\nmax_capture_seconds = 60\nmax_concurrent_captures = 1";
        std::fs::write(
            directory.join("stargazer.toml"),
            [
                limits,
                &quiet.settings("XRF001")?,
                &busy.settings("XRF002")?,
            ]
            .concat(),
        )?;
        let mut recorder = Program::start(
            &mut stargazer(directory, &["--verbose"]),
            directory.join("recorder.log"),
        )?;
        let _recorder = quiet.accept()?;
        busy.begin_transmission(busy.accept()?)?;
        let _line = recorder.wait_for_line("a transmission begins")?;

        let mut command = Program::start(
            &mut stargazer(directory, &["ctl", "disable", "XRF001-A"]),
            directory.join("command.log"),
        )?;
        // From now on the command waits for the end of the link.
        let _recorder = quiet.wait_for_request(b' ')?;
        recorder.send(signal)?;

        let ended = recorder.wait_for_end()?;
        let log = recorder.log()?;
        assert_eq!(ended.code(), Some(0), "{signal}: {ended}, {log}");
        let ended = command.wait_for_end()?;
        assert_eq!(ended.code(), Some(1), "{signal}: no answer came: {ended}");

        let recordings = directory.join("recordings");
        assert_eq!(
            std::fs::read_to_string(recordings.join(".disabled-targets"))?,
            "XRF001-A\n",
            "{signal}: what the command had done"
        );
        let mut days = std::fs::read_dir(recordings.join("XRF002-B"))?;
        let day = days.next().ok_or("the open transmission is not saved")??;
        let mut metadata = None;
        for file in std::fs::read_dir(day.path())? {
            let path = file?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                metadata = Some(std::fs::read(path)?);
            }
        }
        let metadata = metadata.ok_or("the recording is not complete")?;
        let metadata: serde_json::Value = serde_json::from_slice(&metadata)?;
        assert_eq!(
            metadata.pointer("/end_reason"),
            Some(&"shutdown".into()),
            "{signal}: the transmission that was open"
        );
    }
    Ok(())
}
