//! Records a transmission and gives it back, so that a station can hear itself.
//!
//! A station asks for it with seven spaces and an `E` as the destination of its
//! header. [`EchoUnit`] takes the stream and returns it after a pause. The
//! caller sends it, one frame every 20 ms. As in `ircDDBGateway`, the answer
//! goes to `CQCQCQ` and comes from the station that answers, with the suffix
//! `ECHO`; the flags and the repeaters are those of the recording.

use std::time::{Duration, Instant};

use crate::header::DstarHeader;
use crate::types::{Callsign, Suffix};
use crate::voice::VoiceFrame;

/// Frames that [`EchoUnit::new`] records at most: 60 seconds.
pub const DEFAULT_MAX_FRAMES: usize = 60 * 50;

/// Pause between the end of a recording and its playback in [`EchoUnit::new`]:
/// 500 ms. `ircDDBGateway` waits two seconds (`REPLY_TIME`).
pub const DEFAULT_REPLY_DELAY: Duration = Duration::from_millis(500);

/// The destination that asks for an echo.
const ECHO_UR: [u8; 8] = *b"       E";

/// The suffix of the station that answers.
const ECHO_SUFFIX: [u8; 4] = *b"ECHO";

/// A recorded stream to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EchoPlayback {
    /// Its header, as the [module](self) describes it.
    pub header: DstarHeader,
    /// Its frames in the order in which they came.
    pub frames: Vec<VoiceFrame>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Idle,
    Recording {
        header: DstarHeader,
        frames: Vec<VoiceFrame>,
    },
    Waiting {
        header: DstarHeader,
        frames: Vec<VoiceFrame>,
        since: Instant,
    },
}

/// Records one stream and returns it after a pause.
///
/// ```
/// use std::time::{Duration, Instant};
///
/// use dstar_gateway_core::echo::EchoUnit;
/// use dstar_gateway_core::{DstarHeader, HeaderFlags, Suffix, VoiceFrame};
///
/// let header = DstarHeader {
///     flags: HeaderFlags::NONE,
///     rpt2: "N0CALL G".parse()?,
///     rpt1: "N0CALL B".parse()?,
///     ur_call: "       E".parse()?,
///     my_call: "W1AW".parse()?,
///     my_suffix: Suffix::EMPTY,
/// };
/// let mut echo = EchoUnit::new();
/// assert!(echo.on_voice_start(&header));
/// echo.on_voice_frame(VoiceFrame::silence());
/// let end = Instant::now();
/// assert_eq!(echo.on_voice_end(end), Some(1));
///
/// let later = end + Duration::from_millis(500);
/// let answer = echo.poll_playback(later, "N0CALL".parse()?).ok_or("too early")?;
/// assert_eq!(answer.header.my_suffix.to_string(), "ECHO");
/// assert_eq!(answer.frames.len(), 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EchoUnit {
    state: State,
    armed: bool,
    max_frames: usize,
    reply_delay: Duration,
}

impl Default for EchoUnit {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoUnit {
    /// A unit with [`DEFAULT_MAX_FRAMES`] and [`DEFAULT_REPLY_DELAY`].
    #[must_use]
    pub const fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_FRAMES, DEFAULT_REPLY_DELAY)
    }

    /// A unit that records at most `max_frames` frames of 20 ms and waits
    /// `reply_delay` before the playback.
    #[must_use]
    pub const fn with_limits(max_frames: usize, reply_delay: Duration) -> Self {
        Self {
            state: State::Idle,
            armed: false,
            max_frames,
            reply_delay,
        }
    }

    /// Whether the station asks for an echo with this header.
    #[must_use]
    pub fn is_echo_request(header: &DstarHeader) -> bool {
        header.ur_call.as_bytes() == &ECHO_UR
    }

    /// Records the next stream, whatever its destination is.
    pub const fn arm(&mut self) {
        self.armed = true;
    }

    /// Whether [`Self::arm`] waits for the next stream.
    #[must_use]
    pub const fn is_armed(&self) -> bool {
        self.armed
    }

    /// Whether there is no recording, neither one that runs nor one that waits
    /// for its playback.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// Whether a recording runs.
    #[must_use]
    pub const fn is_recording(&self) -> bool {
        matches!(self.state, State::Recording { .. })
    }

    /// Takes the header of a stream, and returns whether it is recorded: when
    /// the station asks for an echo, or after [`Self::arm`]. A recording that
    /// waits for its playback is lost then.
    pub fn on_voice_start(&mut self, header: &DstarHeader) -> bool {
        let wanted = self.armed || Self::is_echo_request(header);
        self.armed = false;
        if wanted {
            self.state = State::Recording {
                header: *header,
                frames: Vec::new(),
            };
        }
        wanted
    }

    /// Takes a frame of the stream. It is dropped if no recording runs, or if the
    /// recording is full.
    pub fn on_voice_frame(&mut self, frame: VoiceFrame) {
        if let State::Recording { frames, .. } = &mut self.state
            && frames.len() < self.max_frames
        {
            frames.push(frame);
        }
    }

    /// Takes the end of the stream, and returns the number of recorded frames,
    /// or `None` if no recording ran. The pause begins at `now`.
    pub fn on_voice_end(&mut self, now: Instant) -> Option<usize> {
        let state = std::mem::replace(&mut self.state, State::Idle);
        if let State::Recording { header, frames } = state {
            let count = frames.len();
            self.state = State::Waiting {
                header,
                frames,
                since: now,
            };
            Some(count)
        } else {
            self.state = state;
            None
        }
    }

    /// Returns the recording once, when the pause is over. `station` is the one
    /// that answers.
    pub fn poll_playback(&mut self, now: Instant, station: Callsign) -> Option<EchoPlayback> {
        let ready = matches!(
            &self.state,
            State::Waiting { since, .. }
                if now.saturating_duration_since(*since) >= self.reply_delay
        );
        if !ready {
            return None;
        }
        let state = std::mem::replace(&mut self.state, State::Idle);
        let State::Waiting { header, frames, .. } = state else {
            unreachable!("readiness was just matched on Waiting");
        };
        Some(EchoPlayback {
            header: DstarHeader {
                flags: header.flags,
                rpt2: header.rpt2,
                rpt1: header.rpt1,
                ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
                my_call: station,
                my_suffix: Suffix::from_wire_bytes(ECHO_SUFFIX),
            },
            frames,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_header() -> DstarHeader {
        DstarHeader {
            flags: crate::HeaderFlags::from_bytes([0x40, 0x01, 0x02]),
            rpt2: Callsign::from_wire_bytes(*b"XRF001 G"),
            rpt1: Callsign::from_wire_bytes(*b"XRF001 B"),
            ur_call: Callsign::from_wire_bytes(ECHO_UR),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::from_wire_bytes(*b"D75 "),
        }
    }

    #[test]
    fn ur_convention_and_arming_both_start_recording() {
        let mut unit = EchoUnit::new();
        assert!(EchoUnit::is_echo_request(&request_header()));
        assert!(unit.on_voice_start(&request_header()));

        let mut unit = EchoUnit::new();
        let mut plain = request_header();
        plain.ur_call = Callsign::from_wire_bytes(*b"CQCQCQ  ");
        assert!(!unit.on_voice_start(&plain), "plain streams are ignored");
        unit.arm();
        assert!(unit.on_voice_start(&plain), "arming overrides UR");
        assert!(!unit.is_armed(), "arming is consumed by the stream");
    }

    #[test]
    fn playback_waits_for_the_reply_delay_and_fires_once() {
        let mut unit = EchoUnit::with_limits(10, Duration::from_millis(500));
        let station = Callsign::from_wire_bytes(*b"N0CALL  ");
        let t0 = Instant::now();

        assert!(unit.is_idle());
        assert!(unit.on_voice_start(&request_header()));
        assert!(unit.is_recording());
        unit.on_voice_frame(VoiceFrame::silence());
        unit.on_voice_frame(VoiceFrame::silence());
        assert_eq!(unit.on_voice_end(t0), Some(2));
        assert!(
            !unit.is_idle() && !unit.is_recording(),
            "a finished recording waits for playback"
        );

        assert!(
            unit.poll_playback(t0 + Duration::from_millis(499), station)
                .is_none(),
            "playback must wait out the reply delay"
        );
        let playback = unit
            .poll_playback(t0 + Duration::from_millis(500), station)
            .unwrap_or_else(|| unreachable!("delay elapsed"));
        assert_eq!(playback.frames.len(), 2);
        assert_eq!(playback.header.my_call, station);
        assert_eq!(playback.header.my_suffix, Suffix::from_wire_bytes(*b"ECHO"));
        assert_eq!(
            playback.header.ur_call,
            Callsign::from_wire_bytes(*b"CQCQCQ  ")
        );
        // Original flags and repeater fields ride along unchanged.
        assert_eq!(playback.header.flags.as_bytes(), &[0x40, 0x01, 0x02]);
        assert_eq!(
            playback.header.rpt1,
            Callsign::from_wire_bytes(*b"XRF001 B")
        );

        assert!(unit.is_idle(), "handover returns the unit to idle");
        assert!(
            unit.poll_playback(t0 + Duration::from_secs(2), station)
                .is_none(),
            "playback hands over exactly once"
        );
    }

    #[test]
    fn recording_caps_at_the_frame_limit() {
        let mut unit = EchoUnit::with_limits(3, DEFAULT_REPLY_DELAY);
        assert!(unit.on_voice_start(&request_header()));
        for _ in 0..10 {
            unit.on_voice_frame(VoiceFrame::silence());
        }
        assert_eq!(
            unit.on_voice_end(Instant::now()),
            Some(3),
            "frames beyond the cap are dropped"
        );
    }

    #[test]
    fn end_without_recording_reports_none() {
        let mut unit = EchoUnit::new();
        assert_eq!(unit.on_voice_end(Instant::now()), None);
    }
}
