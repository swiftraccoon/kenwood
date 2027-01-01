//! The voice stream that a session receives.

use std::time::{Duration, Instant};

use crate::types::StreamId;

/// Silence of a stream after which another one may replace it.
///
/// This is a choice of this crate. It is the time of 25 frames.
const TAKEOVER: Duration = Duration::from_millis(500);

/// Silence after which a stream is over, although nobody ended it.
///
/// Reference: `ircDDBGateway/Common/DStarDefines.h:122`
/// (`NETWORK_TIMEOUT = 2U`).
const INACTIVITY: Duration = Duration::from_secs(2);

/// The one voice stream that a session follows at a time.
///
/// Two streams can arrive interleaved, and an end can get lost. The first
/// stream counts until it ends or falls silent. Only voice keeps it alive: a
/// reflector may repeat the header of a stream whose source has stopped.
#[derive(Debug, Default)]
pub(crate) struct ReceivedStream {
    running: Option<Running>,
}

#[derive(Debug, Clone, Copy)]
struct Running {
    id: StreamId,
    last_voice: Instant,
}

/// What the header of a stream means for a [`ReceivedStream`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Opening {
    /// The stream starts.
    New {
        /// Stream before it that fell silent without an end.
        silent: Option<StreamId>,
    },
    /// The stream runs already.
    Repeated,
    /// Another stream runs.
    Concurrent,
}

impl ReceivedStream {
    /// The stream that runs. One that fell silent does until [`Self::expire`] or
    /// [`Self::open`] ends it.
    pub(crate) const fn id(&self) -> Option<StreamId> {
        match self.running {
            Some(Running { id, .. }) => Some(id),
            None => None,
        }
    }

    /// Takes the header of the stream `id`.
    pub(crate) fn open(&mut self, now: Instant, id: StreamId) -> Opening {
        if let Some(running) = self.running {
            let (limit, otherwise) = if running.id == id {
                (INACTIVITY, Opening::Repeated)
            } else {
                (TAKEOVER, Opening::Concurrent)
            };
            if now.saturating_duration_since(running.last_voice) < limit {
                return otherwise;
            }
        }
        let started = Running {
            id,
            last_voice: now,
        };
        Opening::New {
            silent: self.running.replace(started).map(|running| running.id),
        }
    }

    /// Takes a frame of the stream `id`. Returns whether that stream runs.
    pub(crate) fn frame(&mut self, now: Instant, id: StreamId) -> bool {
        match &mut self.running {
            Some(running) if running.id == id => {
                running.last_voice = now;
                true
            }
            _ => false,
        }
    }

    /// Takes the end of the stream `id`. Returns whether that stream ran.
    pub(crate) fn end(&mut self, id: StreamId) -> bool {
        self.running.take_if(|running| running.id == id).is_some()
    }

    /// Ends a stream that has been silent for too long, and returns it.
    pub(crate) fn expire(&mut self, now: Instant) -> Option<StreamId> {
        self.running
            .take_if(|running| now.saturating_duration_since(running.last_voice) >= INACTIVITY)
            .map(|running| running.id)
    }

    /// Time at which [`Self::expire`] ends the stream if no voice comes.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.running?.last_voice.checked_add(INACTIVITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: StreamId = StreamId::new(0x1234).unwrap();
    const SECOND: StreamId = StreamId::new(0x5678).unwrap();

    const fn ms(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    /// The stream [`FIRST`], whose header came at `start`.
    fn running(start: Instant) -> ReceivedStream {
        let mut stream = ReceivedStream::default();
        assert_eq!(
            stream.open(start, FIRST),
            Opening::New { silent: None },
            "the first header opens a stream"
        );
        stream
    }

    #[test]
    fn the_first_of_two_interleaved_streams_counts() {
        let now = Instant::now();
        let mut stream = ReceivedStream::default();
        let new = Opening::New { silent: None };
        assert_eq!(stream.id(), None, "no stream at first");
        assert!(!stream.frame(now, FIRST), "a frame opens no stream");
        assert_eq!(stream.open(now, FIRST), new, "the first header does");

        assert_eq!(stream.open(now, SECOND), Opening::Concurrent, "header");
        assert!(!stream.frame(now, SECOND), "frame of the second stream");
        assert!(!stream.end(SECOND), "end of the second stream");
        assert_eq!(stream.id(), Some(FIRST), "the first stream goes on");

        assert!(stream.frame(now, FIRST), "frame of the first stream");
        assert!(stream.end(FIRST), "end of the first stream");
        assert_eq!(stream.id(), None, "no stream after the end");
        assert_eq!(stream.open(now, SECOND), new, "now the second one counts");
    }

    #[test]
    fn another_stream_replaces_one_that_fell_silent() {
        let start = Instant::now();
        let last_voice = start + ms(1000);
        let mut stream = running(start);
        assert!(stream.frame(last_voice, FIRST), "the stream runs");

        assert_eq!(
            stream.open(last_voice + ms(499), SECOND),
            Opening::Concurrent,
            "too early"
        );
        let later = last_voice + ms(500);
        let replaced = Opening::New {
            silent: Some(FIRST),
        };
        assert_eq!(stream.open(later, SECOND), replaced, "after 500 ms");
        assert!(!stream.frame(later, FIRST), "the first stream is over");
    }

    #[test]
    fn a_repeated_header_keeps_no_stream_alive() {
        let start = Instant::now();
        let (before, end) = (start + ms(1999), start + ms(2000));
        assert_eq!(ReceivedStream::default().deadline(), None, "no stream");
        let mut stream = running(start);
        assert_eq!(stream.deadline(), Some(end), "2 s after the start");

        assert_eq!(stream.open(before, FIRST), Opening::Repeated, "header");
        assert_eq!(stream.deadline(), Some(end), "the header changes nothing");
        assert_eq!(stream.expire(before), None, "too early");
        assert_eq!(stream.expire(end), Some(FIRST), "the stream is over");
        assert_eq!(stream.deadline(), None, "no stream any more");
    }

    #[test]
    fn a_silent_stream_can_start_again_with_the_same_number() {
        let start = Instant::now();
        let restarted = Opening::New {
            silent: Some(FIRST),
        };
        assert_eq!(
            running(start).open(start + ms(2000), FIRST),
            restarted,
            "after 2 s it is a new stream"
        );
    }
}
