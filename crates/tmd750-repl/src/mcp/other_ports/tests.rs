use std::collections::VecDeque;
use std::error::Error as StdError;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::{ACK, Header};
use kenwood_tmd750::transport::{DEFAULT_BAUD, KENWOOD_VID, TMD750_MAIN_PID};
use kenwood_tmd750::types::{Address, Page};
use kenwood_transport::MockTransport;

use super::fixture::{busy, panel};
use super::*;

type TestResult = Result<(), Box<dyn StdError + Send + Sync>>;

const TRANSCRIPT: &str = "transcript.jsonl";

/// A computer on which no port opens.
struct Refusing {
    /// What is there besides the port of the session, each time that it is asked.
    others: VecDeque<Vec<SerialCandidate>>,
    tried: Vec<SerialCandidate>,
}

impl Backend for Refusing {
    type Connection = MockTransport;

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        _baud: NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        self.tried.push(endpoint.clone());
        Err(busy(endpoint))
    }

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        Ok(vec![main_unit()])
    }

    fn other_ports(&mut self, endpoint: &SerialCandidate) -> Vec<SerialCandidate> {
        assert_eq!(*endpoint, main_unit(), "the port of the session");
        self.others.pop_front().unwrap_or_default()
    }

    fn now(&self) -> Duration {
        Duration::ZERO
    }

    async fn wait(&mut self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

fn main_unit() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.main-unit".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_MAIN_PID),
    }
}

/// The kinds of the events in the transcript in `directory`, from the first one
/// about another port on.
fn kinds(directory: &Path) -> Result<Vec<String>, Box<dyn StdError + Send + Sync>> {
    let mut kinds = Vec::new();
    for line in std::fs::read_to_string(directory.join(TRANSCRIPT))?.lines() {
        let record: serde_json::Value = serde_json::from_str(line)?;
        let kind = record.pointer("/event/kind").and_then(|kind| kind.as_str());
        kinds.push(kind.ok_or("an event without a kind")?.to_owned());
    }
    let first = |kind: &String| kind.starts_with("other_port") || kind.starts_with("lost_session");
    let before = kinds.iter().take_while(|kind| !first(kind)).count();
    Ok(kinds.split_off(before))
}

#[tokio::test]
async fn a_port_that_does_not_open_matters_only_while_it_is_there() -> TestResult {
    let there = vec![panel()];
    for (others, tried, refuses) in [
        (vec![there.clone(), there.clone()], 1, true),
        // The panel's port goes away for a moment after a start of the radio.
        (vec![there, Vec::new()], 1, false),
        (vec![Vec::new()], 0, false),
    ] {
        let directory = tempfile::tempdir()?;
        let mut recorder = Recorder::create(directory.path(), TRANSCRIPT, Arc::default())?;
        let mut backend = Refusing {
            others: others.into(),
            tried: Vec::new(),
        };
        let ready = settle_and_hold(
            &mut backend,
            &main_unit(),
            DEFAULT_BAUD,
            &mut recorder,
            &AtomicBool::new(false),
        )
        .await;
        match ready {
            Ok((settled, held)) => {
                assert!(!refuses, "the session begins");
                assert_eq!(settled, main_unit());
                assert_eq!(held.0.len(), 0);
            }
            Err(failure) => {
                let failure = failure.to_string();
                assert!(refuses, "{failure}");
                let expected = "the other USB port of the radio, /dev/cu.other-port, has to stay \
                                open during the transfer and does not open; close the program \
                                that uses it: ";
                assert!(failure.starts_with(expected), "{failure}");
            }
        }
        assert_eq!(backend.tried, vec![panel(); tried]);
        let events = ["other_port_open_requested", "other_port_open_failed"];
        assert_eq!(kinds(directory.path())?, events.repeat(tried));
    }
    Ok(())
}

/// The connection of a session that reads one page, and what comes for it. A
/// connection that has failed answers nothing.
fn session(
    answer: Option<&[u8]>,
) -> Result<(MockTransport, Page), Box<dyn StdError + Send + Sync>> {
    let page = Page::new(Address::new(8)?, 40)?;
    let request = Header::read_request(page);
    let mut mock = MockTransport::new();
    for (sent, answer) in [
        ("ID\r", "ID TM-D750\r"),
        ("FV\r", "FV 1.03\r"),
        ("TY\r", "TY K,2,1\r"),
        ("SQ 0\r", "SQ 0,7\r"),
        ("SQ 0,7\r", "SQ 0,7\r"),
        ("0M PROGRAM\r", "0M\r"),
    ] {
        mock.expect(sent.as_bytes(), answer.as_bytes());
    }
    match answer {
        Some(data) => {
            mock.expect(&request, [&Header::write_request(page)[..], data].concat());
            mock.expect(&[ACK], &[ACK]);
            mock.expect(b"E", &[ACK]);
        }
        None => mock.expect_eof(&request),
    }
    Ok((mock, page))
}

#[tokio::test(start_paused = true)]
async fn only_a_session_that_has_lost_its_connection_ends_elsewhere() -> TestResult {
    let end = ["lost_session_end_requested", "lost_session_end_completed"];
    let failure = ["lost_session_end_requested", "lost_session_end_failed"];
    // Whether each of the other ports still works.
    for (is_lost, works, ended, events) in [
        (false, &[true][..], false, &[][..]),
        (true, &[true], true, &end),
        (true, &[false, true], true, &[failure, end].concat()),
        (true, &[false], false, &failure),
        (true, &[], false, &[]),
    ] {
        let directory = tempfile::tempdir()?;
        let recorder = Recorder::create(directory.path(), TRANSCRIPT, Arc::default())?;
        let (mock, page) = session((!is_lost).then_some(&[0x42; 40]))?;
        let mut radio = Radio::new(CaptureTransport::required(mock, recorder));
        let mut programming = radio.enter_mcp().await?;
        let read = programming.read_page(page).await;
        assert_eq!(read.is_err(), is_lost, "{read:?}");
        if !is_lost {
            programming.exit().await?;
        }
        let mut others = OtherPorts(Vec::new());
        for works in works {
            let mut port = MockTransport::new();
            port.pend_when_empty();
            if *works {
                port.expect(b"E\r", &[ACK]);
            } else {
                port.expect_eof(b"E\r");
            }
            others.0.push(Held {
                path: panel().path,
                radio: Radio::new(port),
            });
        }
        let (transport, has_ended) = others.end_if_lost(radio).await;
        assert_eq!(has_ended, ended);
        assert!(transport.transcript_summary().complete);
        assert_eq!(kinds(directory.path())?, events);
    }
    Ok(())
}
