// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The end of the recorder, with a server on the loopback interface.

use std::net::{SocketAddr, UdpSocket};
use std::process::Command;
use std::time::Duration;

use cli_console::Signal;
use cli_console::testing::Program;
use dmr_rewind_core::{
    DmrAudioSubtype, DmrId, FullLinkControl, Packet, PacketFlags, PacketType, Payload,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A server that lets everybody in and sends the beginning of a call.
struct Server {
    socket: UdpSocket,
    sequence: u32,
}

impl Server {
    fn new() -> TestResult<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.set_read_timeout(Some(Duration::from_secs(20)))?;
        Ok(Self {
            socket,
            sequence: 0,
        })
    }

    /// Settings that record talkgroup 91 of this server. A call lasts until its
    /// terminator.
    fn settings(&self) -> TestResult<String> {
        let port = self.socket.local_addr()?.port();
        Ok(format!(
            r#"
max_capture_records_per_call = 100
call_hang_secs = 60
server_timeout_secs = 60

[[master]]
name = "example"
host = "127.0.0.1"
port = {port}
bind = "127.0.0.1:0"
dmr_id = 3101234
password_env = "PULSAR_TEST_PASSWORD"
talkgroups = [91]
"#
        ))
    }

    /// Wait for a packet of this type, and return the address of its sender.
    fn wait_for(&self, packet_type: PacketType) -> TestResult<SocketAddr> {
        let mut datagram = [0; 512];
        loop {
            let (length, recorder) = self.socket.recv_from(&mut datagram)?;
            let packet = Packet::from_bytes(datagram.get(..length).ok_or("too long")?)?;
            if packet.header().packet_type == packet_type {
                return Ok(recorder);
            }
        }
    }

    fn send(&mut self, to: SocketAddr, packet_type: PacketType, payload: Payload) -> TestResult {
        self.sequence += 1;
        let packet = Packet::new(
            packet_type,
            PacketFlags::NONE,
            self.sequence.into(),
            payload,
        )?;
        let _length = self.socket.send_to(&packet.to_bytes(), to)?;
        Ok(())
    }

    /// Accept the login and the subscription.
    fn accept(&mut self) -> TestResult<SocketAddr> {
        let recorder = self.wait_for(PacketType::KeepAlive)?;
        let challenge = Payload::Challenge(vec![1, 2, 3, 4]);
        self.send(recorder, PacketType::Challenge, challenge)?;
        let recorder = self.wait_for(PacketType::Authentication)?;
        self.send(recorder, PacketType::KeepAlive, Payload::KeepAlive(None))?;
        let recorder = self.wait_for(PacketType::Subscription)?;
        let confirmation = Payload::Subscription(None);
        self.send(recorder, PacketType::Subscription, confirmation)?;
        Ok(recorder)
    }

    fn begin_call(&mut self, recorder: SocketAddr) -> TestResult {
        let header = FullLinkControl {
            flco: 0.into(),
            feature_id: 0.into(),
            service_options: 0.into(),
            destination_id: DmrId::new(91)?,
            source_id: DmrId::new(3_101_234)?,
            tail: [0; 3],
        };
        let header = Payload::DmrVoiceHeader(header);
        self.send(recorder, PacketType::DmrVoiceHeader, header)?;
        let voice = PacketType::DmrAudio(DmrAudioSubtype::new(0)?);
        self.send(recorder, voice, Payload::DmrAudio([0xA5; 27]))?;
        // The recorder logs this one, after it has taken the voice.
        let report = Payload::Report(b"on air".to_vec());
        self.send(recorder, PacketType::Report, report)
    }
}

#[test]
fn a_signal_saves_the_call_that_is_open() -> TestResult {
    for signal in [Signal::Interrupt, Signal::Terminate] {
        let directory = tempfile::tempdir()?;
        let mut server = Server::new()?;
        std::fs::write(directory.path().join("pulsar.toml"), server.settings()?)?;
        let mut pulsar = Program::start(
            Command::new(env!("CARGO_BIN_EXE_pulsar"))
                .current_dir(directory.path())
                .env_remove("RUST_LOG")
                .env("PULSAR_TEST_PASSWORD", "invented"),
            directory.path().join("pulsar.log"),
        )?;
        let recorder = server.accept()?;
        server.begin_call(recorder)?;
        let _line = pulsar.wait_for_line("on air")?;
        pulsar.send(signal)?;

        let _recorder = server.wait_for(PacketType::Close)?;
        let ended = pulsar.wait_for_end()?;
        let log = pulsar.log()?;
        assert_eq!(ended.code(), Some(0), "{signal}: {ended}, {log}");

        // The name of the server is in upper case there.
        let mut days = std::fs::read_dir(directory.path().join("dmr-recordings/EXAMPLE/GROUP-91"))?;
        let day = days.next().ok_or("the open call is not saved")??;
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
            (
                metadata.pointer("/end_reason"),
                metadata.pointer("/audio/packets")
            ),
            (Some(&"shutdown".into()), Some(&1.into())),
            "{signal}: the call that was open"
        );
    }
    Ok(())
}
