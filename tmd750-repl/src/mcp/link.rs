//! What a write does differently over USB and over native Bluetooth.
//!
//! | Step | USB | Native Bluetooth |
//! | --- | --- | --- |
//! | open | wait until the port of the panel, or of any later session, stays | the Serial Port service first, then always the channel that it gave |
//! | before programming mode | nothing | DV Gateway Mode must be Off |
//! | after the exit | nothing | hold the connection for [`POST_EXIT_SETTLE`] |
//! | check of the radio | [`reconnect::verify_readiness`] | the identity and DV Gateway Mode Off over a new connection; the time for the first reply counts from the exit |

use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_tmd750::radio::bluetooth_first_reply_timeout_after_exit;
use kenwood_tmd750::transport::{SerialCandidate, TMD750_PANEL_PID};
use kenwood_tmd750::{DvGatewayMode, Identity, Radio};
use kenwood_transport::bluetooth::{BluetoothService, RfcommChannel};
use serde::Serialize;
use tokio::time::Instant;

use super::reconnect::{
    self, Backend, PostExit, SkipReason, VerificationOutcome, VerificationStage,
};
use crate::capture::{CaptureTransport, Event, Failure, Recorder, TranscriptSummary};
use crate::native;
use crate::native::cat::{self as native_cat, Observation, Scope};
use crate::native::opening::{self, History};
use crate::native::workflow::POST_EXIT_SETTLE;

/// Why there is no connection.
#[derive(Debug)]
pub(super) enum Refusal {
    /// The transcript could not be written.
    Capture(Failure),
    /// Cancelled before the open.
    Cancelled,
    /// The port did not stay, or it could not be opened.
    Open(Failure),
}

/// The connection for one programming session, or why there is none.
pub(super) enum Opening<C> {
    /// The connection, which records into the transcript of the session.
    Opened(CaptureTransport<C, File>),
    /// No connection, and the transcript.
    Refused {
        recorder: Recorder<File>,
        refusal: Refusal,
    },
}

/// What the check before programming mode found.
#[derive(Debug, Default)]
pub(super) struct Admission {
    /// DV Gateway Mode, if it was read.
    pub(super) gateway: Option<DvGatewayMode>,
    /// Why the radio must not enter programming mode.
    pub(super) error: Option<Failure>,
}

/// The radio's end of the connection, for the report.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum ReportEndpoint {
    /// The port and its baud rate.
    Usb(super::Endpoint),
    /// The address and the RFCOMM channel.
    NativeBluetooth {
        address: String,
        rfcomm_channel: Option<u8>,
    },
}

/// The steps of a write that depend on the connection.
pub(super) trait WriteLink {
    /// An open connection.
    type Connection: kenwood_transport::Transport;

    /// Open the connection for one programming session and record it in `recorder`.
    ///
    /// `later` says that the same write has already had a programming session.
    async fn open_session(
        &mut self,
        recorder: Recorder<File>,
        later: bool,
        cancelled: &AtomicBool,
    ) -> Opening<Self::Connection>;

    /// The attempts of the last `open_session`, over native Bluetooth.
    fn take_opening_history(&mut self) -> Option<History>;

    /// The radio over a new connection, with the times that it has for its replies.
    fn radio(
        &self,
        transport: CaptureTransport<Self::Connection, File>,
    ) -> Radio<CaptureTransport<Self::Connection, File>>;

    /// Check the radio before programming mode.
    async fn admit(
        &mut self,
        radio: &mut Radio<CaptureTransport<Self::Connection, File>>,
    ) -> Admission;

    /// Hold the connection after the exit and record that in `post_exit`.
    async fn hold_after_exit(
        &mut self,
        post_exit: &mut Recorder<File>,
        cancelled: &AtomicBool,
    ) -> io::Result<()>;

    /// Check over a new connection that the radio answers with `identity` and, with
    /// `gateway_off`, that DV Gateway Mode is Off.
    async fn verify_post_exit(
        &mut self,
        identity: &Identity,
        gateway_off: bool,
        post_exit: Recorder<File>,
        cancelled: &AtomicBool,
    ) -> PostExit;

    /// A check that was not made.
    fn skipped(&self, reason: SkipReason, transcript: TranscriptSummary) -> PostExit;

    /// The radio's end of the connection.
    fn report_endpoint(&self) -> ReportEndpoint;

    /// Whether this is native Bluetooth.
    fn native(&self) -> bool;
}

/// A write over the USB port `endpoint`.
pub(super) struct UsbLink<'a, B> {
    backend: &'a mut B,
    endpoint: &'a SerialCandidate,
    baud: std::num::NonZeroU32,
}

impl<'a, B: Backend> UsbLink<'a, B> {
    /// A write over `endpoint` at `baud`.
    pub(super) const fn new(
        backend: &'a mut B,
        endpoint: &'a SerialCandidate,
        baud: std::num::NonZeroU32,
    ) -> Self {
        Self {
            backend,
            endpoint,
            baud,
        }
    }
}

impl<B: Backend> WriteLink for UsbLink<'_, B> {
    type Connection = B::Connection;

    async fn open_session(
        &mut self,
        mut recorder: Recorder<File>,
        later: bool,
        cancelled: &AtomicBool,
    ) -> Opening<Self::Connection> {
        if (later || self.endpoint.pid == Some(TMD750_PANEL_PID))
            && let Err(error) = reconnect::await_settled_endpoint(
                self.backend,
                self.endpoint,
                &mut recorder,
                cancelled,
            )
            .await
        {
            let failure = Failure::from_error(&error);
            recorder.record(Event::OpenFailed {
                error: failure.clone(),
            });
            return Opening::Refused {
                recorder,
                refusal: Refusal::Open(failure),
            };
        }
        recorder.record(Event::OpenRequested {
            path: &self.endpoint.path,
            baud: self.baud,
        });
        if let Err(error) = recorder.synchronize() {
            return Opening::Refused {
                recorder,
                refusal: Refusal::Capture(Failure::from_error(&error)),
            };
        }
        if cancelled.load(Ordering::Relaxed) {
            return Opening::Refused {
                recorder,
                refusal: Refusal::Cancelled,
            };
        }
        match self.backend.open(self.endpoint, self.baud) {
            Ok(connection) => {
                recorder.record(Event::OpenCompleted);
                Opening::Opened(CaptureTransport::required(connection, recorder))
            }
            Err(error) => {
                let failure = Failure::from_error(&error);
                recorder.record(Event::OpenFailed {
                    error: failure.clone(),
                });
                Opening::Refused {
                    recorder,
                    refusal: Refusal::Open(failure),
                }
            }
        }
    }

    fn take_opening_history(&mut self) -> Option<History> {
        None
    }

    fn radio(
        &self,
        transport: CaptureTransport<Self::Connection, File>,
    ) -> Radio<CaptureTransport<Self::Connection, File>> {
        Radio::new(transport)
    }

    fn admit(
        &mut self,
        _radio: &mut Radio<CaptureTransport<Self::Connection, File>>,
    ) -> impl Future<Output = Admission> {
        std::future::ready(Admission::default())
    }

    fn hold_after_exit(
        &mut self,
        _post_exit: &mut Recorder<File>,
        _cancelled: &AtomicBool,
    ) -> impl Future<Output = io::Result<()>> {
        std::future::ready(Ok(()))
    }

    async fn verify_post_exit(
        &mut self,
        identity: &Identity,
        gateway_off: bool,
        post_exit: Recorder<File>,
        cancelled: &AtomicBool,
    ) -> PostExit {
        let (backend, endpoint, baud) = (&mut *self.backend, self.endpoint, self.baud);
        PostExit::Readiness(Box::new(if gateway_off {
            reconnect::verify_readiness_gateway_off(
                backend, endpoint, baud, identity, post_exit, cancelled,
            )
            .await
        } else {
            reconnect::verify_readiness(backend, endpoint, baud, identity, post_exit, cancelled)
                .await
        }))
    }

    fn skipped(&self, reason: SkipReason, transcript: TranscriptSummary) -> PostExit {
        PostExit::skipped(reason, transcript)
    }

    fn report_endpoint(&self) -> ReportEndpoint {
        ReportEndpoint::Usb(super::Endpoint {
            path: self.endpoint.path.clone(),
            usb_vendor_id: self.endpoint.vid,
            usb_product_id: self.endpoint.pid,
            cat_baud: self.baud,
        })
    }

    fn native(&self) -> bool {
        false
    }
}

/// A write over native Bluetooth.
pub(super) struct NativeLink<'a, B> {
    backend: &'a mut B,
    endpoint: &'a native::Endpoint,
    /// The channel of the first connection, which every later one uses, too.
    channel: Option<RfcommChannel>,
    opening: Option<History>,
    /// A moment right after the last exit.
    exited: Option<Instant>,
}

impl<'a, B: native::Backend> NativeLink<'a, B> {
    /// A write to the radio at `endpoint`.
    pub(super) const fn new(backend: &'a mut B, endpoint: &'a native::Endpoint) -> Self {
        Self {
            backend,
            endpoint,
            channel: None,
            opening: None,
            exited: None,
        }
    }

    const fn service(&self) -> BluetoothService {
        match self.channel {
            Some(channel) => BluetoothService::FixedChannel(channel),
            None => BluetoothService::SerialPort,
        }
    }
}

impl<B: native::Backend> WriteLink for NativeLink<'_, B> {
    type Connection = B::Connection;

    async fn open_session(
        &mut self,
        recorder: Recorder<File>,
        _later: bool,
        cancelled: &AtomicBool,
    ) -> Opening<Self::Connection> {
        let (history, opened) = opening::open_recorded(
            self.backend,
            self.endpoint,
            self.service(),
            recorder,
            cancelled,
        )
        .await;
        let refusal = refusal(&history, cancelled);
        self.opening = Some(history);
        match opened {
            Ok(captured) => {
                let _pinned = self.channel.get_or_insert(captured.channel);
                Opening::Opened(captured.transport)
            }
            Err(recorder) => Opening::Refused { recorder, refusal },
        }
    }

    fn take_opening_history(&mut self) -> Option<History> {
        self.opening.take()
    }

    fn radio(
        &self,
        transport: CaptureTransport<Self::Connection, File>,
    ) -> Radio<CaptureTransport<Self::Connection, File>> {
        Radio::new_bluetooth(transport)
    }

    async fn admit(
        &mut self,
        radio: &mut Radio<CaptureTransport<Self::Connection, File>>,
    ) -> Admission {
        match radio.get_dv_gateway_mode().await {
            Ok(DvGatewayMode::Off) => Admission {
                gateway: Some(DvGatewayMode::Off),
                error: None,
            },
            Ok(mode) => Admission {
                gateway: Some(mode),
                error: Some(Failure::from_error(&io::Error::other(format!(
                    "native Bluetooth writes require Gateway Off; observed {mode}"
                )))),
            },
            Err(error) => Admission {
                gateway: None,
                error: Some(Failure::from_error(&error)),
            },
        }
    }

    async fn hold_after_exit(
        &mut self,
        post_exit: &mut Recorder<File>,
        cancelled: &AtomicBool,
    ) -> io::Result<()> {
        self.exited = Some(Instant::now());
        native::workflow::settle(self.backend, post_exit, cancelled).await
    }

    /// DV Gateway Mode must be Off here whatever `gateway_off` is.
    async fn verify_post_exit(
        &mut self,
        identity: &Identity,
        _gateway_off: bool,
        post_exit: Recorder<File>,
        cancelled: &AtomicBool,
    ) -> PostExit {
        let Some(channel) = self.channel else {
            return self.skipped(SkipReason::OriginalOpenFailed, post_exit.summary());
        };
        let (history, opened) = opening::open_recorded(
            self.backend,
            self.endpoint,
            BluetoothService::FixedChannel(channel),
            post_exit,
            cancelled,
        )
        .await;
        let verification = match opened {
            Err(recorder) => NativeVerification::unopened(history, recorder.summary(), cancelled),
            Ok(captured) => {
                let first_reply_timeout = bluetooth_first_reply_timeout_after_exit(
                    self.exited
                        .map_or(Duration::ZERO, |exited| exited.elapsed()),
                );
                let observation = native_cat::observe(
                    captured.transport,
                    native_cat::Request {
                        scope: Scope::Gateway,
                        expected_identity: Some(identity),
                        expected_gateway: Some(DvGatewayMode::Off),
                        first_reply_timeout,
                    },
                    cancelled,
                )
                .await;
                NativeVerification::observed(identity, history, observation, first_reply_timeout)
            }
        };
        PostExit::Native(Box::new(verification))
    }

    fn skipped(&self, reason: SkipReason, transcript: TranscriptSummary) -> PostExit {
        PostExit::Native(Box::new(NativeVerification::skipped(reason, transcript)))
    }

    fn report_endpoint(&self) -> ReportEndpoint {
        ReportEndpoint::NativeBluetooth {
            address: self.endpoint.address.to_string(),
            rfcomm_channel: self.channel.map(RfcommChannel::get),
        }
    }

    fn native(&self) -> bool {
        true
    }
}

/// Why `history` has no connection.
fn refusal(history: &History, cancelled: &AtomicBool) -> Refusal {
    if let Some(error) = &history.capture_error {
        return Refusal::Capture(error.clone());
    }
    if cancelled.load(Ordering::Relaxed) {
        return Refusal::Cancelled;
    }
    Refusal::Open(opening_failure(history))
}

/// The failure of the last attempt that has one.
fn opening_failure(history: &History) -> Failure {
    history
        .attempts
        .iter()
        .rev()
        .find_map(|attempt| attempt.error.as_ref().map(|error| error.error.clone()))
        .or_else(|| history.retry_error.clone())
        .or_else(|| history.capture_error.clone())
        .unwrap_or_else(|| {
            Failure::from_error(&io::Error::other("native opening produced no connection"))
        })
}

/// The check over native Bluetooth that the same radio answers after
/// programming mode, for the report.
#[derive(Debug, Serialize)]
pub(super) struct NativeVerification {
    identity_assurance: &'static str,
    service: &'static str,
    hold_milliseconds: u128,
    first_reply_timeout_milliseconds: Option<u128>,
    required_gateway_mode: &'static str,
    opening: Option<History>,
    observation: Option<Observation>,
    /// The transcript of the check.
    pub(super) transcript: TranscriptSummary,
    /// How the check ended.
    pub(super) outcome: VerificationOutcome,
}

impl NativeVerification {
    const fn base(transcript: TranscriptSummary, outcome: VerificationOutcome) -> Self {
        Self {
            identity_assurance: "exact_bluetooth_address_and_cat_tuple_not_physical_unit_continuity",
            service: "fixed_previously_opened_channel",
            hold_milliseconds: POST_EXIT_SETTLE.as_millis(),
            first_reply_timeout_milliseconds: None,
            required_gateway_mode: "off",
            opening: None,
            observation: None,
            transcript,
            outcome,
        }
    }

    /// A check that was not made.
    pub(super) const fn skipped(reason: SkipReason, transcript: TranscriptSummary) -> Self {
        Self::base(transcript, VerificationOutcome::Skipped { reason })
    }

    /// A check without a connection.
    fn unopened(history: History, transcript: TranscriptSummary, cancelled: &AtomicBool) -> Self {
        let outcome = if cancelled.load(Ordering::Relaxed) {
            VerificationOutcome::Cancelled
        } else {
            VerificationOutcome::Failed {
                stage: VerificationStage::Open,
                error: opening_failure(&history),
            }
        };
        Self {
            opening: Some(history),
            ..Self::base(transcript, outcome)
        }
    }

    /// A check with the replies of the radio.
    fn observed(
        expected: &Identity,
        history: History,
        observation: Observation,
        first_reply_timeout: Duration,
    ) -> Self {
        let outcome = conclusion(expected, &history, &observation);
        let mut verification = Self::base(observation.transcript.clone(), outcome);
        verification.first_reply_timeout_milliseconds = Some(first_reply_timeout.as_millis());
        verification.opening = Some(history);
        verification.observation = Some(observation);
        verification
    }

    /// Whether the radio answered and the transcript is complete.
    pub(super) const fn succeeded(&self) -> bool {
        self.transcript.complete && matches!(self.outcome, VerificationOutcome::Matched)
    }

    /// What a successful check read.
    pub(super) fn gateway_off_evidence(&self) -> Option<(&Identity, DvGatewayMode)> {
        if !self.succeeded() {
            return None;
        }
        let observation = self.observation.as_ref()?;
        let mode = DvGatewayMode::from(observation.gateway?);
        if mode != DvGatewayMode::Off {
            return None;
        }
        Some((&observation.identity.as_ref()?.0, mode))
    }
}

/// The outcome of an opened native check, from its first failed stage.
fn conclusion(
    expected: &Identity,
    history: &History,
    observation: &Observation,
) -> VerificationOutcome {
    let failed = |stage, error: &Failure| VerificationOutcome::Failed {
        stage,
        error: error.clone(),
    };
    if !history.succeeded() {
        return failed(VerificationStage::Open, &opening_failure(history));
    }
    if let Some(error) = &observation.operation_error {
        let stage = match (&observation.identity, observation.gateway) {
            (None, _) => VerificationStage::Identity,
            (Some(identity), _) if identity.0 != *expected => VerificationStage::IdentityMismatch,
            (Some(_), None) => VerificationStage::Gateway,
            (Some(_), Some(_)) => VerificationStage::GatewayMismatch,
        };
        return failed(stage, error);
    }
    if let Some(error) = &observation.close_error {
        return failed(VerificationStage::Close, error);
    }
    if let Some(error) = &observation.capture_error {
        return failed(VerificationStage::Capture, error);
    }
    if observation.cancelled {
        return VerificationOutcome::Cancelled;
    }
    if observation.succeeded() {
        VerificationOutcome::Matched
    } else {
        failed(
            VerificationStage::Capture,
            &Failure::from_error(&io::Error::other(
                "fresh native CAT transcript is incomplete",
            )),
        )
    }
}
