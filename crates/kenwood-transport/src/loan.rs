//! A connection that can be taken back.
//!
//! [`lend`] makes two parts of a connection: a [`Lent`], which works like it,
//! and the [`Loan`], which gets it back.

use std::fmt;
use std::io;
use std::num::NonZeroU32;
use std::sync::Arc;

use tokio::sync::{Mutex, watch};

use crate::{Transport, TransportError};

/// Lend a connection to something that may keep or drop it, such as a task or a
/// [`StreamAdapter`](crate::StreamAdapter) in a library of someone else.
///
/// ```
/// use kenwood_transport::{MockTransport, Transport, lend};
///
/// #[tokio::main]
/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let mut device = MockTransport::new();
///     device.pend_when_empty();
///
///     let (mut lent, loan) = lend(device);
///     let listener = tokio::spawn(async move { lent.read(&mut [0; 64]).await });
///
///     let mut device = loan.recall().await;
///     device.close().await?;
///     assert!(listener.await?.is_err(), "the task has no connection any more");
///     Ok(())
/// }
/// ```
pub fn lend<T: Transport>(transport: T) -> (Lent<T>, Loan<T>) {
    let (lender, loan) = watch::channel(());
    let uses_bluetooth = transport.uses_bluetooth();
    let uses_usb_serial = transport.uses_usb_serial();
    let place = Arc::new(Mutex::new(Some(transport)));
    let way_back = Loan {
        place: Arc::clone(&place),
        lender,
    };
    let lent = Lent {
        place,
        loan,
        uses_bluetooth,
        uses_usb_serial,
    };
    (lent, way_back)
}

/// A connection that its [`Loan`] can take back at any time.
///
/// Until then it works like the connection itself. After that it is closed for
/// whoever has it: reading and writing fail with
/// [`TransportError::Disconnected`], also a call that waits at that moment, and
/// [`close`](Transport::close) has nothing to do.
///
/// Dropping this does not close the connection, which stays open for the
/// [`Loan`].
pub struct Lent<T> {
    /// Empty when the connection was taken back.
    place: Arc<Mutex<Option<T>>>,
    /// Closed when the loan is over. No message comes before.
    loan: watch::Receiver<()>,
    uses_bluetooth: bool,
    uses_usb_serial: bool,
}

/// The way back to a connection that is [`Lent`].
///
/// When this is dropped, the loan is over, too, but nobody gets the connection:
/// it is dropped with the [`Lent`].
pub struct Loan<T> {
    place: Arc<Mutex<Option<T>>>,
    /// The loan is over when this is dropped.
    lender: watch::Sender<()>,
}

impl<T> Loan<T> {
    /// Take the connection back, whatever has become of the [`Lent`].
    ///
    /// A call that is under way ends with an error. As after every write that was
    /// dropped, the device can have received a part of its bytes. A connection that
    /// was closed comes back closed.
    ///
    /// # Cancellation
    ///
    /// When the future is dropped, the loan is over all the same, and nobody gets
    /// the connection. This waits only for a call that is under way, and that has
    /// to be polled to end: put a timeout around it if you do not know what the
    /// borrower does.
    pub async fn recall(self) -> T {
        let Self { place, lender } = self;
        drop(lender);
        let transport = place.lock().await.take();
        transport.unwrap_or_else(|| unreachable!("a loan takes the connection back once"))
    }
}

/// The error of reading and writing after the loan.
fn over() -> TransportError {
    TransportError::Disconnected(io::Error::new(
        io::ErrorKind::NotConnected,
        "the connection was only lent, and has been taken back",
    ))
}

impl<T: Transport> Transport for Lent<T> {
    fn uses_bluetooth(&self) -> bool {
        self.uses_bluetooth
    }

    fn uses_usb_serial(&self) -> bool {
        self.uses_usb_serial
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        let mut place = self.place.lock().await;
        let transport = place.as_mut().ok_or_else(over)?;
        let written = tokio::select! {
            biased;
            _over = self.loan.changed() => Err(over()),
            written = transport.write(data) => written,
        };
        drop(place);
        written
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        let mut place = self.place.lock().await;
        let transport = place.as_mut().ok_or_else(over)?;
        let read = tokio::select! {
            biased;
            _over = self.loan.changed() => Err(over()),
            read = transport.read(buf) => read,
        };
        drop(place);
        read
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        let mut place = self.place.lock().await;
        let Some(transport) = place.as_mut() else {
            return Ok(());
        };
        let closed = tokio::select! {
            biased;
            // Whoever gets it back closes it.
            _over = self.loan.changed() => Ok(()),
            closed = transport.close() => closed,
        };
        drop(place);
        closed
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        // Only the loan can hold the place now, to take the connection back.
        let mut place = self.place.try_lock().map_err(|_taken| over())?;
        place.as_mut().ok_or_else(over)?.set_baud_rate(baud)
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        let mut place = self.place.lock().await;
        let transport = place.as_mut().ok_or_else(over)?;
        let reopened = tokio::select! {
            biased;
            _over = self.loan.changed() => Err(over()),
            reopened = transport.reopen() => reopened,
        };
        drop(place);
        reopened
    }
}

impl<T> fmt::Debug for Lent<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Lent").finish_non_exhaustive()
    }
}

impl<T> fmt::Debug for Loan<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Loan").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};
    use std::time::Duration;

    use tokio::task::yield_now;
    use tokio::time::timeout;

    use super::*;
    use crate::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A device that sends back what it gets, and takes no more than one write
    /// before that is read.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Device {
        /// What was done with the connection.
        done: Vec<String>,
        output: Vec<u8>,
    }

    impl Device {
        fn note(&mut self, done: &str) {
            self.done.push(done.to_owned());
        }
    }

    impl Transport for Device {
        fn uses_bluetooth(&self) -> bool {
            true
        }

        fn uses_usb_serial(&self) -> bool {
            true
        }

        async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
            if !self.output.is_empty() {
                pending::<()>().await;
            }
            self.output.extend(data);
            self.note("written");
            Ok(())
        }

        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
            if self.output.is_empty() {
                pending::<()>().await;
            }
            let output = std::mem::take(&mut self.output);
            let place = buf.get_mut(..output.len()).ok_or_else(over)?;
            place.copy_from_slice(&output);
            Ok(output.len())
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            self.note("closed");
            ready(Ok(()))
        }

        fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
            self.note(&format!("{baud} baud"));
            Ok(())
        }

        fn reopen(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            self.note("open again");
            ready(Ok(()))
        }
    }

    /// Whether a call has failed because the loan is over.
    fn is_over<R>(result: &Result<R, TransportError>) -> bool {
        matches!(result, Err(TransportError::Disconnected(error))
            if error.kind() == io::ErrorKind::NotConnected)
    }

    #[tokio::test]
    async fn a_lent_connection_works_like_the_connection() -> TestResult {
        let (mut lent, loan) = lend(Device::default());
        assert!(lent.uses_bluetooth(), "passed on");
        assert!(lent.uses_usb_serial(), "passed on");
        lent.write(b"PING").await?;
        let mut buffer = [0; 8];
        assert_eq!(lent.read(&mut buffer).await?, 4);
        assert_eq!(buffer, *b"PING\0\0\0\0");
        lent.set_baud_rate(NonZeroU32::MIN)?;
        lent.close().await?;
        lent.reopen().await?;
        let device = loan.recall().await;
        assert_eq!(device.done, ["written", "1 baud", "closed", "open again"]);
        Ok(())
    }

    #[tokio::test]
    async fn it_comes_back_whatever_the_borrower_does() -> TestResult {
        let limit = Duration::from_secs(20);
        for (borrower, is_full) in [("reads", false), ("writes", true)] {
            let (mut lent, loan) = lend(Device::default());
            if is_full {
                lent.write(b"PING").await?;
            }
            // It waits for good.
            let task = tokio::spawn(async move {
                let ended = if is_full {
                    lent.write(b"PING").await
                } else {
                    lent.read(&mut [0; 8]).await.map(drop)
                };
                (ended, lent)
            });
            yield_now().await;
            let mut device = timeout(limit, loan.recall()).await?;
            let (ended, mut lent) = timeout(limit, task).await??;
            assert!(is_over(&ended), "{borrower}: {ended:?}");
            assert!(is_over(&lent.write(b"PING").await), "{borrower}");
            assert!(is_over(&lent.read(&mut [0; 8]).await), "{borrower}");
            assert!(is_over(&lent.reopen().await), "{borrower}");
            let baud_rate = lent.set_baud_rate(NonZeroU32::MIN);
            assert!(is_over(&baud_rate), "{borrower}: {baud_rate:?}");
            lent.close().await?;
            // The device can be used as before.
            device.output.clear();
            device.write(b"PONG").await?;
            assert_eq!(device.done.last().map(String::as_str), Some("written"));
        }
        let (lent, loan) = lend(Device::default());
        drop(lent);
        assert_eq!(loan.recall().await, Device::default(), "not even closed");
        Ok(())
    }

    #[tokio::test]
    async fn a_loan_that_is_dropped_is_over() {
        let (mut lent, loan) = lend(Device::default());
        drop(loan);
        assert!(is_over(&lent.write(b"PING").await), "nobody lends it");
    }

    /// Whoever waits for something else at the same time drops a read again and
    /// again.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_read_loses_nothing() -> TestResult {
        let mut device = MockTransport::new();
        device.queue_read_delayed(b"PONG", Duration::from_millis(30));
        let (mut lent, loan) = lend(device);
        let mut buffer = [0; 8];
        let dropped = timeout(Duration::from_millis(1), lent.read(&mut buffer)).await;
        assert!(dropped.is_err(), "too early: {dropped:?}");
        assert_eq!(lent.read(&mut buffer).await?, 4);
        assert_eq!(buffer, *b"PONG\0\0\0\0");
        loan.recall().await.assert_complete();
        Ok(())
    }
}
