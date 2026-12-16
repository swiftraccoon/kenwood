//! Enum transport that dispatches to either Serial, Bluetooth, or Mock.

use std::num::NonZeroU32;

use crate::transport::serial::SerialTransport;
use kenwood_transport::{MockTransport, Transport, TransportError};

#[cfg(target_os = "macos")]
use crate::transport::bluetooth::BluetoothTransport;

/// A transport that can be USB serial, Bluetooth RFCOMM, or a
/// programmed mock transport used by integration tests.
#[derive(Debug)]
pub enum EitherTransport {
    /// USB CDC ACM or Bluetooth serial port.
    Serial(SerialTransport),
    /// Linux Bluetooth Classic socket.
    #[cfg(target_os = "linux")]
    Rfcomm(kenwood_transport::bluetooth::RfcommTransport),
    /// Native macOS `IOBluetooth` RFCOMM.
    #[cfg(target_os = "macos")]
    Bluetooth(BluetoothTransport),
    /// Programmed mock transport (integration tests, CLI `--mock-radio`).
    Mock(MockTransport),
}

impl EitherTransport {
    /// Connect to the TH-D75 serial service on RFCOMM channel 2.
    ///
    /// Initial connection has a 20-second deadline and allows one retry
    /// after one second on a busy socket. On reopen, the previous channel
    /// can remain busy after a radio reset. Retry that socket error at
    /// one-second intervals within a 30-second deadline. Both paths keep
    /// the address and channel fixed. Cancellation releases the pending
    /// socket. Verify CAT identity before control.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::RfcommConnect`] on a socket error or timeout.
    ///
    /// # Panics
    ///
    /// Requires a Tokio runtime with time and I/O enabled.
    #[cfg(target_os = "linux")]
    pub async fn connect_rfcomm(
        mut address: kenwood_transport::bluetooth::BluetoothAddress,
    ) -> Result<Self, TransportError> {
        use kenwood_transport::bluetooth::{RfcommChannel, RfcommTransport};
        let channel = RfcommChannel::new(2)?;
        open_rfcomm(&mut address, RfcommOpen::Initial, async |peer| {
            RfcommTransport::connect(peer.clone(), channel).await
        })
        .await
        .map(Self::Rfcomm)
    }
}

impl Transport for EitherTransport {
    fn uses_bluetooth(&self) -> bool {
        match self {
            Self::Serial(port) => port.uses_bluetooth(),
            Self::Mock(mock) => mock.uses_bluetooth(),
            #[cfg(target_os = "macos")]
            Self::Bluetooth(native) => native.uses_bluetooth(),
            #[cfg(target_os = "linux")]
            Self::Rfcomm(socket) => socket.uses_bluetooth(),
        }
    }

    fn uses_usb_serial(&self) -> bool {
        matches!(self, Self::Serial(port) if port.uses_usb_serial())
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        match self {
            Self::Serial(s) => s.set_baud_rate(baud),
            #[cfg(target_os = "linux")]
            Self::Rfcomm(_) => Ok(()),
            #[cfg(target_os = "macos")]
            Self::Bluetooth(_) => Ok(()), // BT has fixed baud
            Self::Mock(m) => m.set_baud_rate(baud),
        }
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        match self {
            Self::Serial(s) => s.write(data).await,
            #[cfg(target_os = "linux")]
            Self::Rfcomm(b) => b.write(data).await,
            #[cfg(target_os = "macos")]
            Self::Bluetooth(b) => b.write(data).await,
            Self::Mock(m) => m.write(data).await,
        }
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        match self {
            Self::Serial(s) => s.read(buf).await,
            #[cfg(target_os = "linux")]
            Self::Rfcomm(b) => b.read(buf).await,
            #[cfg(target_os = "macos")]
            Self::Bluetooth(b) => b.read(buf).await,
            Self::Mock(m) => m.read(buf).await,
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        match self {
            Self::Serial(s) => s.close().await,
            #[cfg(target_os = "linux")]
            Self::Rfcomm(b) => b.close().await,
            #[cfg(target_os = "macos")]
            Self::Bluetooth(b) => b.close().await,
            Self::Mock(m) => m.close().await,
        }
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        match self {
            Self::Serial(s) => s.reopen().await,
            #[cfg(target_os = "linux")]
            Self::Rfcomm(b) => open_rfcomm(b, RfcommOpen::Reopen, Transport::reopen).await,
            #[cfg(target_os = "macos")]
            Self::Bluetooth(b) => b.reopen().await,
            Self::Mock(m) => m.reopen().await,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy)]
enum RfcommOpen {
    Initial,
    Reopen,
}

#[cfg(any(target_os = "linux", test))]
async fn open_rfcomm<S, T>(
    target: &mut S,
    policy: RfcommOpen,
    mut open: impl AsyncFnMut(&mut S) -> Result<T, TransportError>,
) -> Result<T, TransportError> {
    use std::io::ErrorKind;
    use std::time::Duration;

    use tokio::time::sleep;

    let attempts = async {
        let mut first = true;
        loop {
            match open(target).await {
                Err(TransportError::RfcommConnect(error))
                    if error.kind() == ErrorKind::ResourceBusy
                        && (first || matches!(policy, RfcommOpen::Reopen)) =>
                {
                    first = false;
                    sleep(Duration::from_secs(1)).await;
                }
                other => return other,
            }
        }
    };
    let deadline = match policy {
        RfcommOpen::Initial => Duration::from_secs(20),
        RfcommOpen::Reopen => Duration::from_secs(30),
    };
    // The deadline wins even when the retry delay ends on the same tick.
    tokio::select! {
        biased;
        () = sleep(deadline) => Err(TransportError::RfcommConnect(ErrorKind::TimedOut.into())),
        result = attempts => result,
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::time::Duration;

    use tokio::time::{Instant, sleep};

    use super::{RfcommOpen, TransportError, open_rfcomm};

    fn busy() -> TransportError {
        TransportError::RfcommConnect(ErrorKind::ResourceBusy.into())
    }

    #[tokio::test(start_paused = true)]
    async fn busy_channel_gets_one_delayed_retry() -> Result<(), Box<dyn std::error::Error>> {
        let mut attempts = 0;
        let start = Instant::now();
        open_rfcomm(&mut attempts, RfcommOpen::Initial, async |count| {
            *count += 1;
            if *count == 1 { Err(busy()) } else { Ok(()) }
        })
        .await?;
        assert_eq!(attempts, 2, "missed the retry");
        assert_eq!(start.elapsed(), Duration::from_secs(1), "incorrect delay");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn persistent_busy_and_other_failures_stop_opening() {
        for (kind, limit) in [
            (ErrorKind::ResourceBusy, 2),
            (ErrorKind::PermissionDenied, 1),
        ] {
            let mut attempts = 0;
            let result = open_rfcomm(&mut attempts, RfcommOpen::Initial, async |count| {
                *count += 1;
                Err::<(), _>(TransportError::RfcommConnect(kind.into()))
            })
            .await;
            assert_eq!(attempts, limit, "wrong attempt count for {kind:?}");
            assert!(
                matches!(&result, Err(TransportError::RfcommConnect(e)) if e.kind() == kind),
                "{result:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retry_and_delay_share_the_open_deadline() {
        for (first, expected) in [(18, 2), (19, 1)] {
            let start = Instant::now();
            let mut attempts = 0;
            let result = open_rfcomm(&mut attempts, RfcommOpen::Initial, async |count| {
                *count += 1;
                sleep(Duration::from_secs(first)).await;
                Err::<(), _>(busy())
            })
            .await;
            assert!(
                matches!(&result, Err(TransportError::RfcommConnect(e)) if e.kind() == ErrorKind::TimedOut),
                "{result:?}"
            );
            assert_eq!(attempts, expected, "started a late connection");
            assert_eq!(start.elapsed(), Duration::from_secs(20), "deadline changed");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reopen_waits_for_the_previous_channel_to_clear()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut attempts = 0;
        let start = Instant::now();
        open_rfcomm(&mut attempts, RfcommOpen::Reopen, async |count| {
            *count += 1;
            if *count <= 12 { Err(busy()) } else { Ok(()) }
        })
        .await?;
        assert_eq!(attempts, 13);
        assert_eq!(start.elapsed(), Duration::from_secs(12));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn reopen_bounds_persistent_busy_and_propagates_other_failures() {
        for (kind, expected, count) in [
            (ErrorKind::ResourceBusy, ErrorKind::TimedOut, 30),
            (
                ErrorKind::ConnectionRefused,
                ErrorKind::ConnectionRefused,
                1,
            ),
        ] {
            let mut attempts = 0;
            let result = open_rfcomm(&mut attempts, RfcommOpen::Reopen, async |n| {
                *n += 1;
                Err::<(), _>(TransportError::RfcommConnect(kind.into()))
            })
            .await;
            assert!(
                matches!(&result, Err(TransportError::RfcommConnect(e)) if e.kind() == expected),
                "{result:?}"
            );
            assert_eq!(attempts, count);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_during_delay_does_not_open_another_socket() {
        let mut attempts = 0;
        let result = tokio::time::timeout(
            Duration::from_millis(500),
            open_rfcomm(&mut attempts, RfcommOpen::Reopen, async |count| {
                *count += 1;
                Err::<(), _>(busy())
            }),
        )
        .await;
        assert!(
            result.is_err(),
            "open finished before cancellation: {result:?}"
        );
        assert_eq!(attempts, 1, "another open escaped cancellation");
    }
}
