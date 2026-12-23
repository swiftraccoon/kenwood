//! The link: frames to the modem, frames from the modem.

use std::collections::VecDeque;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_transport::{Transport, TransportError};
use kiss_tnc::{KissCommand, KissDecoder, KissFrame};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::error::KissLinkError;
use crate::received::{NoPacket, Received};
use crate::settings::KissSettings;

/// How long calls wait until the connection has taken one frame: 10 seconds.
///
/// Time in which no call waits does not count, so a program may pause between a
/// call that it has dropped and the next one.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Longest frame from the modem, in bytes as sent.
const MAX_FRAME_LEN: usize = 64 * 1024;

/// How many bytes one read can return.
const READ_LEN: usize = 4096;

/// A connection to a modem in KISS mode.
///
/// ```
/// use kenwood_transport::Transport;
/// use kiss_link::{KissLink, KissLinkError};
///
/// /// Prints what comes from the modem at the other end of `connection`.
/// async fn listen<T: Transport + 'static>(connection: T) -> Result<(), KissLinkError> {
///     let mut link = KissLink::new(connection);
///     loop {
///         println!("{:?}", link.receive().await?);
///     }
/// }
/// ```
///
/// # Dropped calls
///
/// Every future of the link can be dropped at any time, as `tokio::select!`
/// does with those that lose. The modem still gets every frame whole, once and
/// in order, and no received frame is lost.
///
/// A method that sends puts its frame into a queue when it is called, before
/// its future is first polled. The future writes the queue, and if it is
/// dropped, the next call of any method that waits goes on where it stopped. So
/// never send a frame again because its call was dropped.
///
/// # Errors
///
/// An error means that the connection has failed. The modem may have a part of
/// a frame then, so every later call returns [`KissLinkError::Failed`]. Take
/// the connection back with [`into_transport`](Self::into_transport).
pub struct KissLink<T: Transport + 'static> {
    /// A write that has begun holds a second reference until it is done.
    transport: Arc<Mutex<T>>,
    /// Frames whose writing has not begun, as they go over the wire.
    waiting: VecDeque<Vec<u8>>,
    /// The frame that is being written. The mutex is never locked; with it, the
    /// link is `Sync`.
    write: Option<Mutex<Write>>,
    /// A modem puts a delimiter on both sides of a frame. What stands between two
    /// frames, such as text of its command mode, is skipped.
    decoder: KissDecoder,
    buffer: Box<[u8]>,
    /// A call has returned an error of the connection.
    failed: bool,
    /// The frame that ends KISS mode was queued.
    ended: bool,
}

impl<T: Transport + 'static> fmt::Debug for KissLink<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KissLink")
            .field("waiting", &self.waiting.len())
            .field("writing", &self.write.is_some())
            .field("failed", &self.failed)
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

impl<T: Transport + 'static> KissLink<T> {
    /// Uses an open connection to a modem that is in KISS mode. Sends nothing.
    #[must_use]
    pub fn new(transport: T) -> Self {
        Self::with_received(transport, &[])
    }

    /// Uses a connection from which the program has read more than it needed.
    ///
    /// `received` is what followed the last byte that had another use, such as
    /// the answer to the command that starts KISS mode. The first packets can be
    /// in there. [`receive`](Self::receive) goes on with these bytes.
    #[must_use]
    pub fn with_received(transport: T, received: &[u8]) -> Self {
        let mut decoder = KissDecoder::with_max_frame_len(MAX_FRAME_LEN).with_separate_delimiters();
        decoder.push(received);
        Self {
            transport: Arc::new(Mutex::new(transport)),
            waiting: VecDeque::new(),
            write: None,
            decoder,
            buffer: vec![0; READ_LEN].into_boxed_slice(),
            failed: false,
            ended: false,
        }
    }

    /// Sends a packet. **The modem transmits it.**
    ///
    /// Returns when the connection has taken the packet. No modem says whether it
    /// was transmitted.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`queue_frame`](Self::queue_frame) and
    /// [`flush`](Self::flush).
    pub fn send_packet(
        &mut self,
        packet: &Ax25Packet,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        self.send_frame(&KissFrame::data(packet.to_bytes()))
    }

    /// Sends a frame. **The modem transmits a data frame.**
    ///
    /// # Errors
    ///
    /// Returns the errors of [`queue_frame`](Self::queue_frame) and
    /// [`flush`](Self::flush).
    pub fn send_frame(
        &mut self,
        frame: &KissFrame,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        let queued = self.queue_frame(frame);
        self.finish(queued)
    }

    /// Sets how the modem transmits. The modem does not confirm the values.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`queue_frame`](Self::queue_frame) and
    /// [`flush`](Self::flush).
    pub fn configure(
        &mut self,
        settings: &KissSettings,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        let queued = settings
            .frames()
            .try_for_each(|frame| self.queue_frame(&frame));
        self.finish(queued)
    }

    /// Puts a packet into the queue, without waiting.
    ///
    /// Use this and [`flush`](Self::flush) instead of
    /// [`send_packet`](Self::send_packet) to know what was sent: when `flush`
    /// returns `Ok`, the connection has taken everything that was queued.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`queue_frame`](Self::queue_frame).
    pub fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), KissLinkError> {
        self.queue_frame(&KissFrame::data(packet.to_bytes()))
    }

    /// Puts a frame into the queue, without waiting.
    ///
    /// The next call of a method that waits sends it.
    /// [`KissFrame::return_command`] ends KISS mode, as [`end`](Self::end) does.
    ///
    /// # Errors
    ///
    /// Returns [`KissLinkError::Failed`] after an error of the connection and
    /// [`KissLinkError::Ended`] behind a frame that ends KISS mode. The frame is
    /// not in the queue then.
    pub fn queue_frame(&mut self, frame: &KissFrame) -> Result<(), KissLinkError> {
        self.check()?;
        if self.ended {
            return Err(KissLinkError::Ended);
        }
        tracing::debug!(command = ?frame.command, data_len = frame.data.len(), "KISS TX");
        self.ended = frame.command == KissCommand::Return;
        self.waiting.push_back(frame.to_bytes());
        Ok(())
    }

    /// Waits until the connection has taken every frame of the queue.
    ///
    /// # Errors
    ///
    /// - [`KissLinkError::Transport`] if a write fails.
    /// - [`KissLinkError::WriteTimeout`] if a frame takes longer than
    ///   [`WRITE_TIMEOUT`].
    /// - [`KissLinkError::Failed`] after an earlier error of the connection.
    pub async fn flush(&mut self) -> Result<(), KissLinkError> {
        self.check()?;
        while let Some(write) = self.next_write() {
            let written = write.finish().await;
            self.write = None;
            self.failed = written.is_err();
            written?;
        }
        Ok(())
    }

    /// Waits for the next frame from the modem, however long that takes.
    ///
    /// This sends the frames of the queue first. For a time limit use
    /// `tokio::time::timeout`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`flush`](Self::flush), and
    ///
    /// - [`KissLinkError::Transport`] if reading fails.
    /// - [`KissLinkError::Closed`] if the connection has ended.
    /// - [`KissLinkError::Ended`] after [`end`](Self::end).
    ///
    /// A damaged frame is no error, but a [`NoPacket`].
    pub async fn receive(&mut self) -> Result<Received, KissLinkError> {
        self.flush().await?;
        if self.ended {
            return Err(KissLinkError::Ended);
        }
        loop {
            match self.decoder.next_frame() {
                Ok(Some(frame)) => {
                    tracing::debug!(command = ?frame.command, data_len = frame.data.len(), "KISS RX");
                    return Ok(Received::from_frame(frame));
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::debug!(%error, "damaged KISS frame");
                    return Ok(Received::NoPacket(NoPacket::Damaged(error)));
                }
            }
            let read = self.read_more().await;
            self.failed = read.is_err();
            read?;
        }
    }

    /// Ends KISS mode, after the frames that wait in the queue.
    ///
    /// When this returns `Ok`, the connection has taken the frame `C0 FF C0`. What
    /// the modem is after that depends on the modem; most go back to their command
    /// mode. The link takes no more frames; get the connection back with
    /// [`into_transport`](Self::into_transport).
    ///
    /// If the future was dropped, call this again; the frame is sent only once.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`flush`](Self::flush).
    pub fn end(&mut self) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        let queued = if self.ended {
            Ok(())
        } else {
            self.queue_frame(&KissFrame::return_command())
        };
        self.finish(queued)
    }

    /// Gives the connection back.
    ///
    /// Frames that wait in the queue are not sent, and one that is being written is
    /// cut off. Call [`flush`](Self::flush) or [`end`](Self::end) before.
    #[must_use]
    pub fn into_transport(self) -> T {
        let Self {
            transport, write, ..
        } = self;
        // The write holds the other reference to the transport.
        drop(write);
        Arc::into_inner(transport).map_or_else(
            || unreachable!("only a write holds another reference to the transport"),
            Mutex::into_inner,
        )
    }

    const fn check(&self) -> Result<(), KissLinkError> {
        if self.failed {
            return Err(KissLinkError::Failed);
        }
        Ok(())
    }

    /// Sends the queue, unless putting the frames of this call into it failed.
    async fn finish(&mut self, queued: Result<(), KissLinkError>) -> Result<(), KissLinkError> {
        queued?;
        self.flush().await
    }

    /// The write that has begun, or that of the next frame of the queue.
    fn next_write(&mut self) -> Option<&mut Write> {
        if self.write.is_none() {
            let frame = self.waiting.pop_front()?;
            let transport = Arc::clone(&self.transport);
            self.write = Some(Mutex::new(Write {
                future: Box::pin(async move { transport.lock().await.write(&frame).await }),
                left: WRITE_TIMEOUT,
            }));
        }
        self.write.as_mut().map(Mutex::get_mut)
    }

    /// Reads once and gives the bytes to the decoder.
    async fn read_more(&mut self) -> Result<(), KissLinkError> {
        let read = self.transport.lock().await.read(&mut self.buffer).await?;
        if read == 0 {
            return Err(KissLinkError::Closed);
        }
        let bytes = self.buffer.get(..read).ok_or_else(|| {
            TransportError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the transport reports more bytes than the buffer holds",
            ))
        })?;
        self.decoder.push(bytes);
        Ok(())
    }
}

/// The writing of one frame, which goes on over several calls.
struct Write {
    /// `Transport::write` cannot be repeated after it was dropped, so its future is
    /// kept until it is done.
    future: Pin<Box<dyn Future<Output = Result<(), TransportError>> + Send>>,
    /// How much longer calls wait for it.
    left: Duration,
}

impl Write {
    /// Waits for the end of the write. Can be dropped and called again.
    async fn finish(&mut self) -> Result<(), KissLinkError> {
        let write = tokio::time::timeout(self.left, self.future.as_mut());
        let _waiting = Waiting {
            left: &mut self.left,
            since: Instant::now(),
        };
        write
            .await
            .map_err(|_elapsed| KissLinkError::WriteTimeout)?
            .map_err(KissLinkError::Transport)
    }
}

/// Takes the time of one call from the time that is left, also when the call is
/// dropped.
struct Waiting<'a> {
    left: &'a mut Duration,
    since: Instant,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        *self.left = self.left.saturating_sub(self.since.elapsed());
    }
}
