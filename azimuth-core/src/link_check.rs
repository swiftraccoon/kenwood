//! What answers on an open connection: commands, the D-STAR modem, or nothing.

use std::sync::Arc;
use std::time::Duration;

use kenwood_thd75::error::Error as RadioError;
use kenwood_thd75::{LinkDiagnosis, Radio};

use crate::terminal_mode::{RecoveryCancellation, RunOnce, transport_error_detail};
use crate::transport::{ByteTransport, SwiftByteTransport};

/// Time limit for one answer. After a USB port is opened, the first one can
/// take half a second.
const ANSWER_LIMIT: Duration = Duration::from_secs(2);

/// What answers on a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RadioAnswer {
    /// A TH-D75 that takes commands. A session can begin.
    Commands,
    /// The D-STAR modem of a TH-D75: DV Gateway mode (Menu 650) uses this
    /// interface. The radio takes commands on its other one.
    DstarModem,
    /// No TH-D75.
    Nothing,
}

/// Why a check has no result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum RadioLinkCheckError {
    /// [`RadioLinkCheck::cancel`] was called.
    #[error("the check was cancelled")]
    Cancelled,
    /// The object was used before. Make a new one.
    #[error("the object was used before; make a new one")]
    OperationAlreadyRun,
    /// The connection failed or ended.
    #[error("the connection failed: {detail}")]
    ConnectionFailed {
        /// What the connection reported.
        detail: String,
    },
}

/// Finds out what answers on an open connection, before a session begins. An
/// object runs once.
///
/// The connection stays open. Unless the radio takes commands, a late answer
/// can still arrive: close the connection and open it again before the next
/// check.
#[derive(Debug, uniffi::Object)]
pub struct RadioLinkCheck {
    transport: Arc<dyn ByteTransport>,
    cancellation: RecoveryCancellation,
    run_once: RunOnce,
}

#[uniffi::export(async_runtime = "tokio")]
impl RadioLinkCheck {
    /// Make a check of `transport`, an open connection that nothing else uses.
    #[uniffi::constructor]
    pub fn new(transport: Arc<dyn ByteTransport>) -> Arc<Self> {
        Arc::new(Self {
            transport,
            cancellation: RecoveryCancellation::default(),
            run_once: RunOnce::default(),
        })
    }

    /// Stop the check. It sends nothing more and returns
    /// [`RadioLinkCheckError::Cancelled`].
    pub fn cancel(&self) {
        self.cancellation.request();
    }

    /// Find out what answers.
    ///
    /// 1. Asks for the model (`ID`). If a TH-D75 answers, nothing else is sent.
    /// 2. Ends the packet mode (KISS) that another program can have left on, and
    ///    asks again. The TNC is off after that.
    /// 3. Asks for the version of the D-STAR modem.
    ///
    /// No menu setting changes. The check takes about 1 second if the radio takes
    /// commands, up to 6 if packet mode was on or the modem answers, and 8 to 10
    /// for nothing.
    ///
    /// The line has to be silent for half a second before and after the answer to
    /// `ID`. A radio that sends GPS or APRS data all the time (Menus 405 and 590)
    /// therefore counts as [`RadioAnswer::Nothing`].
    ///
    /// # Errors
    ///
    /// Returns [`RadioLinkCheckError`].
    pub async fn run(self: Arc<Self>) -> Result<RadioAnswer, RadioLinkCheckError> {
        self.until_cancelled(what_answers).await
    }

    /// Return whether a TH-D75 takes commands. Sends only the question for the
    /// model (`ID`), and takes at most 2 seconds.
    ///
    /// Use this to wait for a radio that restarts, or if the radio has to stay in
    /// its mode.
    ///
    /// # Errors
    ///
    /// Returns [`RadioLinkCheckError`].
    pub async fn takes_commands(self: Arc<Self>) -> Result<bool, RadioLinkCheckError> {
        self.until_cancelled(takes_commands).await
    }
}

impl RadioLinkCheck {
    /// Run `check` until it ends or is cancelled.
    async fn until_cancelled<O>(
        &self,
        check: impl AsyncFnOnce(Radio<SwiftByteTransport>) -> Result<O, RadioLinkCheckError>,
    ) -> Result<O, RadioLinkCheckError> {
        if !self.run_once.begin() {
            return Err(RadioLinkCheckError::OperationAlreadyRun);
        }
        let mut radio = Radio::new(SwiftByteTransport::new(Arc::clone(&self.transport)));
        radio.set_timeout(ANSWER_LIMIT);
        tokio::select! {
            biased;
            () = self.cancellation.cancelled() => Err(RadioLinkCheckError::Cancelled),
            result = check(radio) => result,
        }
    }
}

async fn what_answers(
    mut radio: Radio<SwiftByteTransport>,
) -> Result<RadioAnswer, RadioLinkCheckError> {
    if answered(radio.prepare_cat_or_retain_for_diagnosis().await)? {
        return Ok(RadioAnswer::Commands);
    }
    Ok(match radio.probe_silent_link().await {
        LinkDiagnosis::MmdvmMode => RadioAnswer::DstarModem,
        LinkDiagnosis::Unresponsive | LinkDiagnosis::ReconnectRequired => RadioAnswer::Nothing,
    })
}

async fn takes_commands(mut radio: Radio<SwiftByteTransport>) -> Result<bool, RadioLinkCheckError> {
    answered(radio.probe_cat().await)
}

/// Return whether a TH-D75 answered. A connection that failed stays an error.
fn answered(result: Result<(), RadioError>) -> Result<bool, RadioLinkCheckError> {
    match result {
        Ok(()) => Ok(true),
        Err(RadioError::Transport(error)) => Err(RadioLinkCheckError::ConnectionFailed {
            detail: transport_error_detail(&error),
        }),
        Err(_no_answer) => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use async_trait::async_trait;
    use kenwood_transport::{MockTransport, Transport, TransportError};
    use tokio::sync::Mutex;
    use tokio::time::{Instant, sleep, timeout};

    use super::*;
    use crate::transport::{ByteTransportError, RadioConnection};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The question for the model, and the answer.
    const ID: &[u8] = b"ID\r";
    const TH_D75: &[u8] = b"ID TH-D75\r";
    /// The end of packet mode, between two frames and in the middle of one.
    const END: &[u8] = b"\xC0\xFF\xC0";
    const END_IN_A_FRAME: &[u8] = b"\xC0\xC0\xFF\xC0";
    /// The question for the mode of the TNC, which changes nothing, and an answer.
    const TNC: &[u8] = b"TN\r";
    const TNC_OFF: &[u8] = b"TN 0,1\r";
    /// The question for the version of the modem, and the answer of a TH-D75.
    const VERSION: &[u8] = b"\xE0\x03\x00";
    const MODEM: &[u8] = b"\xE0\x12\x00\x01TH-D75 RTM1.00";

    /// What is sent to a radio that never answers `ID`.
    const EVERYTHING: [&[u8]; 6] = [ID, END, TNC, END_IN_A_FRAME, TNC, VERSION];

    /// A connection of the app to a radio that follows a script.
    #[derive(Debug)]
    struct ScriptedConnection {
        radio: Mutex<MockTransport>,
        /// Whether the core did more than reading and writing.
        touched: AtomicBool,
    }

    impl ScriptedConnection {
        fn touch(&self) {
            self.touched.store(true, Ordering::Release);
        }
    }

    fn app_error(error: &TransportError) -> ByteTransportError {
        ByteTransportError::Platform {
            message: transport_error_detail(error),
        }
    }

    #[async_trait]
    impl ByteTransport for ScriptedConnection {
        fn connection(&self) -> RadioConnection {
            RadioConnection::Usb
        }

        async fn write(&self, bytes: Vec<u8>) -> Result<(), ByteTransportError> {
            let result = self.radio.lock().await.write(&bytes).await;
            result.map_err(|error| app_error(&error))
        }

        async fn read(&self, max_length: u32) -> Result<Vec<u8>, ByteTransportError> {
            let mut buffer = vec![0; usize::try_from(max_length).unwrap_or(usize::MAX)];
            let result = self.radio.lock().await.read(&mut buffer).await;
            buffer.truncate(result.map_err(|error| app_error(&error))?);
            Ok(buffer)
        }

        async fn close(&self) -> Result<(), ByteTransportError> {
            self.touch();
            Ok(())
        }

        async fn reopen(&self) -> Result<(), ByteTransportError> {
            self.touch();
            Ok(())
        }

        fn set_baud_rate(&self, _baud: u32) -> Result<(), ByteTransportError> {
            self.touch();
            Ok(())
        }
    }

    /// A check of a radio that follows a script.
    struct Trial {
        connection: Arc<ScriptedConnection>,
        check: Arc<RadioLinkCheck>,
    }

    impl Trial {
        fn new(mut script: MockTransport) -> Self {
            script.pend_when_empty();
            let connection = Arc::new(ScriptedConnection {
                radio: Mutex::new(script),
                touched: AtomicBool::new(false),
            });
            let check = RadioLinkCheck::new(connection.clone());
            Self { connection, check }
        }

        async fn run(&self) -> Result<RadioAnswer, RadioLinkCheckError> {
            Arc::clone(&self.check).run().await
        }

        async fn takes_commands(&self) -> Result<bool, RadioLinkCheckError> {
            Arc::clone(&self.check).takes_commands().await
        }

        /// Return what was sent. Fails if the connection was closed or changed.
        async fn sent(&self) -> Result<Vec<Vec<u8>>, String> {
            if self.connection.touched.load(Ordering::Acquire) {
                return Err("the check closed or changed the connection".to_owned());
            }
            Ok(self.connection.radio.lock().await.writes().to_vec())
        }

        /// Require this result after at most `seconds`, and that only `sent` was sent.
        async fn expect(&self, answer: RadioAnswer, seconds: u64, sent: &[&[u8]]) -> TestResult {
            let result = timeout(Duration::from_secs(seconds), self.run()).await??;
            assert_eq!(result, answer, "what answers");
            assert_eq!(self.sent().await?, sent, "what was sent");
            Ok(())
        }

        /// Require this result of the gentle question, and that only `sent` was sent.
        async fn expect_gentle(&self, answer: bool, sent: &[&[u8]]) -> TestResult {
            let result = timeout(Duration::from_secs(2), self.takes_commands()).await??;
            assert_eq!(result, answer, "whether it takes commands");
            assert_eq!(self.sent().await?, sent, "what was sent");
            Ok(())
        }
    }

    /// A radio that answers each question with the bytes beside it.
    fn radio(questions: &[(&[u8], &[u8])]) -> MockTransport {
        let mut script = MockTransport::new();
        for (question, answer) in questions {
            script.expect(*question, *answer);
        }
        script
    }

    /// A radio that is silent until it is asked for the version of its modem.
    fn modem(answer: impl IntoIterator<Item = Vec<u8>>) -> MockTransport {
        let mut script = radio(&[
            (ID, b""),
            (END, b""),
            (TNC, b""),
            (END_IN_A_FRAME, b""),
            (TNC, b""),
        ]);
        script.expect_reads(VERSION, answer);
        script
    }

    #[tokio::test(start_paused = true)]
    async fn a_radio_that_takes_commands_gets_only_the_question() -> TestResult {
        let trial = Trial::new(radio(&[(ID, TH_D75)]));
        trial.expect(RadioAnswer::Commands, 2, &[ID]).await?;
        let trial = Trial::new(radio(&[(ID, TH_D75)]));
        trial.expect_gentle(true, &[ID]).await
    }

    #[tokio::test(start_paused = true)]
    async fn packet_mode_is_ended_and_the_data_band_stays() -> TestResult {
        // `TN` with a band would write Menu 506.
        let between_frames = radio(&[(ID, b""), (END, b""), (TNC, TNC_OFF), (ID, TH_D75)]);
        let sent = [ID, END, TNC, ID];
        let trial = Trial::new(between_frames);
        trial.expect(RadioAnswer::Commands, 6, &sent).await?;

        let in_a_frame = radio(&[
            (ID, b""),
            (END, b""),
            (TNC, b""),
            (END_IN_A_FRAME, b""),
            (TNC, TNC_OFF),
            (ID, TH_D75),
        ]);
        let sent = [ID, END, TNC, END_IN_A_FRAME, TNC, ID];
        let trial = Trial::new(in_a_frame);
        trial.expect(RadioAnswer::Commands, 6, &sent).await
    }

    #[tokio::test(start_paused = true)]
    async fn the_modem_of_a_th_d75_is_recognized() -> TestResult {
        let (start, rest) = MODEM.split_at(1);
        for answer in [
            vec![MODEM.to_vec()],
            vec![start.to_vec(), rest.to_vec()],
            vec![b"\x7F".to_vec(), MODEM.to_vec()],
        ] {
            let trial = Trial::new(modem(answer));
            let expected = RadioAnswer::DstarModem;
            trial.expect(expected, 6, &EVERYTHING).await?;
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_complete_version_that_names_a_th_d75_counts() -> TestResult {
        for answer in [
            b"\xE0\x12\x00\x01TH-D75".as_slice(),
            VERSION,
            b"\xE0\x05\x01\x01A",
            b"\xE0\x05\x00\x01\xFF",
            b"\xE0\x0D\x00\x01TH-D75 \x09X",
            b"\xE0\x0E\x00\x01MMDVM 2018",
            b"\xE0\x13\x00\x01TM-D750 RTM1.00",
            TH_D75,
        ] {
            let trial = Trial::new(modem([answer.to_vec()]));
            assert_eq!(trial.run().await?, RadioAnswer::Nothing, "{answer:?}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn bytes_from_before_a_question_are_no_answer() -> TestResult {
        for before in [MODEM, TH_D75, b"TN 0,0\rID TH-D75\r", b"\r"] {
            let mut script = modem([]);
            script.expect_any_write();
            script.queue_read(before);
            // `ID` is not sent, because the line was not silent.
            let sent = [END, TNC, END_IN_A_FRAME, TNC, VERSION];
            let trial = Trial::new(script);
            trial.expect(RadioAnswer::Nothing, 8, &sent).await?;

            let mut script = MockTransport::new();
            script.queue_read(before);
            Trial::new(script).expect_gentle(false, &[]).await?;
        }

        // The answer to a later question counts, also if a part of a line hides the
        // first one.
        let mut script = radio(&[(END, b""), (TNC, TNC_OFF), (ID, TH_D75)]);
        script.queue_read(b"?\r");
        let sent = [END, TNC, ID];
        let trial = Trial::new(script);
        trial.expect(RadioAnswer::Commands, 6, &sent).await?;

        let mut script = radio(&[
            (END, b""),
            (TNC, TNC_OFF),
            (END_IN_A_FRAME, b""),
            (TNC, TNC_OFF),
            (ID, TH_D75),
        ]);
        script.queue_read(b"?\r\xE0");
        let sent = [END, TNC, END_IN_A_FRAME, TNC, ID];
        let trial = Trial::new(script);
        trial.expect(RadioAnswer::Commands, 6, &sent).await
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_with_something_around_it_is_asked_for_once_more() -> TestResult {
        for answer in [
            [b"?\r".as_slice(), TH_D75].as_slice(),
            &[b"?\rID TH-D75\r"],
            &[b"ID TH-D75\r?"],
            &[TH_D75, b"?"],
            &[b"ID TM-D750\r"],
            &[b"?\r", b"?\r"],
            &[b"ABC"],
        ] {
            let odd = || answer.iter().map(|part| part.to_vec());
            for (second, expected, last) in [
                (vec![TH_D75.to_vec()], RadioAnswer::Commands, ID),
                (odd().collect(), RadioAnswer::Nothing, VERSION),
            ] {
                let mut script = MockTransport::new();
                script.expect_any_write();
                script.expect_reads(ID, odd());
                script.expect(TNC, TNC_OFF);
                script.expect_reads(ID, second);
                let trial = Trial::new(script);
                assert_eq!(trial.run().await?, expected, "{answer:?}");
                let mut sent = trial.sent().await?;
                sent.dedup(); // `TN` is sent again after a `?`.
                let mut all = vec![ID, END, TNC, ID, last];
                all.dedup();
                assert_eq!(sent, all, "{answer:?}");
            }

            let mut script = MockTransport::new();
            script.expect_reads(ID, odd());
            Trial::new(script).expect_gentle(false, &[ID]).await?;
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_radio_the_check_ends_in_time() -> TestResult {
        let trial = Trial::new(modem([]));
        trial.expect(RadioAnswer::Nothing, 8, &EVERYTHING).await?;
        let trial = Trial::new(modem([]));
        trial.expect_gentle(false, &[ID]).await?;

        // A line that never gets silent.
        let mut script = MockTransport::new();
        script.expect_any_write();
        for _ in 0..200 {
            script.queue_read_delayed(b"noise\r\n", Duration::from_millis(100));
        }
        let trial = Trial::new(script);
        let result = timeout(Duration::from_secs(10), trial.run()).await??;
        assert_eq!(result, RadioAnswer::Nothing);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_answer_can_take_nine_tenths_of_a_second() -> TestResult {
        // The delay begins with the half second of silence before the question.
        let slow = || {
            let mut script = radio(&[(ID, b"")]);
            script.queue_read_delayed(TH_D75, Duration::from_millis(1400));
            Trial::new(script)
        };
        slow().expect(RadioAnswer::Commands, 2, &[ID]).await?;
        slow().expect_gentle(true, &[ID]).await
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_sent_after_a_cancel() -> TestResult {
        for (milliseconds, sent) in [
            (400, 0),
            (600, 1),
            (2100, 3),
            (3200, 4),
            (4000, 5),
            (5600, 6),
        ] {
            let moment = Duration::from_millis(milliseconds);
            let trial = Trial::new(modem([]));
            let start = Instant::now();
            let (result, ()) = tokio::join!(trial.run(), async {
                sleep(moment).await;
                trial.check.cancel();
            });
            assert_eq!(result, Err(RadioLinkCheckError::Cancelled), "{moment:?}");
            assert_eq!(start.elapsed(), moment, "it ends at once");
            sleep(Duration::from_secs(20)).await;
            let expected = EVERYTHING.get(..sent).ok_or("too many")?;
            assert_eq!(trial.sent().await?, expected, "{moment:?}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancel_also_counts_before_the_start_and_for_the_gentle_question() -> TestResult {
        let trial = Trial::new(modem([]));
        trial.check.cancel();
        assert_eq!(trial.run().await, Err(RadioLinkCheckError::Cancelled));
        assert!(trial.sent().await?.is_empty(), "a cancel before the start");

        let trial = Trial::new(modem([]));
        let (result, ()) = tokio::join!(trial.takes_commands(), async {
            sleep(Duration::from_millis(400)).await;
            trial.check.cancel();
        });
        assert_eq!(result, Err(RadioLinkCheckError::Cancelled));
        assert!(trial.sent().await?.is_empty(), "before the question");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_object_runs_once() -> TestResult {
        let trial = Trial::new(radio(&[(ID, TH_D75)]));
        trial.expect(RadioAnswer::Commands, 2, &[ID]).await?;
        let used = RadioLinkCheckError::OperationAlreadyRun;
        assert_eq!(trial.run().await, Err(used.clone()));
        assert_eq!(trial.takes_commands().await, Err(used));
        assert_eq!(trial.sent().await?, [ID], "nothing else was sent");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_fails_is_an_error() -> TestResult {
        // It ends after the question for the TNC.
        let mut script = radio(&[(ID, b""), (END, b"")]);
        script.expect_eof(TNC);
        let result = Trial::new(script).run().await;
        assert!(
            matches!(result, Err(RadioLinkCheckError::ConnectionFailed { .. })),
            "{result:?}"
        );

        // The app reports an error for a write.
        let result = Trial::new(MockTransport::new()).takes_commands().await;
        let Err(RadioLinkCheckError::ConnectionFailed { detail }) = result else {
            return Err(format!("{result:?}").into());
        };
        assert!(detail.contains("no more expected exchanges"), "{detail}");
        Ok(())
    }
}
