//! Bluetooth to the radio on a Mac.
//!
//! The app's helper program `AzimuthBluetoothHelper` does the Bluetooth work. A
//! process can have one connection at a time. On other systems every call that
//! needs Bluetooth returns [`BluetoothLinkError::UnsupportedPlatform`].

#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StandardMutex};

use kenwood_thd75::types::SerialNumber;

#[cfg(target_os = "macos")]
use kenwood_thd75::{
    Radio, radio::raw_protocol_session::RawProtocolSession, transport::BluetoothTransport,
};
#[cfg(target_os = "macos")]
use kenwood_transport::{Transport, TransportError, bluetooth::PairedBluetoothDevice};
#[cfg(target_os = "macos")]
use tokio::sync::{Mutex, Notify};

use crate::terminal_mode::canonicalize_bluetooth_address;
#[cfg(test)]
use crate::terminal_mode::is_exact_bluetooth_address;
#[cfg(target_os = "macos")]
use crate::terminal_mode::{
    DvGatewayRecoveryError, RecoveryCancellation, bundled_bluetooth_helper_executable,
    enumerate_paired_bluetooth_devices, open_selected_bluetooth_transport, transport_error_detail,
};

/// Most bytes of one read or write.
const MAXIMUM_BLUETOOTH_TRANSFER_BYTES: u32 = 4_096;

/// A device that is paired with the Mac.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BluetoothPairedDevice {
    /// Its address, for [`BluetoothLinkTarget`].
    pub address: String,
    /// Its name, to show. It does not tell whether the device is a TH-D75.
    pub display_name: String,
}

/// The devices that are paired with the Mac.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BluetoothDeviceDiscovery {
    /// All paired devices, by name and then address.
    pub devices: Vec<BluetoothPairedDevice>,
}

/// Which device a [`BluetoothByteTransport`] opens.
///
/// A serial number has eight characters. An address has six pairs of
/// hexadecimal digits with `-` or `:` between them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum BluetoothLinkTarget {
    /// The device with this address. The radio is not asked anything.
    ExactAddress {
        /// Address of the device.
        address: String,
    },
    /// The radio with this serial number, as it was read over USB.
    ///
    /// The first `open` asks the paired devices one after the other: at most eight
    /// devices, and no longer than 100 seconds. Later ones use the address that was
    /// found.
    ExpectedUsbSerial {
        /// Serial number of the radio.
        serial_number: String,
    },
    /// The device with this address, if it is the radio with this serial number.
    ExactAddressExpectedUsbSerial {
        /// Address of the device.
        address: String,
        /// Serial number of the radio.
        serial_number: String,
    },
}

/// Why a Bluetooth call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum BluetoothLinkError {
    /// This system has no Bluetooth connection to the radio: only a Mac has.
    #[error("Bluetooth to the radio works only on a Mac")]
    UnsupportedPlatform,
    /// The address has the wrong form.
    #[error("{address} is not a Bluetooth address, which has six pairs of hexadecimal digits")]
    InvalidAddress {
        /// Address that was given.
        address: String,
    },
    /// The serial number has the wrong form.
    #[error("the given serial number is not valid: {detail}")]
    InvalidExpectedUsbSerial {
        /// What is wrong.
        detail: String,
    },
    /// The helper is missing or failed, no paired device has the serial number, or
    /// the device could not be opened, read or written.
    #[error("Bluetooth failed: {detail}")]
    BluetoothUnavailable {
        /// What failed, and why.
        detail: String,
    },
    /// The device did not tell the serial number of a TH-D75.
    #[error("could not read the serial number of the Bluetooth radio: {detail}")]
    CatIdentityUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// It is another radio.
    #[error("the Bluetooth radio has serial number {actual}, not {expected}")]
    SerialMismatch {
        /// Serial number that was given.
        expected: String,
        /// Serial number of the radio.
        actual: String,
    },
    /// The connection is not open.
    #[error("the Bluetooth connection is not open")]
    NotOpen,
    /// A write, a close or [`BluetoothByteTransport::cancel_pending_read`] ended
    /// the waiting read, or came between the last read and this one. No bytes are
    /// lost: read again.
    #[error("the Bluetooth read was interrupted; read again")]
    ReadInterrupted,
    /// [`BluetoothByteTransport::cancel_pending_open`] ended the opening.
    #[error("opening the Bluetooth connection was cancelled")]
    OpenInterrupted,
    /// A read or write of no bytes or of too many.
    #[error("one Bluetooth read or write has 1 to {maximum} bytes, not {requested}")]
    InvalidTransferLength {
        /// Bytes that were asked for.
        requested: u32,
        /// Most bytes of one call: 4,096.
        maximum: u32,
    },
    /// An earlier call panicked. Make a new object.
    #[error("the Bluetooth object cannot be used any more, make a new one: {detail}")]
    StateUnavailable {
        /// What went wrong.
        detail: String,
    },
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone)]
enum ValidatedBluetoothLinkTarget {
    ExactAddress(String),
    ExpectedUsbSerial(SerialNumber),
    ExactAddressExpectedUsbSerial {
        address: String,
        serial_number: SerialNumber,
    },
}

#[derive(Debug, Clone, Default)]
struct MatchedBluetoothIdentity {
    address: Option<String>,
    serial_number: Option<String>,
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
enum OpenBluetoothTransport {
    Raw(BluetoothTransport),
    SerialQualified(RawProtocolSession<BluetoothTransport>),
}

#[cfg(target_os = "macos")]
impl Transport for OpenBluetoothTransport {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        match self {
            Self::Raw(transport) => transport.write(data).await,
            Self::SerialQualified(transport) => transport.write(data).await,
        }
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        match self {
            Self::Raw(transport) => transport.read(buffer).await,
            Self::SerialQualified(transport) => transport.read(buffer).await,
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        match self {
            Self::Raw(transport) => transport.close().await,
            Self::SerialQualified(transport) => transport.close().await,
        }
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        match self {
            Self::Raw(transport) => transport.reopen().await,
            Self::SerialQualified(transport) => transport.reopen().await,
        }
    }
}

/// A Bluetooth connection to one paired radio.
///
/// It does the Bluetooth work of a [`ByteTransport`](crate::ByteTransport) that
/// the app writes. Such an adapter handles reads and writes of no bytes itself,
/// splits longer ones, and calls [`Self::cancel_pending_read`] when its task is
/// cancelled.
#[derive(Debug, uniffi::Object)]
pub struct BluetoothByteTransport {
    #[cfg(target_os = "macos")]
    target: ValidatedBluetoothLinkTarget,
    #[cfg(target_os = "macos")]
    transport: Mutex<Option<OpenBluetoothTransport>>,
    #[cfg(target_os = "macos")]
    read_interrupt_generation: AtomicU64,
    #[cfg(target_os = "macos")]
    pending_read_interrupt: AtomicBool,
    #[cfg(target_os = "macos")]
    read_interrupt_notification: Notify,
    #[cfg(target_os = "macos")]
    pending_open_interrupt: AtomicBool,
    #[cfg(target_os = "macos")]
    active_open_cancellation: StandardMutex<Option<Arc<RecoveryCancellation>>>,
    #[cfg(target_os = "macos")]
    cached_expected_serial_address: StandardMutex<Option<String>>,
    matched_identity: StandardMutex<MatchedBluetoothIdentity>,
}

#[uniffi::export(async_runtime = "tokio")]
impl BluetoothByteTransport {
    /// Make a closed connection. Nothing is opened yet.
    ///
    /// # Errors
    ///
    /// Returns [`BluetoothLinkError::InvalidAddress`] or
    /// [`BluetoothLinkError::InvalidExpectedUsbSerial`] if the target has the wrong
    /// form.
    #[uniffi::constructor]
    pub fn new(target: BluetoothLinkTarget) -> Result<Arc<Self>, BluetoothLinkError> {
        #[cfg(target_os = "macos")]
        let target = match target {
            BluetoothLinkTarget::ExactAddress { address } => {
                let canonical = canonicalize_bluetooth_address(&address)
                    .ok_or(BluetoothLinkError::InvalidAddress { address })?;
                ValidatedBluetoothLinkTarget::ExactAddress(canonical)
            }
            BluetoothLinkTarget::ExpectedUsbSerial { serial_number } => {
                let serial = SerialNumber::new(&serial_number).map_err(|error| {
                    BluetoothLinkError::InvalidExpectedUsbSerial {
                        detail: error.to_string(),
                    }
                })?;
                ValidatedBluetoothLinkTarget::ExpectedUsbSerial(serial)
            }
            BluetoothLinkTarget::ExactAddressExpectedUsbSerial {
                address,
                serial_number,
            } => {
                let canonical = canonicalize_bluetooth_address(&address)
                    .ok_or(BluetoothLinkError::InvalidAddress { address })?;
                let serial = SerialNumber::new(&serial_number).map_err(|error| {
                    BluetoothLinkError::InvalidExpectedUsbSerial {
                        detail: error.to_string(),
                    }
                })?;
                ValidatedBluetoothLinkTarget::ExactAddressExpectedUsbSerial {
                    address: canonical,
                    serial_number: serial,
                }
            }
        };

        #[cfg(not(target_os = "macos"))]
        validate_target_without_opening(target)?;

        Ok(Arc::new(Self {
            #[cfg(target_os = "macos")]
            target,
            #[cfg(target_os = "macos")]
            transport: Mutex::new(None),
            #[cfg(target_os = "macos")]
            read_interrupt_generation: AtomicU64::new(0),
            #[cfg(target_os = "macos")]
            pending_read_interrupt: AtomicBool::new(false),
            #[cfg(target_os = "macos")]
            read_interrupt_notification: Notify::new(),
            #[cfg(target_os = "macos")]
            pending_open_interrupt: AtomicBool::new(false),
            #[cfg(target_os = "macos")]
            active_open_cancellation: StandardMutex::new(None),
            #[cfg(target_os = "macos")]
            cached_expected_serial_address: StandardMutex::new(None),
            matched_identity: StandardMutex::new(MatchedBluetoothIdentity::default()),
        }))
    }

    /// Open the connection. Does nothing if it is open.
    ///
    /// With a serial number, packet mode of the radio is ended first, and the radio
    /// is asked for its number. Without one, the radio can be in any mode.
    ///
    /// # Errors
    ///
    /// Returns [`BluetoothLinkError::OpenInterrupted`] after
    /// [`Self::cancel_pending_open`], and otherwise what went wrong with the
    /// helper, the device or the serial number.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "UniFFI keeps byte-link opening asynchronous on every target, while unsupported platforms return immediately"
        )
    )]
    pub async fn open(&self) -> Result<(), BluetoothLinkError> {
        #[cfg(target_os = "macos")]
        {
            let mut slot = self.transport.lock().await;
            if slot.is_some() {
                return Ok(());
            }
            let active_open = self.begin_open_cancellation()?;
            self.replace_matched_identity(None, None)?;
            let cached_address = self.cached_expected_serial_address()?;
            let opened = open_native_transport(
                &self.target,
                cached_address.as_deref(),
                active_open.cancellation(),
            )
            .await?;
            let OpenedNativeBluetoothTransport {
                transport,
                exact_address,
            } = opened;
            let (opened_transport, matched_serial) =
                if let Some(expected) = self.target.expected_serial() {
                    let qualified = recover_and_qualify_serial_cancellable(
                        transport,
                        expected,
                        active_open.cancellation(),
                    )
                    .await?;
                    (
                        OpenBluetoothTransport::SerialQualified(qualified.transport),
                        Some(qualified.serial_number),
                    )
                } else {
                    (OpenBluetoothTransport::Raw(transport), None)
                };

            if active_open.cancellation().check().is_err() {
                return Err(BluetoothLinkError::OpenInterrupted);
            }
            if self.target.caches_resolved_address() {
                self.replace_cached_expected_serial_address(exact_address.clone())?;
            }
            self.replace_matched_identity(exact_address, matched_serial)?;
            *slot = Some(opened_transport);
            drop(slot);
            drop(active_open);
            Ok(())
        }

        #[cfg(not(target_os = "macos"))]
        {
            Err(BluetoothLinkError::UnsupportedPlatform)
        }
    }

    /// Send 1 to 4,096 bytes.
    ///
    /// The waiting read, or else the next one, ends with
    /// [`BluetoothLinkError::ReadInterrupted`]: read again.
    ///
    /// # Errors
    ///
    /// Returns [`BluetoothLinkError::InvalidTransferLength`],
    /// [`BluetoothLinkError::NotOpen`], or
    /// [`BluetoothLinkError::BluetoothUnavailable`] if the write failed.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "UniFFI keeps byte-link writes asynchronous on every target, while unsupported platforms return immediately"
        )
    )]
    pub async fn write(&self, bytes: Vec<u8>) -> Result<(), BluetoothLinkError> {
        validate_transfer_length(bytes.len())?;

        #[cfg(target_os = "macos")]
        {
            self.interrupt_pending_read();
            let mut slot = self.transport.lock().await;
            let transport = slot.as_mut().ok_or(BluetoothLinkError::NotOpen)?;
            let result = transport.write(&bytes).await.map_err(|error| {
                BluetoothLinkError::BluetoothUnavailable {
                    detail: format!(
                        "could not send to the radio: {}",
                        transport_error_detail(&error)
                    ),
                }
            });
            drop(slot);
            result
        }

        #[cfg(not(target_os = "macos"))]
        {
            drop(bytes);
            Err(BluetoothLinkError::UnsupportedPlatform)
        }
    }

    /// Wait for bytes and return at most `max_length` of them, which is 1 to 4,096.
    /// The result is never empty.
    ///
    /// # Errors
    ///
    /// Returns [`BluetoothLinkError::InvalidTransferLength`],
    /// [`BluetoothLinkError::NotOpen`], [`BluetoothLinkError::ReadInterrupted`], or
    /// [`BluetoothLinkError::BluetoothUnavailable`] if the connection has ended or
    /// the read failed.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "UniFFI keeps byte-link reads asynchronous on every target, while unsupported platforms return immediately"
        )
    )]
    pub async fn read(&self, max_length: u32) -> Result<Vec<u8>, BluetoothLinkError> {
        validate_transfer_length_u32(max_length)?;

        #[cfg(target_os = "macos")]
        {
            if self.consume_pending_read_interrupt() {
                return Err(BluetoothLinkError::ReadInterrupted);
            }
            let generation = self.read_interrupt_generation.load(Ordering::Acquire);
            if self.consume_pending_read_interrupt() {
                return Err(BluetoothLinkError::ReadInterrupted);
            }
            let mut slot = self.transport.lock().await;
            let transport = slot.as_mut().ok_or(BluetoothLinkError::NotOpen)?;
            let length = usize::try_from(max_length).map_err(|error| {
                BluetoothLinkError::StateUnavailable {
                    detail: error.to_string(),
                }
            })?;
            let mut bytes = vec![0_u8; length];
            let count = tokio::select! {
                biased;
                () = self.wait_for_read_interrupt(generation) => {
                    let _consumed = self.consume_pending_read_interrupt();
                    Err(BluetoothLinkError::ReadInterrupted)
                }
                result = transport.read(&mut bytes) => {
                    result.map_err(|error| BluetoothLinkError::BluetoothUnavailable {
                        detail: format!(
                            "could not read from the radio: {}",
                            transport_error_detail(&error)
                        ),
                    })
                }
            }?;
            bytes.truncate(count);
            drop(slot);
            Ok(bytes)
        }

        #[cfg(not(target_os = "macos"))]
        {
            Err(BluetoothLinkError::UnsupportedPlatform)
        }
    }

    /// Close the connection. Does nothing if it is closed.
    ///
    /// The waiting read, or else the first one after the next open, ends with
    /// [`BluetoothLinkError::ReadInterrupted`]: read again.
    ///
    /// # Errors
    ///
    /// Returns [`BluetoothLinkError::BluetoothUnavailable`] if closing failed.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "UniFFI keeps byte-link closure asynchronous on every target, while unsupported platforms only clear local state"
        )
    )]
    pub async fn close(&self) -> Result<(), BluetoothLinkError> {
        #[cfg(target_os = "macos")]
        {
            self.interrupt_pending_read();
            let mut slot = self.transport.lock().await;
            let result = if let Some(transport) = slot.as_mut() {
                transport
                    .close()
                    .await
                    .map_err(|error| BluetoothLinkError::BluetoothUnavailable {
                        detail: format!(
                            "could not close the connection: {}",
                            transport_error_detail(&error)
                        ),
                    })
            } else {
                Ok(())
            };
            *slot = None;
            drop(slot);
            self.pending_open_interrupt.store(false, Ordering::Release);
            self.replace_matched_identity(None, None)?;
            result
        }

        #[cfg(not(target_os = "macos"))]
        {
            self.replace_matched_identity(None, None)
        }
    }

    /// Close the connection if it is open, and open the same target again.
    ///
    /// # Errors
    ///
    /// As [`Self::close`] and [`Self::open`].
    pub async fn reopen(&self) -> Result<(), BluetoothLinkError> {
        self.close().await?;
        self.open().await
    }

    /// Do nothing: Bluetooth has no speed to set.
    pub fn set_baud_rate(&self, baud: u32) {
        accept_fixed_rfcomm_baud(baud);
    }

    /// End the waiting read, or else the next one, with
    /// [`BluetoothLinkError::ReadInterrupted`]. The connection stays open.
    ///
    /// Call this when the Swift task of a read is cancelled: that alone does not
    /// end the read.
    pub fn cancel_pending_read(&self) {
        #[cfg(target_os = "macos")]
        self.interrupt_pending_read();
    }

    /// End the opening that runs with [`BluetoothLinkError::OpenInterrupted`].
    ///
    /// If none runs, the next one ends so, unless [`Self::close`] is called before.
    pub fn cancel_pending_open(&self) {
        #[cfg(target_os = "macos")]
        self.interrupt_pending_open();
    }

    /// Return the serial number that the radio told when it was opened.
    ///
    /// `None` if the connection is closed or its target has no serial number.
    ///
    /// # Errors
    ///
    /// Returns [`BluetoothLinkError::StateUnavailable`] after a panic.
    pub fn matched_cat_serial(&self) -> Result<Option<String>, BluetoothLinkError> {
        self.matched_identity
            .lock()
            .map(|identity| identity.serial_number.clone())
            .map_err(|error| BluetoothLinkError::StateUnavailable {
                detail: error.to_string(),
            })
    }

    /// Return the address of the open device, in upper case with `-`. `None` if the
    /// connection is closed.
    ///
    /// # Errors
    ///
    /// Returns [`BluetoothLinkError::StateUnavailable`] after a panic.
    pub fn matched_address(&self) -> Result<Option<String>, BluetoothLinkError> {
        self.matched_identity
            .lock()
            .map(|identity| identity.address.clone())
            .map_err(|error| BluetoothLinkError::StateUnavailable {
                detail: error.to_string(),
            })
    }
}

impl BluetoothByteTransport {
    #[cfg(target_os = "macos")]
    fn interrupt_pending_open(&self) {
        self.pending_open_interrupt.store(true, Ordering::Release);
        let active = match self.active_open_cancellation.lock() {
            Ok(slot) => slot.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        if let Some(cancellation) = active {
            cancellation.request();
            self.pending_open_interrupt.store(false, Ordering::Release);
        }
    }

    #[cfg(target_os = "macos")]
    fn begin_open_cancellation(&self) -> Result<ActiveOpenCancellation<'_>, BluetoothLinkError> {
        if self.pending_open_interrupt.swap(false, Ordering::AcqRel) {
            return Err(BluetoothLinkError::OpenInterrupted);
        }
        let cancellation = Arc::new(RecoveryCancellation::default());
        match self.active_open_cancellation.lock() {
            Ok(mut slot) => *slot = Some(Arc::clone(&cancellation)),
            Err(poisoned) => *poisoned.into_inner() = Some(Arc::clone(&cancellation)),
        }
        if self.pending_open_interrupt.swap(false, Ordering::AcqRel) {
            cancellation.request();
            self.clear_active_open_cancellation(&cancellation);
            return Err(BluetoothLinkError::OpenInterrupted);
        }
        Ok(ActiveOpenCancellation {
            owner: self,
            cancellation,
        })
    }

    #[cfg(target_os = "macos")]
    fn clear_active_open_cancellation(&self, cancellation: &Arc<RecoveryCancellation>) {
        let mut slot = match self.active_open_cancellation.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        if slot
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, cancellation))
        {
            *slot = None;
        }
    }

    #[cfg(target_os = "macos")]
    fn interrupt_pending_read(&self) {
        self.pending_read_interrupt.store(true, Ordering::Release);
        let _previous_generation = self
            .read_interrupt_generation
            .fetch_add(1, Ordering::AcqRel);
        self.read_interrupt_notification.notify_one();
    }

    #[cfg(target_os = "macos")]
    fn consume_pending_read_interrupt(&self) -> bool {
        self.pending_read_interrupt.swap(false, Ordering::AcqRel)
    }

    #[cfg(target_os = "macos")]
    async fn wait_for_read_interrupt(&self, generation: u64) {
        loop {
            if self.read_interrupt_generation.load(Ordering::Acquire) != generation {
                return;
            }
            self.read_interrupt_notification.notified().await;
        }
    }

    fn replace_matched_identity(
        &self,
        address: Option<String>,
        serial_number: Option<String>,
    ) -> Result<(), BluetoothLinkError> {
        let mut matched =
            self.matched_identity
                .lock()
                .map_err(|error| BluetoothLinkError::StateUnavailable {
                    detail: error.to_string(),
                })?;
        *matched = MatchedBluetoothIdentity {
            address,
            serial_number,
        };
        drop(matched);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn cached_expected_serial_address(&self) -> Result<Option<String>, BluetoothLinkError> {
        self.cached_expected_serial_address
            .lock()
            .map(|address| address.clone())
            .map_err(|error| BluetoothLinkError::StateUnavailable {
                detail: error.to_string(),
            })
    }

    #[cfg(target_os = "macos")]
    fn replace_cached_expected_serial_address(
        &self,
        address: Option<String>,
    ) -> Result<(), BluetoothLinkError> {
        let mut cached = self
            .cached_expected_serial_address
            .lock()
            .map_err(|error| BluetoothLinkError::StateUnavailable {
                detail: error.to_string(),
            })?;
        *cached = address;
        drop(cached);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
struct ActiveOpenCancellation<'transport> {
    owner: &'transport BluetoothByteTransport,
    cancellation: Arc<RecoveryCancellation>,
}

#[cfg(target_os = "macos")]
impl ActiveOpenCancellation<'_> {
    fn cancellation(&self) -> &RecoveryCancellation {
        &self.cancellation
    }
}

#[cfg(target_os = "macos")]
impl Drop for ActiveOpenCancellation<'_> {
    fn drop(&mut self) {
        self.owner
            .clear_active_open_cancellation(&self.cancellation);
    }
}

#[cfg(target_os = "macos")]
impl ValidatedBluetoothLinkTarget {
    fn expected_serial(&self) -> Option<&SerialNumber> {
        match self {
            Self::ExactAddress(_address) => None,
            Self::ExpectedUsbSerial(serial_number)
            | Self::ExactAddressExpectedUsbSerial { serial_number, .. } => Some(serial_number),
        }
    }

    const fn caches_resolved_address(&self) -> bool {
        matches!(self, Self::ExpectedUsbSerial(_serial_number))
    }
}

#[cfg(not(target_os = "macos"))]
fn validate_target_without_opening(target: BluetoothLinkTarget) -> Result<(), BluetoothLinkError> {
    match target {
        BluetoothLinkTarget::ExactAddress { address } => {
            if canonicalize_bluetooth_address(&address).is_some() {
                Ok(())
            } else {
                Err(BluetoothLinkError::InvalidAddress { address })
            }
        }
        BluetoothLinkTarget::ExpectedUsbSerial { serial_number } => {
            SerialNumber::new(&serial_number)
                .map(|_serial| ())
                .map_err(|error| BluetoothLinkError::InvalidExpectedUsbSerial {
                    detail: error.to_string(),
                })
        }
        BluetoothLinkTarget::ExactAddressExpectedUsbSerial {
            address,
            serial_number,
        } => {
            if canonicalize_bluetooth_address(&address).is_none() {
                return Err(BluetoothLinkError::InvalidAddress { address });
            }
            SerialNumber::new(&serial_number)
                .map(|_serial| ())
                .map_err(|error| BluetoothLinkError::InvalidExpectedUsbSerial {
                    detail: error.to_string(),
                })
        }
    }
}

/// List the devices that are paired with the Mac. No device is asked anything.
///
/// # Errors
///
/// Returns [`BluetoothLinkError::UnsupportedPlatform`] on other systems, and
/// [`BluetoothLinkError::BluetoothUnavailable`] if the helper is missing or
/// failed.
#[uniffi::export(async_runtime = "tokio")]
pub async fn discover_paired_bluetooth_devices()
-> Result<BluetoothDeviceDiscovery, BluetoothLinkError> {
    #[cfg(target_os = "macos")]
    {
        let helper = bundled_bluetooth_helper_executable().map_err(map_recovery_open_error)?;
        let native = enumerate_paired_bluetooth_devices(helper)
            .await
            .map_err(map_recovery_open_error)?;
        bluetooth_device_discovery_from_native(&native)
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err(BluetoothLinkError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "macos")]
fn bluetooth_device_discovery_from_native(
    native: &[PairedBluetoothDevice],
) -> Result<BluetoothDeviceDiscovery, BluetoothLinkError> {
    let mut devices = native
        .iter()
        .map(|device| BluetoothPairedDevice {
            address: device.address().as_str().to_owned(),
            display_name: device.display_name().to_owned(),
        })
        .collect::<Vec<_>>();
    devices.sort_by(|left, right| {
        left.display_name
            .to_lowercase()
            .cmp(&right.display_name.to_lowercase())
            .then_with(|| left.address.cmp(&right.address))
    });
    let mut addresses = devices
        .iter()
        .map(|device| device.address.as_str())
        .collect::<Vec<_>>();
    addresses.sort_unstable();
    if addresses
        .windows(2)
        .any(|pair| matches!(pair, [left, right] if left == right))
    {
        return Err(BluetoothLinkError::BluetoothUnavailable {
            detail: "two paired devices have the same address".to_owned(),
        });
    }
    Ok(BluetoothDeviceDiscovery { devices })
}

fn validate_transfer_length(length: usize) -> Result<(), BluetoothLinkError> {
    let requested = u32::try_from(length).unwrap_or(u32::MAX);
    validate_transfer_length_u32(requested)
}

const fn accept_fixed_rfcomm_baud(_baud: u32) {}

const fn validate_transfer_length_u32(length: u32) -> Result<(), BluetoothLinkError> {
    if length == 0 || length > MAXIMUM_BLUETOOTH_TRANSFER_BYTES {
        Err(BluetoothLinkError::InvalidTransferLength {
            requested: length,
            maximum: MAXIMUM_BLUETOOTH_TRANSFER_BYTES,
        })
    } else {
        Ok(())
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
struct OpenedNativeBluetoothTransport {
    transport: BluetoothTransport,
    exact_address: Option<String>,
}

#[cfg(target_os = "macos")]
async fn open_native_transport(
    target: &ValidatedBluetoothLinkTarget,
    cached_expected_serial_address: Option<&str>,
    cancellation: &RecoveryCancellation,
) -> Result<OpenedNativeBluetoothTransport, BluetoothLinkError> {
    let helper = bundled_bluetooth_helper_executable().map_err(map_recovery_open_error)?;
    match target {
        ValidatedBluetoothLinkTarget::ExactAddress(address)
        | ValidatedBluetoothLinkTarget::ExactAddressExpectedUsbSerial { address, .. } => {
            let transport = open_exact_address_transport(address, helper, cancellation).await?;
            Ok(OpenedNativeBluetoothTransport {
                transport,
                exact_address: Some(address.clone()),
            })
        }
        ValidatedBluetoothLinkTarget::ExpectedUsbSerial(expected) => {
            if let Some(address) = cached_expected_serial_address {
                let transport = open_exact_address_transport(address, helper, cancellation).await?;
                return Ok(OpenedNativeBluetoothTransport {
                    transport,
                    exact_address: Some(address.to_owned()),
                });
            }
            let selection = open_selected_bluetooth_transport(helper, None, expected, cancellation)
                .await
                .map_err(map_recovery_open_error)?;
            Ok(OpenedNativeBluetoothTransport {
                transport: selection.transport,
                exact_address: selection.exact_address,
            })
        }
    }
}

#[cfg(target_os = "macos")]
async fn open_exact_address_transport(
    address: &str,
    helper: std::path::PathBuf,
    cancellation: &RecoveryCancellation,
) -> Result<BluetoothTransport, BluetoothLinkError> {
    cancellation
        .check()
        .map_err(|_cancelled| BluetoothLinkError::OpenInterrupted)?;
    let address = address.to_owned();
    let open_cancellation = cancellation.bluetooth_open_cancellation();
    tokio::task::spawn_blocking(move || {
        BluetoothTransport::open_with_helper_executable_cancellable(
            Some(&address),
            helper,
            &open_cancellation,
        )
    })
    .await
    .map_err(|error| BluetoothLinkError::BluetoothUnavailable {
        detail: format!("the task that opens the connection failed: {error}"),
    })?
    .map_err(map_open_transport_error)
}

#[cfg(target_os = "macos")]
fn map_open_transport_error(error: TransportError) -> BluetoothLinkError {
    match error {
        TransportError::BluetoothOpenInterrupted => BluetoothLinkError::OpenInterrupted,
        other => BluetoothLinkError::BluetoothUnavailable {
            detail: transport_error_detail(&other),
        },
    }
}

#[cfg(target_os = "macos")]
fn map_recovery_open_error(error: DvGatewayRecoveryError) -> BluetoothLinkError {
    match error {
        DvGatewayRecoveryError::Cancelled => BluetoothLinkError::OpenInterrupted,
        DvGatewayRecoveryError::BluetoothUnavailable { detail } => {
            BluetoothLinkError::BluetoothUnavailable { detail }
        }
        other => BluetoothLinkError::BluetoothUnavailable {
            detail: other.to_string(),
        },
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
struct QualifiedBluetoothTransport<T: Transport> {
    transport: RawProtocolSession<T>,
    serial_number: String,
}

#[cfg(target_os = "macos")]
async fn recover_and_qualify_serial_cancellable<T: Transport>(
    transport: T,
    expected: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<QualifiedBluetoothTransport<T>, BluetoothLinkError> {
    let qualification = recover_and_qualify_serial(transport, expected);
    tokio::pin!(qualification);
    tokio::select! {
        biased;
        () = cancellation.cancelled() => Err(BluetoothLinkError::OpenInterrupted),
        result = &mut qualification => result,
    }
}

#[cfg(target_os = "macos")]
async fn recover_and_qualify_serial<T: Transport>(
    transport: T,
    expected: &SerialNumber,
) -> Result<QualifiedBluetoothTransport<T>, BluetoothLinkError> {
    let mut radio = Radio::connect_with_tnc_exit(transport)
        .await
        .map_err(|error| BluetoothLinkError::CatIdentityUnavailable {
            detail: error.to_string(),
        })?;
    let actual = match radio.get_serial_information().await {
        Ok(information) => information.into_parts().0,
        Err(error) => {
            drop(radio.disconnect().await);
            return Err(BluetoothLinkError::CatIdentityUnavailable {
                detail: error.to_string(),
            });
        }
    };
    if &actual != expected {
        drop(radio.disconnect().await);
        return Err(BluetoothLinkError::SerialMismatch {
            expected: expected.to_string(),
            actual: actual.to_string(),
        });
    }
    let transport = match radio.into_raw_protocol_session() {
        Ok(transport) => transport,
        Err(failure) => {
            let (radio, error) = failure.into_parts();
            drop(radio.disconnect().await);
            return Err(BluetoothLinkError::CatIdentityUnavailable {
                detail: format!("the answer of the radio did not end cleanly: {error}"),
            });
        }
    };
    Ok(QualifiedBluetoothTransport {
        transport,
        serial_number: actual.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn an_address_has_one_kind_of_separator() {
        assert!(is_exact_bluetooth_address("00-1A-7D-DA-71-13"));
        assert!(is_exact_bluetooth_address("00:1a:7d:da:71:13"));
        assert!(!is_exact_bluetooth_address("TH-D75"));
        assert!(!is_exact_bluetooth_address("00-1A:7D-DA-71-13"));
        assert!(!is_exact_bluetooth_address("00-1A-7D-DA-71-ZZ"));
    }

    #[test]
    fn an_address_becomes_upper_case_with_hyphens() {
        assert_eq!(
            canonicalize_bluetooth_address("02:a1:b2:c3:d4:e5").as_deref(),
            Some("02-A1-B2-C3-D4-E5")
        );
        assert_eq!(
            canonicalize_bluetooth_address("02-a1-b2-c3-d4-e5").as_deref(),
            Some("02-A1-B2-C3-D4-E5")
        );
        assert_eq!(canonicalize_bluetooth_address("TH-D75"), None);
    }

    #[test]
    fn the_form_of_a_target_is_checked() -> TestResult {
        let exact = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "00-1A-7D-DA-71-13".to_owned(),
        })?;
        assert_eq!(exact.matched_cat_serial()?, None);

        let expected = BluetoothByteTransport::new(BluetoothLinkTarget::ExpectedUsbSerial {
            serial_number: "SYN00001".to_owned(),
        })?;
        assert_eq!(expected.matched_cat_serial()?, None);

        let resolved =
            BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddressExpectedUsbSerial {
                address: "02:a1:b2:c3:d4:e5".to_owned(),
                serial_number: "SYN00001".to_owned(),
            })?;
        assert_eq!(resolved.matched_address()?, None);

        let invalid = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "TH-D75".to_owned(),
        });
        assert!(matches!(
            invalid,
            Err(BluetoothLinkError::InvalidAddress { .. })
        ));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_failed_search_tells_its_reason_once() {
        for (error, expected) in [
            (
                DvGatewayRecoveryError::Cancelled,
                BluetoothLinkError::OpenInterrupted,
            ),
            (
                DvGatewayRecoveryError::BluetoothUnavailable {
                    detail: "no device is paired".to_owned(),
                },
                BluetoothLinkError::BluetoothUnavailable {
                    detail: "no device is paired".to_owned(),
                },
            ),
            (
                DvGatewayRecoveryError::BluetoothIdentityUnavailable {
                    detail: "no paired device answered".to_owned(),
                },
                BluetoothLinkError::BluetoothUnavailable {
                    detail: "could not find the radio: no paired device answered".to_owned(),
                },
            ),
        ] {
            assert_eq!(map_recovery_open_error(error), expected, "the reason");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_address_is_stored_in_upper_case_with_hyphens() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "02:a1:b2:c3:d4:e5".to_owned(),
        })?;
        let ValidatedBluetoothLinkTarget::ExactAddress(address) = &link.target else {
            return Err("constructor did not retain an exact-address target".into());
        };
        assert_eq!(address, "02-A1-B2-C3-D4-E5");

        let resolved =
            BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddressExpectedUsbSerial {
                address: "02:a1:b2:c3:d4:e5".to_owned(),
                serial_number: "SYN00001".to_owned(),
            })?;
        let ValidatedBluetoothLinkTarget::ExactAddressExpectedUsbSerial {
            address,
            serial_number,
        } = &resolved.target
        else {
            return Err("constructor did not retain an address-and-serial target".into());
        };
        assert_eq!(address, "02-A1-B2-C3-D4-E5");
        assert_eq!(serial_number.as_str(), "SYN00001");
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_target_without_a_serial_number_skips_the_check() -> TestResult {
        let exact = ValidatedBluetoothLinkTarget::ExactAddress("00-1A-7D-DA-71-13".to_owned());
        assert_eq!(exact.expected_serial(), None);

        let expected = SerialNumber::new("SYN00001")?;
        let serial_target = ValidatedBluetoothLinkTarget::ExpectedUsbSerial(expected.clone());
        assert_eq!(serial_target.expected_serial(), Some(&expected));

        let resolved = ValidatedBluetoothLinkTarget::ExactAddressExpectedUsbSerial {
            address: "02-A1-B2-C3-D4-E5".to_owned(),
            serial_number: expected.clone(),
        };
        assert_eq!(resolved.expected_serial(), Some(&expected));
        Ok(())
    }

    #[test]
    fn empty_and_too_long_transfers_are_refused() {
        assert!(matches!(
            validate_transfer_length_u32(0),
            Err(BluetoothLinkError::InvalidTransferLength { .. })
        ));
        assert!(validate_transfer_length_u32(1).is_ok());
        assert!(validate_transfer_length_u32(MAXIMUM_BLUETOOTH_TRANSFER_BYTES).is_ok());
        assert!(matches!(
            validate_transfer_length_u32(MAXIMUM_BLUETOOTH_TRANSFER_BYTES + 1),
            Err(BluetoothLinkError::InvalidTransferLength { .. })
        ));
    }

    #[tokio::test]
    async fn setting_the_speed_does_nothing() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "00-1A-7D-DA-71-13".to_owned(),
        })?;
        link.set_baud_rate(9_600);
        link.set_baud_rate(115_200);
        assert_eq!(link.matched_cat_serial()?, None);
        link.close().await?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_interruption_before_the_wait_is_not_lost() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "00-1A-7D-DA-71-13".to_owned(),
        })?;
        let generation = link.read_interrupt_generation.load(Ordering::Acquire);

        link.cancel_pending_read();
        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            link.wait_for_read_interrupt(generation),
        )
        .await
        .map_err(|_elapsed| "read interrupt notification was lost")?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_interruption_wakes_a_read_that_waits() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "00-1A-7D-DA-71-13".to_owned(),
        })?;
        let generation = link.read_interrupt_generation.load(Ordering::Acquire);
        let waiting = link.wait_for_read_interrupt(generation);
        tokio::pin!(waiting);
        tokio::select! {
            biased;
            () = &mut waiting => return Err("the read did not wait".into()),
            () = std::future::ready(()) => {}
        }

        link.cancel_pending_read();
        tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
            .await
            .map_err(|_elapsed| "the read still waits")?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_cancellation_without_a_read_ends_the_next_one() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "00-1A-7D-DA-71-13".to_owned(),
        })?;

        link.cancel_pending_read();
        assert_eq!(link.read(1).await, Err(BluetoothLinkError::ReadInterrupted));
        assert_eq!(link.read(1).await, Err(BluetoothLinkError::NotOpen));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_cancellation_without_an_open_ends_the_next_one() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "02-A1-B2-C3-D4-E5".to_owned(),
        })?;

        link.cancel_pending_open();
        assert_eq!(link.open().await, Err(BluetoothLinkError::OpenInterrupted));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn close_forgets_a_cancellation_of_an_open() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExactAddress {
            address: "02-A1-B2-C3-D4-E5".to_owned(),
        })?;

        link.cancel_pending_open();
        link.close().await?;
        let registration = link.begin_open_cancellation()?;
        assert!(registration.cancellation().check().is_ok());
        drop(registration);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn after_close_only_the_address_for_the_next_open_is_kept() -> TestResult {
        let link = BluetoothByteTransport::new(BluetoothLinkTarget::ExpectedUsbSerial {
            serial_number: "SYN00001".to_owned(),
        })?;
        link.replace_cached_expected_serial_address(Some("02-A1-B2-C3-D4-E5".to_owned()))?;
        link.replace_matched_identity(
            Some("02-A1-B2-C3-D4-E5".to_owned()),
            Some("SYN00001".to_owned()),
        )?;

        link.close().await?;

        assert_eq!(link.matched_address()?, None);
        assert_eq!(link.matched_cat_serial()?, None);
        assert_eq!(
            link.cached_expected_serial_address()?.as_deref(),
            Some("02-A1-B2-C3-D4-E5")
        );
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_serial_number_is_read_after_leaving_kiss() -> TestResult {
        let mut transport = serial_qualification_transport(b"\xC0\x00\xC0", "SYN00001");
        transport.expect(b"raw probe", b"raw reply");
        let expected = SerialNumber::new("SYN00001")?;

        let mut qualified = recover_and_qualify_serial(transport, &expected).await?;
        qualified.transport.write(b"raw probe").await?;
        let mut buffer = [0_u8; 16];
        let count = qualified.transport.read(&mut buffer).await?;

        assert_eq!(qualified.serial_number, "SYN00001");
        assert_eq!(buffer.get(..count), Some(b"raw reply".as_slice()));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_serial_number_is_read_after_leaving_mmdvm() -> TestResult {
        let transport = serial_qualification_transport(&[0xE0, 0x03, 0x00], "SYN00001");
        let expected = SerialNumber::new("SYN00001")?;

        let qualified = recover_and_qualify_serial(transport, &expected).await?;

        assert_eq!(qualified.serial_number, "SYN00001");
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn another_serial_number_is_refused() -> TestResult {
        let transport = serial_qualification_transport(b"TN 0,0\r", "SYN00002");
        let expected = SerialNumber::new("SYN00001")?;

        let Err(error) = recover_and_qualify_serial(transport, &expected).await else {
            return Err("a different physical radio passed serial qualification".into());
        };
        assert!(matches!(
            error,
            BluetoothLinkError::SerialMismatch { expected, actual }
                if expected == "SYN00001" && actual == "SYN00002"
        ));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_cancellation_ends_the_check_of_the_serial_number_at_once() -> TestResult {
        let transport = serial_qualification_transport(b"TN 0,0\r", "SYN00001");
        let expected = SerialNumber::new("SYN00001")?;
        let cancellation = Arc::new(RecoveryCancellation::default());
        let requester = Arc::clone(&cancellation);
        let cancel = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            requester.request();
        });

        let started = std::time::Instant::now();
        let result =
            recover_and_qualify_serial_cancellable(transport, &expected, cancellation.as_ref())
                .await;
        cancel.await?;

        assert!(matches!(result, Err(BluetoothLinkError::OpenInterrupted)));
        assert!(
            started.elapsed() < std::time::Duration::from_millis(250),
            "cancellation waited for the end of KISS mode instead of dropping its owned transport"
        );
        Ok(())
    }

    /// A radio that takes commands after the end of KISS mode. `residue` comes
    /// after its answer.
    #[cfg(target_os = "macos")]
    fn serial_qualification_transport(
        residue: &[u8],
        serial_number: &str,
    ) -> kenwood_transport::MockTransport {
        use kenwood_transport::MockTransport;

        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"N\r");
        transport.expect(&[0xC0, 0xFF, 0xC0], b"");
        transport.expect_reads(b"TN\r", [b"TN 0,0\r".to_vec(), residue.to_vec()]);
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"AE\r", format!("AE {serial_number},K01\r").as_bytes());
        transport.pend_when_empty();
        transport
    }
}
