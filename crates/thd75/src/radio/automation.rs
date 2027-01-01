//! Takes pictures of the screen and presses keys, on a radio with the firmware
//! `1.03.AZM`.
//!
//! This modified firmware has extra commands for both.
//! [`Radio::open_automation_session`] checks that the radio has them and
//! returns an [`AutomationSession`], which borrows the radio until you drop it.
//!
//! Save a picture of the screen:
//!
//! ```rust,no_run
//! use kenwood_thd75::{Radio, SerialTransport};
//!
//! async fn save_screen(
//!     radio: &mut Radio<SerialTransport>,
//! ) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut session = radio.open_automation_session().await?;
//!     let capture = session.capture_screen().await?;
//!     std::fs::write("screen.bmp", capture.frame().to_capture().to_bmp())?;
//!     Ok(())
//! }
//! ```
//!
//! # Press keys
//!
//! [`AutomationSession::tap_key`] presses a key whatever the screen shows.
//! [`AutomationSession::guarded_tap_key`] takes a capture as well, and the
//! radio presses the key only if its screen still has the same pixels. This way
//! a key cannot land on another screen than the one you looked at:
//!
//! ```rust,no_run
//! use kenwood_thd75::SerialTransport;
//! use kenwood_thd75::radio::automation::{
//!     AutomationSession, FrontPanelKey, GuardedKeyOutcomeKind,
//! };
//!
//! async fn move_down(
//!     session: &mut AutomationSession<'_, SerialTransport>,
//! ) -> Result<(), Box<dyn std::error::Error>> {
//!     let menu = session.capture_screen().await?;
//!     // Check here that `menu` is the screen that you expect.
//!     let outcome = session.guarded_tap_key(&menu, FrontPanelKey::Down).await?;
//!     if outcome.kind() != GuardedKeyOutcomeKind::Dispatched {
//!         return Err("the screen has changed".into());
//!     }
//!     Ok(())
//! }
//! ```
//!
//! A capture serves for one guarded call, within [`GUARDED_SNAPSHOT_MAX_AGE`].
//! The reply to a key says that the radio took it, not what it did. Capture the
//! screen again to see that. On macOS, `ScreenFrame::recognize_text` reads the
//! text of a capture.
//!
//! # Open a menu by its number
//!
//! [`AutomationSession::guarded_decimal_route`] enters three digits with one
//! command. The radio compares its screen before the first digit only, because
//! that digit changes the screen. The digits follow each other without a pause.
//! Before you rely on this, try it once on your radio with the harmless number
//! 991, which opens the page `Version`.
//!
//! # When something fails
//!
//! A timeout, an unexpected reply or a dropped future ends the session:
//! [`AutomationSession::is_valid`] is then false, and the radio takes no other
//! command until [`Radio::recover_cat`] succeeds. A key may still be down, so
//! look at the radio before you send more.

use std::time::Duration;

use crate::error::{Error, ValidationError};
use crate::screen::{SCREEN_BYTES, ScreenFrame};
use crate::types::{
    Frequency, MemoryReadOffset, ReadLen, SerialNumber, TncDataBand, TncState, UsbAudioOutput,
};
use kenwood_transport::Transport;

use super::{
    Radio,
    if_tap::{IfTapConfig, IfTapEnterError, IfTapRestoreReport, IfTapSavedState, IfTapSession},
};

#[path = "automation_runtime.rs"]
mod automation_runtime;

const EXPECTED_FIRMWARE_FRAME: &[u8] = b"FV 1.03.AZM\r";
const ABI_QUERY: &[u8] = b"GM A000000\r";
const ABI_REPLY: &[u8] = b"GM A00000044373541037F1802\r";
const CROSSING_READ: &[u8] = b"GM FFFFFF,02\r";
const CROSSING_REFUSAL: &[u8] = b"N\r";

const AUTOMATION_MAGIC: u32 = 0x4135_3744;
const AUTOMATION_MAX_KEY: u8 = 0x18;
const AUTOMATION_MAX_PHASE: u8 = 2;
const PIXEL_FORMAT_RGB565LE: u32 = 0x3536_3552;
const FRAME_WIDTH: u32 = 240;
const FRAME_HEIGHT: u32 = 180;
const FRAME_STRIDE: u32 = 480;

const METADATA_OFFSET: u32 = 0xF0_0000;
const METADATA_LENGTH: u32 = 0x100;
const PIXEL_OFFSET: u32 = 0xF0_0100;
const PIXEL_LENGTH: u32 = 0x1_5180;
const RAW_APERTURE_END: u32 = 0xF1_5280;
const RLE_OFFSET: u32 = 0xF1_5300;
const RLE_APERTURE_END: u32 = 0xF2_A480;
const RLE_MAGIC: u32 = 0x3345_4C52;
const RLE_RELATIVE_OFFSET: u32 = 0x1_5300;

const FRAMEBUFFER_ADDRESS: u32 = 0xC234_9A40;
const SNAPSHOT_ADDRESS: u32 = 0xC01A_0100;
const MAX_CAPTURE_ATTEMPTS: u32 = 3;
const MAX_HOST_CAPTURE_ATTEMPTS: u8 = 3;
const TAP_HOLD: Duration = Duration::from_millis(40);
const CAPTURE_RETRY_DELAY: Duration = Duration::from_millis(40);
const NAVIGATION_SETTLE: Duration = Duration::from_millis(140);
/// How long a capture serves for guarded keys: 5 seconds after
/// [`AutomationSession::capture_screen`] returned it.
pub const GUARDED_SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(5);
/// Time limit for the key commands of one guarded call: 1.5 seconds.
///
/// A press without a reply within this time ends the session. A key whose press
/// got a reply is always released, even after the limit.
pub const GUARDED_ROUTE_MAX_DURATION: Duration = Duration::from_millis(1_500);
/// Most keys in one call of [`AutomationSession::guarded_tap_keys`].
pub const GUARDED_INPUT_MAX_TAPS: usize = 3;

const COMMAND_SNAPSHOT: u32 = 1;
const COMMAND_KEY: u32 = 2;
const COMMAND_GUARDED_KEY: u32 = 3;
const COMMAND_GUARDED_DECIMAL_ROUTE: u32 = 4;
const RESULT_OK: u32 = 0;
const RESULT_UNSTABLE: u32 = 1;
const RESULT_CONTEXT_CHANGED: u32 = 2;

const DISPATCH_ATTESTATION_OFFSET: u32 = 0x02_E2C8;
const DISPATCH_ATTESTATION: &[u8] = &[0x01, 0xEC, 0x02, 0xC0, 0x47, 0x4D, 0x00, 0x00];
const ADAPTER_ATTESTATION_OFFSET: u32 = 0x02_EC00;
const ADAPTER_ATTESTATION: &[u8] = &[
    0x10, 0xB5, 0x14, 0x00, 0x6E, 0xF1, 0x3C, 0xFB, 0x02, 0x20, 0x20, 0x70, 0x10, 0xBD,
];
const BOUND_ATTESTATION_OFFSET: u32 = 0x06_F85C;
const BOUND_ATTESTATION: &[u8] = &[0x80, 0x26, 0x76, 0x04];
const READ_HOOK_ATTESTATION_OFFSET: u32 = 0x06_F8A0;
const READ_HOOK_ATTESTATION: &[u8] = &[
    0xC0, 0x26, 0x36, 0x06, 0x01, 0x99, 0x89, 0x19, 0x02, 0xA8, 0x00, 0x9A, 0x2D, 0xF1, 0x1F, 0xFF,
];
const AUTOMATION_RUNTIME_OFFSET: u32 = 0x19_D280;
const AUTOMATION_RUNTIME: &[u8] = automation_runtime::BYTES;

/// Version of the added screen and key commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AutomationAbi {
    version: u8,
    features: u8,
    max_key: u8,
    max_phase: u8,
}

impl AutomationAbi {
    /// The version that this library works with: revision 3, features `0x7F`, keys
    /// `0x00` to `0x18`, phases 0 to 2.
    pub const SUPPORTED: Self = Self {
        version: 3,
        features: 0x7F,
        max_key: AUTOMATION_MAX_KEY,
        max_phase: AUTOMATION_MAX_PHASE,
    };

    /// Revision of the commands.
    #[must_use]
    pub const fn version(self) -> u8 {
        self.version
    }
    /// One bit per function that the firmware has.
    #[must_use]
    pub const fn features(self) -> u8 {
        self.features
    }
    /// Highest key number.
    #[must_use]
    pub const fn max_key(self) -> u8 {
        self.max_key
    }
    /// Highest phase number.
    #[must_use]
    pub const fn max_phase(self) -> u8 {
        self.max_phase
    }
}

const EXPECTED_ABI: AutomationAbi = AutomationAbi::SUPPORTED;

/// A key of the radio or of a microphone, with its number in the key command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FrontPanelKey {
    /// `[MODE]` (`0x00`).
    Mode = 0x00,
    /// `[MENU]` (`0x01`).
    Menu = 0x01,
    /// `[A/B]` (`0x02`).
    Ab = 0x02,
    /// `[F]` function key (`0x03`).
    Function = 0x03,
    /// `[MONI]` monitor key (`0x04`).
    Monitor = 0x04,
    /// Direction pad up (`0x05`).
    Up = 0x05,
    /// Direction pad down (`0x06`).
    Down = 0x06,
    /// Direction pad left (`0x07`).
    Left = 0x07,
    /// Direction pad right (`0x08`).
    Right = 0x08,
    /// Enter/confirm (`0x09`).
    Enter = 0x09,
    /// `[MARK]` / keypad `0` (`0x0A`).
    Mark0 = 0x0A,
    /// `[VFO]` / keypad `1` (`0x0B`).
    Vfo1 = 0x0B,
    /// `[MR]` / keypad `2` (`0x0C`).
    Mr2 = 0x0C,
    /// `[CALL]` / keypad `3` (`0x0D`).
    Call3 = 0x0D,
    /// `[MSG]` / keypad `4` (`0x0E`).
    Msg4 = 0x0E,
    /// `[LIST]` / keypad `5` (`0x0F`).
    List5 = 0x0F,
    /// `[BCN]` / keypad `6` (`0x10`).
    Beacon6 = 0x10,
    /// `[REV]` / keypad `7` (`0x11`).
    Reverse7 = 0x11,
    /// `[TONE]` / keypad `8` (`0x12`).
    Tone8 = 0x12,
    /// Front `[PF1]` / keypad `9` (`0x13`).
    Pf1_9 = 0x13,
    /// `[MHz]` / keypad `*` (`0x14`).
    MhzStar = 0x14,
    /// Front `[PF2]` / keypad `#` (`0x15`).
    Pf2Hash = 0x15,
    /// Microphone PF1 (`0x16`).
    MicPf1 = 0x16,
    /// Microphone PF2 (`0x17`).
    MicPf2 = 0x17,
    /// Microphone PF3 (`0x18`).
    MicPf3 = 0x18,
}

impl FrontPanelKey {
    /// Number of the key in the key command.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for FrontPanelKey {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x00 => Ok(Self::Mode),
            0x01 => Ok(Self::Menu),
            0x02 => Ok(Self::Ab),
            0x03 => Ok(Self::Function),
            0x04 => Ok(Self::Monitor),
            0x05 => Ok(Self::Up),
            0x06 => Ok(Self::Down),
            0x07 => Ok(Self::Left),
            0x08 => Ok(Self::Right),
            0x09 => Ok(Self::Enter),
            0x0A => Ok(Self::Mark0),
            0x0B => Ok(Self::Vfo1),
            0x0C => Ok(Self::Mr2),
            0x0D => Ok(Self::Call3),
            0x0E => Ok(Self::Msg4),
            0x0F => Ok(Self::List5),
            0x10 => Ok(Self::Beacon6),
            0x11 => Ok(Self::Reverse7),
            0x12 => Ok(Self::Tone8),
            0x13 => Ok(Self::Pf1_9),
            0x14 => Ok(Self::MhzStar),
            0x15 => Ok(Self::Pf2Hash),
            0x16 => Ok(Self::MicPf1),
            0x17 => Ok(Self::MicPf2),
            0x18 => Ok(Self::MicPf3),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "front-panel key",
                value,
                detail: "must be 0-24",
            }),
        }
    }
}

impl From<FrontPanelKey> for u8 {
    fn from(key: FrontPanelKey) -> Self {
        key.as_raw()
    }
}

/// Three digits for [`AutomationSession::guarded_decimal_route`], such as the
/// number of a menu.
///
/// The digits are numbers from 0 to 9, not ASCII characters:
///
/// ```rust
/// use kenwood_thd75::radio::automation::GuardedDecimalRoute;
///
/// let version_page = GuardedDecimalRoute::new([9, 9, 1])?;
/// assert_eq!(version_page.to_string(), "991");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GuardedDecimalRoute {
    digits: [u8; 3],
}

impl GuardedDecimalRoute {
    /// Checks three digits.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] if one is above 9.
    pub fn new(digits: [u8; 3]) -> Result<Self, ValidationError> {
        if let Some(&value) = digits.iter().find(|&&digit| digit > 9) {
            return Err(ValidationError::SettingOutOfRange {
                name: "digit",
                value,
                detail: "must be 0-9",
            });
        }
        Ok(Self { digits })
    }

    /// The digits, first to last.
    #[must_use]
    pub const fn digits(self) -> [u8; 3] {
        self.digits
    }

    const fn ascii_digits(self) -> [u8; 3] {
        let [first, second, third] = self.digits;
        [first + b'0', second + b'0', third + b'0']
    }

    fn packed_ascii(self) -> u32 {
        let [first, second, third] = self.ascii_digits();
        u32::from(first) | (u32::from(second) << 8) | (u32::from(third) << 16)
    }

    fn key_at(self, index: usize) -> Option<FrontPanelKey> {
        self.digits
            .get(index)
            .copied()
            .and_then(Self::key_for_digit)
    }

    const fn key_for_digit(digit: u8) -> Option<FrontPanelKey> {
        match digit {
            0 => Some(FrontPanelKey::Mark0),
            1 => Some(FrontPanelKey::Vfo1),
            2 => Some(FrontPanelKey::Mr2),
            3 => Some(FrontPanelKey::Call3),
            4 => Some(FrontPanelKey::Msg4),
            5 => Some(FrontPanelKey::List5),
            6 => Some(FrontPanelKey::Beacon6),
            7 => Some(FrontPanelKey::Reverse7),
            8 => Some(FrontPanelKey::Tone8),
            9 => Some(FrontPanelKey::Pf1_9),
            _ => None,
        }
    }
}

impl std::fmt::Display for GuardedDecimalRoute {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ascii = self.ascii_digits();
        let text = std::str::from_utf8(&ascii).map_err(|_| std::fmt::Error)?;
        formatter.write_str(text)
    }
}

/// What happens to a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum KeyPhase {
    /// The key goes down.
    Press = 0,
    /// The key comes up.
    Release = 1,
    /// The key repeats while it is held.
    Repeat = 2,
}

impl KeyPhase {
    /// Number of the phase in the key command.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for KeyPhase {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Press),
            1 => Ok(Self::Release),
            2 => Ok(Self::Repeat),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "phase of a key press",
                value,
                detail: "must be 0 (press), 1 (release), or 2 (repeat)",
            }),
        }
    }
}

impl From<KeyPhase> for u8 {
    fn from(phase: KeyPhase) -> Self {
        phase.as_raw()
    }
}

/// What the radio reports about its last capture and its last key command.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AutomationMetadata {
    seqlock: u32,
    features: u32,
    generation: u32,
    capture_result: u32,
    crc32: u32,
    capture_attempts: u32,
    command_count: u32,
    last_command: u32,
    last_host_sequence: u32,
    last_key: u32,
    last_phase: u32,
    last_key_result: u32,
    rle_encoded_length: u32,
    route_ascii: u32,
    route_guard_count: u32,
    route_completed_taps: u32,
    route_event_mask: u32,
}

impl AutomationMetadata {
    /// Counter that each command raises by 2. An odd value means that the radio is
    /// writing the report; the library reads it again until it is even.
    #[must_use]
    pub const fn seqlock(&self) -> u32 {
        self.seqlock
    }
    /// One bit per function that the firmware has.
    #[must_use]
    pub const fn features(&self) -> u32 {
        self.features
    }
    /// Number of the last capture.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }
    /// Result of the last capture: 0 is a stable picture, 1 is none.
    #[must_use]
    pub const fn capture_result(&self) -> u32 {
        self.capture_result
    }
    /// CRC-32 (IEEE) of the pixels of the last capture.
    #[must_use]
    pub const fn crc32(&self) -> u32 {
        self.crc32
    }
    /// How often the radio copied its screen for the last capture, at most 3.
    #[must_use]
    pub const fn capture_attempts(&self) -> u32 {
        self.capture_attempts
    }
    /// Number of captures and key commands so far.
    #[must_use]
    pub const fn command_count(&self) -> u32 {
        self.command_count
    }
    /// The last command: 1 capture, 2 key, 3 guarded key, 4 guarded digits.
    #[must_use]
    pub const fn last_command(&self) -> u32 {
        self.last_command
    }
    /// Sequence number that the last command had.
    #[must_use]
    pub const fn last_host_sequence(&self) -> u32 {
        self.last_host_sequence
    }
    /// Number of the last key; see [`FrontPanelKey::as_raw`].
    #[must_use]
    pub const fn last_key(&self) -> u32 {
        self.last_key
    }
    /// Phase of the last key; see [`KeyPhase::as_raw`].
    #[must_use]
    pub const fn last_phase(&self) -> u32 {
        self.last_phase
    }
    /// Result of the last key command: 0 is done, 2 is refused because the screen
    /// had changed.
    #[must_use]
    pub const fn last_key_result(&self) -> u32 {
        self.last_key_result
    }
    /// Bytes of the compressed picture, or 0 if there is only the full one.
    #[must_use]
    pub const fn rle_encoded_length(&self) -> u32 {
        self.rle_encoded_length
    }
    /// The last three digits as ASCII, the first one in the lowest byte. 0 after
    /// another command.
    #[must_use]
    pub const fn route_ascii(&self) -> u32 {
        self.route_ascii
    }
    /// How often the radio compared its screen for the last three digits.
    #[must_use]
    pub const fn route_guard_count(&self) -> u32 {
        self.route_guard_count
    }
    /// How many of the last three digits the radio entered.
    #[must_use]
    pub const fn route_completed_taps(&self) -> u32 {
        self.route_completed_taps
    }
    /// Key events of the last three digits: for digit `i`, bit `2 * i` is the press
    /// and bit `2 * i + 1` the release.
    #[must_use]
    pub const fn route_event_mask(&self) -> u32 {
        self.route_event_mask
    }
}

/// A picture of the screen, with what the radio reported about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomationSnapshot {
    frame: ScreenFrame,
    metadata: AutomationMetadata,
}

impl AutomationSnapshot {
    /// The picture, 240 by 180 pixels.
    #[must_use]
    pub const fn frame(&self) -> &ScreenFrame {
        &self.frame
    }
    /// What the radio reported about the picture.
    #[must_use]
    pub const fn metadata(&self) -> &AutomationMetadata {
        &self.metadata
    }
    /// Splits the capture into the picture and the report.
    #[must_use]
    pub fn into_parts(self) -> (ScreenFrame, AutomationMetadata) {
        (self.frame, self.metadata)
    }
}

/// Whether a guarded key was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GuardedKeyResult {
    /// The screen was unchanged. The key went down and up.
    Dispatched,
    /// The screen had changed, or the radio had no capture. The key was not
    /// pressed.
    ContextChanged,
}

/// What became of one key of a guarded call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GuardedKeyReceipt {
    key: FrontPanelKey,
    press_sequence: u8,
    release_sequence: Option<u8>,
    result: GuardedKeyResult,
    command_count: u32,
    seqlock: u32,
}

impl GuardedKeyReceipt {
    /// The key.
    #[must_use]
    pub const fn key(self) -> FrontPanelKey {
        self.key
    }
    /// Sequence number of the press.
    #[must_use]
    pub const fn press_sequence(self) -> u8 {
        self.press_sequence
    }
    /// Sequence number of the release, or `None` if the key was not pressed.
    #[must_use]
    pub const fn release_sequence(self) -> Option<u8> {
        self.release_sequence
    }
    /// Whether the key was pressed.
    #[must_use]
    pub const fn result(self) -> GuardedKeyResult {
        self.result
    }
    /// [`AutomationMetadata::command_count`] after this key.
    #[must_use]
    pub const fn command_count(self) -> u32 {
        self.command_count
    }
    /// [`AutomationMetadata::seqlock`] after this key.
    #[must_use]
    pub const fn seqlock(self) -> u32 {
        self.seqlock
    }
}

/// How a guarded call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuardedKeyOutcomeKind {
    /// All keys were pressed and released.
    Dispatched,
    /// The screen had changed before one of the keys. This key and the ones after
    /// it were not pressed.
    ContextChanged,
    /// [`GUARDED_ROUTE_MAX_DURATION`] was over when a key came up. The keys after
    /// it were not pressed; the receipts list those that were.
    DeadlineExpired,
}

/// Result of a guarded call: how it ended, and what became of each key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GuardedKeyOutcome {
    kind: GuardedKeyOutcomeKind,
    metadata: AutomationMetadata,
    receipts: Vec<GuardedKeyReceipt>,
}

impl GuardedKeyOutcome {
    const fn new(
        kind: GuardedKeyOutcomeKind,
        metadata: AutomationMetadata,
        receipts: Vec<GuardedKeyReceipt>,
    ) -> Self {
        Self {
            kind,
            metadata,
            receipts,
        }
    }

    /// How the call ended.
    #[must_use]
    pub const fn kind(&self) -> GuardedKeyOutcomeKind {
        self.kind
    }

    /// Report of the radio after the last key.
    #[must_use]
    pub const fn metadata(&self) -> &AutomationMetadata {
        &self.metadata
    }

    /// One receipt per key, in the order of the call.
    #[must_use]
    pub fn receipts(&self) -> &[GuardedKeyReceipt] {
        &self.receipts
    }

    /// Splits the result into its parts.
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        GuardedKeyOutcomeKind,
        AutomationMetadata,
        Vec<GuardedKeyReceipt>,
    ) {
        (self.kind, self.metadata, self.receipts)
    }
}

/// What became of three digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GuardedDecimalRouteReceipt {
    route: GuardedDecimalRoute,
    sequence: u8,
    guard_count: u8,
    completed_taps: u8,
    event_mask: u8,
    metadata: AutomationMetadata,
}

impl GuardedDecimalRouteReceipt {
    /// The digits of the call.
    #[must_use]
    pub const fn route(&self) -> GuardedDecimalRoute {
        self.route
    }
    /// Sequence number of the command.
    #[must_use]
    pub const fn sequence(&self) -> u8 {
        self.sequence
    }
    /// How often the radio compared its screen.
    #[must_use]
    pub const fn guard_count(&self) -> u8 {
        self.guard_count
    }
    /// How many digits it entered: 3 or 0.
    #[must_use]
    pub const fn completed_taps(&self) -> u8 {
        self.completed_taps
    }
    /// Key events; see [`AutomationMetadata::route_event_mask`].
    #[must_use]
    pub const fn event_mask(&self) -> u8 {
        self.event_mask
    }
    /// Report of the radio after the command.
    #[must_use]
    pub const fn metadata(&self) -> &AutomationMetadata {
        &self.metadata
    }
}

/// Result of [`AutomationSession::guarded_decimal_route`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GuardedDecimalRouteOutcome {
    result: GuardedKeyResult,
    receipt: GuardedDecimalRouteReceipt,
}

impl GuardedDecimalRouteOutcome {
    const fn new(result: GuardedKeyResult, receipt: GuardedDecimalRouteReceipt) -> Self {
        Self { result, receipt }
    }

    /// Whether the digits were entered.
    #[must_use]
    pub const fn result(&self) -> GuardedKeyResult {
        self.result
    }

    /// What became of the digits.
    #[must_use]
    pub const fn receipt(&self) -> &GuardedDecimalRouteReceipt {
        &self.receipt
    }

    /// Report of the radio after the command.
    #[must_use]
    pub const fn metadata(&self) -> &AutomationMetadata {
        &self.receipt().metadata
    }

    /// Whether the radio stopped after one or two digits. It enters all three or
    /// none, so this is false.
    #[must_use]
    pub const fn requires_recovery(&self) -> bool {
        matches!(self.result, GuardedKeyResult::ContextChanged) && self.receipt.completed_taps > 0
    }

    /// Splits the result into its parts.
    #[must_use]
    pub const fn into_parts(self) -> (GuardedKeyResult, GuardedDecimalRouteReceipt) {
        (self.result, self.receipt)
    }
}

/// Why a guarded call failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GuardedKeyError {
    /// The firmware has no guarded keys.
    #[error("this firmware has no guarded keys")]
    RequiresGuardedInput,
    /// There is no capture, or the last one was used.
    #[error("guarded keys need a new capture of the screen")]
    SnapshotUnavailable,
    /// [`AutomationSession::verify_missing_snapshot_refusal`] came after a capture.
    #[error("this check is only possible before the first capture of the screen")]
    AlreadyCaptured,
    /// The capture is not the last one of this session.
    #[error("guarded keys need the last capture of the screen, and this is another one")]
    SnapshotReceiptMismatch,
    /// The capture is older than [`GUARDED_SNAPSHOT_MAX_AGE`].
    #[error("the capture of the screen is older than {max_age:?}; take a new one")]
    SnapshotExpired {
        /// The limit.
        max_age: Duration,
    },
    /// The list of keys is empty.
    #[error("no key was given")]
    EmptySequence,
    /// The list has more than [`GUARDED_INPUT_MAX_TAPS`] keys.
    #[error("one call takes at most {maximum} keys, not {actual}")]
    TooManyKeys {
        /// Keys in the list.
        actual: usize,
        /// The limit.
        maximum: usize,
    },
    /// The command failed, and the session has ended.
    #[error(transparent)]
    Automation(#[from] Error),
}

#[derive(Debug, Clone)]
struct GuardedInputLease {
    metadata: AutomationMetadata,
    validated_at: tokio::time::Instant,
}

enum CaptureAttempt {
    Stable(AutomationSnapshot),
    Unstable(AutomationMetadata),
}

const OTHER_REPORT: &str = "the report of the radio is not one of the firmware 1.03.AZM";
const REPORT_CHANGED: &str = "the report of the radio changed while it was read";
const REPORT_BEING_WRITTEN: &str = "the radio did not complete its report";
const PICTURE_NOT_UNPACKED: &str = "the packed picture of the screen cannot be unpacked";

/// The error for a report or a picture that does not fit what was sent.
const fn mismatch(problem: &'static str, actual: Vec<u8>) -> Error {
    Error::AutomationMismatch { problem, actual }
}

/// Returns the status in a reply, which has the command again, two digits and a
/// carriage return.
fn reply_status<'a>(request: &[u8], reply: &'a [u8]) -> Option<&'a [u8]> {
    let command = request.strip_suffix(b"\r")?;
    reply.strip_prefix(command)?.strip_suffix(b"\r")
}

/// Access to the screen and the keys, from [`Radio::open_automation_session`].
///
/// The session ends with a command that is not completed: the radio did not
/// answer in time, the connection failed, the radio did something else than
/// asked ([`Error::AutomationMismatch`]), or the future was dropped. A key can
/// still be down then, so look at the radio. The next command returns
/// [`Error::AutomationSessionEnded`], and CAT commands stay blocked until
/// [`Radio::recover_cat`] succeeds.
pub struct AutomationSession<'a, T: Transport> {
    radio: &'a mut Radio<T>,
    abi: AutomationAbi,
    valid: bool,
    next_key_sequence: u8,
    next_snapshot_sequence: u32,
    last_generation: u32,
    last_command_count: u32,
    last_seqlock: u32,
    guarded_input_lease: Option<GuardedInputLease>,
}

impl<T: Transport> std::fmt::Debug for AutomationSession<'_, T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AutomationSession")
            .field("abi", &self.abi)
            .field("valid", &self.valid)
            .field("next_key_sequence", &self.next_key_sequence)
            .field("next_snapshot_sequence", &self.next_snapshot_sequence)
            .field("last_generation", &self.last_generation)
            .field("last_command_count", &self.last_command_count)
            .field("last_seqlock", &self.last_seqlock)
            .field(
                "has_guarded_input_lease",
                &self.guarded_input_lease.is_some(),
            )
            .finish_non_exhaustive()
    }
}

impl<T: Transport> AutomationSession<'_, T> {
    #[cfg(target_os = "macos")]
    pub(super) fn uses_bluetooth(&self) -> bool {
        self.radio.transport.uses_bluetooth()
    }

    const fn abi_supports_guarded_input(abi: AutomationAbi) -> bool {
        abi.version == EXPECTED_ABI.version
            && abi.features == EXPECTED_ABI.features
            && abi.max_key == EXPECTED_ABI.max_key
            && abi.max_phase == EXPECTED_ABI.max_phase
    }

    /// Version of the added commands.
    #[must_use]
    pub const fn abi(&self) -> AutomationAbi {
        self.abi
    }

    /// Whether the session still takes commands.
    ///
    /// False after a timeout, an unexpected reply, a dropped future or
    /// [`transition_to_kiss`](Self::transition_to_kiss).
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.valid
    }

    /// Reads the serial number (`AE`) and the mode of the TNC (`TN`), and keeps the
    /// session.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Radio#errors-of-a-cat-command).
    pub async fn aprs_recovery_state(&mut self) -> Result<(SerialNumber, TncState), Error> {
        self.suspend()?;
        let result = async {
            let serial = self.radio.get_serial_information().await?.into_parts().0;
            let state = self.radio.get_tnc_mode().await?;
            Ok((serial, state))
        }
        .await;
        self.resume();
        result
    }

    /// Switches the TNC to KISS mode on `data_band`, as
    /// [`Radio::enter_kiss`](crate::radio::Radio::enter_kiss) does.
    ///
    /// After success the session is over. Drop it and call
    /// [`Radio::into_kiss_session`](crate::radio::Radio::into_kiss_session), which
    /// sends nothing. If the radio refuses, or if its packets would go to the other
    /// interface, the session stays usable.
    ///
    /// # Errors
    ///
    /// Returns the errors of `enter_kiss`.
    pub async fn transition_to_kiss(&mut self, data_band: TncDataBand) -> Result<(), Error> {
        self.suspend()?;
        self.guarded_input_lease = None;
        let result = self.radio.start_kiss(data_band).await;
        self.resume();
        result
    }

    /// Switches the USB audio output as [`Radio::enter_if_tap`] does, and keeps the
    /// session. The last capture can no longer be used.
    ///
    /// Pass the returned state to [`Self::retune_if_tap`] and to
    /// [`Self::restore_if_tap`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Radio::enter_if_tap`]. The session goes on after an
    /// error, unless the radio left a command without a complete reply.
    pub async fn enter_if_tap(
        &mut self,
        config: IfTapConfig,
    ) -> Result<IfTapSavedState, IfTapEnterError> {
        self.suspend().map_err(IfTapEnterError::refused)?;
        self.guarded_input_lease = None;
        let result = self
            .radio
            .enter_if_tap(config)
            .await
            .map(IfTapSession::into_saved_state);
        self.resume();
        result
    }

    /// Tunes Band B while the IF output is on, as [`Radio::retune_if_tap`] does,
    /// and keeps the session.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Radio::retune_if_tap`]. The session goes on after an
    /// error, unless the radio left a command without a complete reply.
    pub async fn retune_if_tap(
        &mut self,
        saved: &IfTapSavedState,
        target: Frequency,
        output: UsbAudioOutput,
    ) -> Result<Frequency, Error> {
        self.suspend()?;
        self.guarded_input_lease = None;
        let result = self.radio.retune_if_tap(saved, target, output).await;
        self.resume();
        result
    }

    /// Sets back what [`Self::enter_if_tap`] changed, as [`Radio::restore_if_tap`]
    /// does.
    ///
    /// The session goes on after a failed step, unless the radio left a command
    /// without a complete reply. If the session has ended before, nothing is sent,
    /// and the report has the step
    /// [`IfTapRestoreStep::MatchSnapshot`](crate::IfTapRestoreStep::MatchSnapshot)
    /// with [`Error::AutomationSessionEnded`]. After [`Radio::recover_cat`] you can
    /// call [`Radio::restore_if_tap`].
    pub async fn restore_if_tap(&mut self, saved: IfTapSavedState) -> IfTapRestoreReport {
        if let Err(ended) = self.suspend() {
            return IfTapRestoreReport::refused(&saved, ended);
        }
        self.guarded_input_lease = None;
        let report = self.radio.restore_if_tap(saved).await;
        self.resume();
        report
    }

    /// Sends one phase of a key press.
    ///
    /// After [`KeyPhase::Press`], send [`KeyPhase::Release`] for the same key.
    /// [`Self::tap_key`] does both.
    ///
    /// # Errors
    ///
    /// Any error ends the session: a timeout, a transport failure, or a reply or
    /// report that does not fit the command.
    pub async fn key_event(
        &mut self,
        key: FrontPanelKey,
        phase: KeyPhase,
    ) -> Result<AutomationMetadata, Error> {
        self.require_valid()?;
        let sequence = self.next_key_sequence;
        let expected_command_count = self.last_command_count.wrapping_add(1);
        let expected_seqlock = self.last_seqlock.wrapping_add(2);
        self.begin_operation();
        let result = self
            .key_event_inner(
                key,
                phase,
                sequence,
                expected_command_count,
                expected_seqlock,
            )
            .await;
        if let Ok(metadata) = &result {
            self.next_key_sequence = sequence.wrapping_add(1);
            self.accept_metadata(metadata);
            self.finish_operation();
        }
        result
    }

    /// Presses a key for 40 ms, whatever the screen shows.
    ///
    /// A dropped future can leave the key down.
    ///
    /// # Errors
    ///
    /// Any error ends the session: a timeout, a transport failure, or a reply or
    /// report that does not fit the command.
    pub async fn tap_key(&mut self, key: FrontPanelKey) -> Result<AutomationMetadata, Error> {
        self.require_valid()?;
        let press_sequence = self.next_key_sequence;
        let release_sequence = press_sequence.wrapping_add(1);
        let expected_command_count = self.last_command_count.wrapping_add(2);
        let expected_seqlock = self.last_seqlock.wrapping_add(4);
        self.begin_operation();
        let result = async {
            self.send_key_command(key, KeyPhase::Press, press_sequence)
                .await?;
            tokio::time::sleep(TAP_HOLD).await;
            self.send_key_command(key, KeyPhase::Release, release_sequence)
                .await?;

            let (raw, metadata) = self.read_stable_metadata().await?;
            Self::validate_key_metadata(
                &raw,
                &metadata,
                key,
                KeyPhase::Release,
                release_sequence,
                expected_command_count,
                expected_seqlock,
            )?;
            self.require_same_capture(&metadata)?;
            Ok(metadata)
        }
        .await;
        if let Ok(metadata) = &result {
            self.next_key_sequence = release_sequence.wrapping_add(1);
            self.accept_metadata(metadata);
            self.finish_operation();
        }
        result
    }

    /// Checks that the radio refuses a guarded key while it has no capture.
    ///
    /// Call this right after [`Radio::open_automation_session`], before the first
    /// capture. It sends one guarded press of `key`. If the radio presses the key
    /// after all, the key is released and the session ends.
    ///
    /// # Errors
    ///
    /// Returns [`GuardedKeyError::AlreadyCaptured`] after the first capture. Any
    /// other error ends the session.
    pub async fn verify_missing_snapshot_refusal(
        &mut self,
        key: FrontPanelKey,
    ) -> Result<GuardedKeyOutcome, GuardedKeyError> {
        self.require_valid()?;
        if !Self::abi_supports_guarded_input(self.abi) {
            return Err(GuardedKeyError::RequiresGuardedInput);
        }
        if self.guarded_input_lease.is_some() {
            return Err(GuardedKeyError::AlreadyCaptured);
        }

        let base_command_count = self.last_command_count;
        let base_seqlock = self.last_seqlock;
        let press_sequence = self.next_key_sequence;
        self.begin_operation();
        let result = async {
            let (before_raw, before) = self.read_stable_metadata().await?;
            if before.command_count != base_command_count
                || before.seqlock != base_seqlock
                || before.generation != self.last_generation
                || before.capture_result != RESULT_UNSTABLE
                || before.rle_encoded_length != 0
            {
                return Err(mismatch(
                    "the radio reports a picture of the screen before the first one was taken",
                    before_raw,
                ));
            }

            let answer = self.send_guarded_press(key, press_sequence).await?;
            if answer == GuardedKeyResult::Dispatched {
                // The key is down now, so release it before the error.
                tokio::time::sleep(TAP_HOLD).await;
                let release_sequence = press_sequence.wrapping_add(1);
                self.send_key_command(key, KeyPhase::Release, release_sequence)
                    .await?;
                let (raw, metadata) = self.read_stable_metadata().await?;
                Self::validate_key_metadata(
                    &raw,
                    &metadata,
                    key,
                    KeyPhase::Release,
                    release_sequence,
                    base_command_count.wrapping_add(2),
                    base_seqlock.wrapping_add(4),
                )?;
                return Err(mismatch(
                    "the radio pressed a guarded key although it had no picture to compare",
                    raw,
                ));
            }

            let expected_command_count = base_command_count.wrapping_add(1);
            let expected_seqlock = base_seqlock.wrapping_add(2);
            let (raw, metadata) = self.read_stable_metadata().await?;
            Self::validate_guarded_context_changed_metadata(
                &raw,
                &metadata,
                key,
                press_sequence,
                expected_command_count,
                expected_seqlock,
            )?;
            Self::validate_guarded_snapshot_state_unchanged(&raw, &metadata, &before)?;
            self.next_key_sequence = press_sequence.wrapping_add(1);
            Ok(GuardedKeyOutcome::new(
                GuardedKeyOutcomeKind::ContextChanged,
                metadata,
                vec![GuardedKeyReceipt {
                    key,
                    press_sequence,
                    release_sequence: None,
                    result: GuardedKeyResult::ContextChanged,
                    command_count: expected_command_count,
                    seqlock: expected_seqlock,
                }],
            ))
        }
        .await;
        if let Ok(outcome) = &result {
            self.accept_metadata(outcome.metadata());
            self.finish_operation();
        }
        result.map_err(GuardedKeyError::from)
    }

    /// Checks that the radio refuses a guarded key after its screen has changed.
    ///
    /// Presses `context_change_key`, waits 140 ms for the new screen, and sends a
    /// guarded press of `guarded_probe_key` with `snapshot`, the last capture. If
    /// the radio presses the second key after all, the key is released and the
    /// session ends.
    ///
    /// Choose a `context_change_key` that changes the screen, and go back yourself
    /// afterwards.
    ///
    /// # Errors
    ///
    /// An unusable `snapshot` returns an error before any key. Any other error ends
    /// the session.
    pub async fn verify_changed_context_refusal(
        &mut self,
        snapshot: &AutomationSnapshot,
        context_change_key: FrontPanelKey,
        guarded_probe_key: FrontPanelKey,
    ) -> Result<GuardedKeyOutcome, GuardedKeyError> {
        self.require_valid()?;
        if !Self::abi_supports_guarded_input(self.abi) {
            return Err(GuardedKeyError::RequiresGuardedInput);
        }
        let lease = self.validate_guarded_snapshot(snapshot)?;
        let base_command_count = self.last_command_count;
        let base_seqlock = self.last_seqlock;
        let change_press_sequence = self.next_key_sequence;
        let change_release_sequence = change_press_sequence.wrapping_add(1);
        let guarded_press_sequence = change_release_sequence.wrapping_add(1);
        self.begin_operation();
        let result = async {
            self.send_key_command(context_change_key, KeyPhase::Press, change_press_sequence)
                .await?;
            tokio::time::sleep(TAP_HOLD).await;
            self.send_key_command(
                context_change_key,
                KeyPhase::Release,
                change_release_sequence,
            )
            .await?;
            tokio::time::sleep(NAVIGATION_SETTLE).await;

            let guarded_deadline = tokio::time::Instant::now() + GUARDED_ROUTE_MAX_DURATION;
            let answer = tokio::time::timeout_at(
                guarded_deadline,
                self.send_guarded_press(guarded_probe_key, guarded_press_sequence),
            )
            .await
            .map_err(|_elapsed| Error::Timeout(GUARDED_ROUTE_MAX_DURATION))??;
            if answer == GuardedKeyResult::Dispatched {
                // The key is down now, so release it before the error.
                tokio::time::sleep(TAP_HOLD).await;
                let guarded_release_sequence = guarded_press_sequence.wrapping_add(1);
                self.send_key_command(
                    guarded_probe_key,
                    KeyPhase::Release,
                    guarded_release_sequence,
                )
                .await?;
                let (raw, metadata) = self.read_stable_metadata().await?;
                Self::validate_key_metadata(
                    &raw,
                    &metadata,
                    guarded_probe_key,
                    KeyPhase::Release,
                    guarded_release_sequence,
                    base_command_count.wrapping_add(4),
                    base_seqlock.wrapping_add(8),
                )?;
                Self::validate_guarded_frame_receipt(&raw, &metadata, &lease)?;
                return Err(mismatch(
                    "the radio pressed a guarded key although its screen had changed",
                    raw,
                ));
            }

            let expected_command_count = base_command_count.wrapping_add(3);
            let expected_seqlock = base_seqlock.wrapping_add(6);
            let (raw, metadata) = self.read_stable_metadata().await?;
            Self::validate_guarded_context_changed_metadata(
                &raw,
                &metadata,
                guarded_probe_key,
                guarded_press_sequence,
                expected_command_count,
                expected_seqlock,
            )?;
            Self::validate_guarded_frame_receipt(&raw, &metadata, &lease)?;
            self.next_key_sequence = guarded_press_sequence.wrapping_add(1);
            Ok(GuardedKeyOutcome::new(
                GuardedKeyOutcomeKind::ContextChanged,
                metadata,
                vec![GuardedKeyReceipt {
                    key: guarded_probe_key,
                    press_sequence: guarded_press_sequence,
                    release_sequence: None,
                    result: GuardedKeyResult::ContextChanged,
                    command_count: expected_command_count,
                    seqlock: expected_seqlock,
                }],
            ))
        }
        .await;
        if let Ok(outcome) = &result {
            self.accept_metadata(outcome.metadata());
            self.finish_operation();
        }
        result.map_err(GuardedKeyError::from)
    }

    /// Checks that the radio refuses guarded digits after its screen has changed.
    ///
    /// Presses `context_change_key`, waits 140 ms for the new screen, and sends
    /// `route` with `snapshot`, the last capture. If the radio enters the digits
    /// after all, the session ends.
    ///
    /// Choose a `context_change_key` that changes the screen, and go back yourself
    /// afterwards.
    ///
    /// # Errors
    ///
    /// An unusable `snapshot` returns an error before any key. Any other error ends
    /// the session.
    pub async fn verify_decimal_route_changed_context_refusal(
        &mut self,
        snapshot: &AutomationSnapshot,
        context_change_key: FrontPanelKey,
        route: GuardedDecimalRoute,
    ) -> Result<GuardedDecimalRouteOutcome, GuardedKeyError> {
        self.require_valid()?;
        if !Self::abi_supports_guarded_input(self.abi) {
            return Err(GuardedKeyError::RequiresGuardedInput);
        }
        let lease = self.validate_guarded_snapshot(snapshot)?;
        let base_command_count = self.last_command_count;
        let base_seqlock = self.last_seqlock;
        let change_press_sequence = self.next_key_sequence;
        let change_release_sequence = change_press_sequence.wrapping_add(1);
        let route_sequence = change_release_sequence.wrapping_add(1);
        self.begin_operation();
        let result = async {
            self.send_key_command(context_change_key, KeyPhase::Press, change_press_sequence)
                .await?;
            tokio::time::sleep(TAP_HOLD).await;
            self.send_key_command(
                context_change_key,
                KeyPhase::Release,
                change_release_sequence,
            )
            .await?;
            tokio::time::sleep(NAVIGATION_SETTLE).await;

            let answer = tokio::time::timeout(
                GUARDED_ROUTE_MAX_DURATION,
                self.send_guarded_decimal_route(route, route_sequence),
            )
            .await
            .map_err(|_elapsed| Error::Timeout(GUARDED_ROUTE_MAX_DURATION))??;
            let expected_command_count = base_command_count.wrapping_add(3);
            let expected_seqlock = base_seqlock.wrapping_add(6);
            let (raw, metadata) = self.read_stable_metadata().await?;
            let receipt = Self::validate_guarded_decimal_route_metadata(
                &raw,
                metadata,
                &lease,
                route,
                route_sequence,
                answer,
                expected_command_count,
                expected_seqlock,
            )?;
            if answer == GuardedKeyResult::Dispatched {
                return Err(mismatch(
                    "the radio entered digits although its screen had changed",
                    raw,
                ));
            }
            self.next_key_sequence = route_sequence.wrapping_add(1);
            Ok(GuardedDecimalRouteOutcome::new(
                GuardedKeyResult::ContextChanged,
                receipt,
            ))
        }
        .await;
        if let Ok(outcome) = &result {
            self.accept_metadata(outcome.metadata());
            self.finish_operation();
        }
        result.map_err(GuardedKeyError::from)
    }

    /// Presses a key for 40 ms if the screen still looks like `snapshot`.
    ///
    /// Same as [`Self::guarded_tap_keys`] with one key.
    ///
    /// # Errors
    ///
    /// See [`Self::guarded_tap_keys`].
    pub async fn guarded_tap_key(
        &mut self,
        snapshot: &AutomationSnapshot,
        key: FrontPanelKey,
    ) -> Result<GuardedKeyOutcome, GuardedKeyError> {
        self.guarded_tap_keys(snapshot, &[key]).await
    }

    /// Enters three digits if the screen still looks like `snapshot`, the last
    /// capture.
    ///
    /// The radio compares all pixels before the first digit. Then it enters the
    /// three digits without a pause, or none of them:
    /// [`GuardedKeyResult::ContextChanged`] leaves the session usable, and the next
    /// guarded call needs a new capture. The screen can still change between the
    /// comparison and the first digit.
    ///
    /// # Errors
    ///
    /// An unusable `snapshot` returns an error before any key. Any other error ends
    /// the session, and the digits may have been entered. The command is never sent
    /// twice.
    pub async fn guarded_decimal_route(
        &mut self,
        snapshot: &AutomationSnapshot,
        route: GuardedDecimalRoute,
    ) -> Result<GuardedDecimalRouteOutcome, GuardedKeyError> {
        self.require_valid()?;
        if !Self::abi_supports_guarded_input(self.abi) {
            return Err(GuardedKeyError::RequiresGuardedInput);
        }
        let lease = self.validate_guarded_snapshot(snapshot)?;
        let sequence = self.next_key_sequence;
        let expected_command_count = self.last_command_count.wrapping_add(1);
        let expected_seqlock = self.last_seqlock.wrapping_add(2);
        self.begin_operation();
        let result: Result<_, Error> = async {
            let answer = tokio::time::timeout(
                GUARDED_ROUTE_MAX_DURATION,
                self.send_guarded_decimal_route(route, sequence),
            )
            .await
            .map_err(|_elapsed| Error::Timeout(GUARDED_ROUTE_MAX_DURATION))??;
            let (raw, metadata) = self.read_stable_metadata().await?;
            let receipt = Self::validate_guarded_decimal_route_metadata(
                &raw,
                metadata,
                &lease,
                route,
                sequence,
                answer,
                expected_command_count,
                expected_seqlock,
            )?;
            self.next_key_sequence = sequence.wrapping_add(1);
            Ok(GuardedDecimalRouteOutcome::new(answer, receipt))
        }
        .await;
        if let Ok(outcome) = &result {
            self.accept_metadata(outcome.metadata());
            if !outcome.requires_recovery() {
                self.finish_operation();
            }
        }
        result.map_err(GuardedKeyError::from)
    }

    /// Presses one to three keys for 40 ms each, each one only if the screen still
    /// looks like `snapshot`, the last capture.
    ///
    /// The radio compares all pixels before each key. A key that changes the screen
    /// therefore stops the keys after it. The outcome says how the call ended; the
    /// session stays usable, and the next guarded call needs a new capture. The
    /// screen can still change between the comparison and the key.
    ///
    /// A dropped future ends the session and can leave a key down.
    ///
    /// # Errors
    ///
    /// An unusable `snapshot`, an empty list or more than
    /// [`GUARDED_INPUT_MAX_TAPS`] keys return an error before any key. Any other
    /// error ends the session.
    pub async fn guarded_tap_keys(
        &mut self,
        snapshot: &AutomationSnapshot,
        keys: &[FrontPanelKey],
    ) -> Result<GuardedKeyOutcome, GuardedKeyError> {
        self.require_valid()?;
        if !Self::abi_supports_guarded_input(self.abi) {
            return Err(GuardedKeyError::RequiresGuardedInput);
        }
        if keys.is_empty() {
            return Err(GuardedKeyError::EmptySequence);
        }
        if keys.len() > GUARDED_INPUT_MAX_TAPS {
            return Err(GuardedKeyError::TooManyKeys {
                actual: keys.len(),
                maximum: GUARDED_INPUT_MAX_TAPS,
            });
        }

        let lease = self.validate_guarded_snapshot(snapshot)?;
        self.begin_operation();
        let route_deadline = tokio::time::Instant::now() + GUARDED_ROUTE_MAX_DURATION;
        let result = self
            .guarded_tap_keys_inner(&lease, route_deadline, keys)
            .await;
        if let Ok(outcome) = &result {
            self.accept_metadata(outcome.metadata());
            self.finish_operation();
        }
        result.map_err(GuardedKeyError::from)
    }

    async fn guarded_tap_keys_inner(
        &mut self,
        lease: &GuardedInputLease,
        route_deadline: tokio::time::Instant,
        keys: &[FrontPanelKey],
    ) -> Result<GuardedKeyOutcome, Error> {
        let mut command_count = self.last_command_count;
        let mut seqlock = self.last_seqlock;
        let mut sequence = self.next_key_sequence;
        let mut receipts = Vec::with_capacity(keys.len());
        let mut kind = GuardedKeyOutcomeKind::Dispatched;
        let mut last_release = None;

        for &key in keys {
            let press_sequence = sequence;
            let answer = tokio::time::timeout_at(
                route_deadline,
                self.send_guarded_press(key, press_sequence),
            )
            .await
            .map_err(|_elapsed| Error::Timeout(GUARDED_ROUTE_MAX_DURATION))??;
            if answer == GuardedKeyResult::ContextChanged {
                command_count = command_count.wrapping_add(1);
                seqlock = seqlock.wrapping_add(2);
                let (raw, metadata) = self.read_stable_metadata().await?;
                Self::validate_guarded_context_changed_metadata(
                    &raw,
                    &metadata,
                    key,
                    press_sequence,
                    command_count,
                    seqlock,
                )?;
                Self::validate_guarded_frame_receipt(&raw, &metadata, lease)?;
                receipts.push(GuardedKeyReceipt {
                    key,
                    press_sequence,
                    release_sequence: None,
                    result: answer,
                    command_count,
                    seqlock,
                });
                self.next_key_sequence = press_sequence.wrapping_add(1);
                return Ok(GuardedKeyOutcome::new(
                    GuardedKeyOutcomeKind::ContextChanged,
                    metadata,
                    receipts,
                ));
            }

            tokio::time::sleep(TAP_HOLD).await;
            let release_sequence = press_sequence.wrapping_add(1);
            self.send_key_command(key, KeyPhase::Release, release_sequence)
                .await?;
            // A press and its release are two commands.
            command_count = command_count.wrapping_add(2);
            seqlock = seqlock.wrapping_add(4);
            sequence = release_sequence.wrapping_add(1);
            last_release = Some((key, release_sequence));
            receipts.push(GuardedKeyReceipt {
                key,
                press_sequence,
                release_sequence: Some(release_sequence),
                result: answer,
                command_count,
                seqlock,
            });

            if tokio::time::Instant::now() >= route_deadline {
                kind = GuardedKeyOutcomeKind::DeadlineExpired;
                break;
            }
        }

        let (raw, metadata) = self.read_stable_metadata().await?;
        if let Some((key, release_sequence)) = last_release {
            Self::validate_key_metadata(
                &raw,
                &metadata,
                key,
                KeyPhase::Release,
                release_sequence,
                command_count,
                seqlock,
            )?;
        }
        Self::validate_guarded_frame_receipt(&raw, &metadata, lease)?;
        self.next_key_sequence = sequence;
        Ok(GuardedKeyOutcome::new(kind, metadata, receipts))
    }

    fn validate_guarded_snapshot(
        &mut self,
        snapshot: &AutomationSnapshot,
    ) -> Result<GuardedInputLease, GuardedKeyError> {
        let lease = self
            .guarded_input_lease
            .as_ref()
            .ok_or(GuardedKeyError::SnapshotUnavailable)?;
        if snapshot.metadata != lease.metadata
            || snapshot.metadata.generation != self.last_generation
            || snapshot.metadata.command_count != self.last_command_count
            || snapshot.metadata.seqlock != self.last_seqlock
            || snapshot.frame.crc32() != snapshot.metadata.crc32
        {
            return Err(GuardedKeyError::SnapshotReceiptMismatch);
        }
        if lease.validated_at.elapsed() > GUARDED_SNAPSHOT_MAX_AGE {
            self.guarded_input_lease = None;
            return Err(GuardedKeyError::SnapshotExpired {
                max_age: GUARDED_SNAPSHOT_MAX_AGE,
            });
        }
        Ok(lease.clone())
    }

    async fn send_guarded_press(
        &mut self,
        key: FrontPanelKey,
        sequence: u8,
    ) -> Result<GuardedKeyResult, Error> {
        let request = format!("GM G{:02X},0{sequence:02X}\r", key.as_raw());
        self.send_guarded(request.as_bytes()).await
    }

    async fn send_guarded_decimal_route(
        &mut self,
        route: GuardedDecimalRoute,
        sequence: u8,
    ) -> Result<GuardedKeyResult, Error> {
        let request = format!("GM R{route},{sequence:02X}\r");
        self.send_guarded(request.as_bytes()).await
    }

    async fn send_guarded(&mut self, request: &[u8]) -> Result<GuardedKeyResult, Error> {
        let reply = self.radio.strict_cat_exchange(request, 13).await?;
        match reply_status(request, &reply) {
            Some(b"00") => Ok(GuardedKeyResult::Dispatched),
            Some(b"02") => Ok(GuardedKeyResult::ContextChanged),
            _ => Err(Radio::<T>::strict_protocol_error(
                "the command again with the status 00 or 02",
                reply,
            )),
        }
    }

    /// Takes a picture of the screen.
    ///
    /// The radio copies its screen and sends the copy, and the library checks the
    /// CRC-32. While the screen keeps changing, it tries up to three times, 40 ms
    /// apart. The new capture replaces the last one for guarded keys.
    ///
    /// A picture can show callsigns, positions and messages.
    ///
    /// # Errors
    ///
    /// Returns [`Error::AutomationScreenUnstable`] if the screen did not stay the
    /// same; the session stays usable, so try again. Any other error ends it.
    pub async fn capture_screen(&mut self) -> Result<AutomationSnapshot, Error> {
        self.require_valid()?;
        let mut sequence = self.next_snapshot_sequence & 0x00FF_FFFF;
        self.begin_operation();
        for host_attempt in 1..=MAX_HOST_CAPTURE_ATTEMPTS {
            let expected_command_count = self.last_command_count.wrapping_add(1);
            let expected_seqlock = self.last_seqlock.wrapping_add(2);
            match self
                .capture_screen_once(sequence, expected_command_count, expected_seqlock)
                .await
            {
                Ok(CaptureAttempt::Stable(snapshot)) => {
                    self.next_snapshot_sequence = sequence.wrapping_add(1) & 0x00FF_FFFF;
                    self.last_generation = snapshot.metadata.generation;
                    self.accept_metadata(&snapshot.metadata);
                    self.finish_operation();
                    if Self::abi_supports_guarded_input(self.abi) {
                        self.guarded_input_lease = Some(GuardedInputLease {
                            metadata: snapshot.metadata.clone(),
                            validated_at: tokio::time::Instant::now(),
                        });
                    }
                    return Ok(snapshot);
                }
                Ok(CaptureAttempt::Unstable(metadata)) => {
                    self.accept_metadata(&metadata);
                    sequence = sequence.wrapping_add(1) & 0x00FF_FFFF;
                    if host_attempt < MAX_HOST_CAPTURE_ATTEMPTS {
                        tokio::time::sleep(CAPTURE_RETRY_DELAY).await;
                    }
                }
                Err(error) => return Err(error),
            }
        }
        self.next_snapshot_sequence = sequence;
        self.finish_operation();
        Err(Error::AutomationScreenUnstable {
            attempts: MAX_HOST_CAPTURE_ATTEMPTS,
        })
    }

    async fn key_event_inner(
        &mut self,
        key: FrontPanelKey,
        phase: KeyPhase,
        sequence: u8,
        expected_command_count: u32,
        expected_seqlock: u32,
    ) -> Result<AutomationMetadata, Error> {
        self.send_key_command(key, phase, sequence).await?;

        let (raw, metadata) = self.read_stable_metadata().await?;
        Self::validate_key_metadata(
            &raw,
            &metadata,
            key,
            phase,
            sequence,
            expected_command_count,
            expected_seqlock,
        )?;
        self.require_same_capture(&metadata)?;
        Ok(metadata)
    }

    /// Checks that a key press has not replaced the last picture of the screen.
    fn require_same_capture(&self, metadata: &AutomationMetadata) -> Result<(), Error> {
        if metadata.generation == self.last_generation {
            Ok(())
        } else {
            Err(mismatch(
                "the radio reports a new picture of the screen after a key press",
                metadata.generation.to_le_bytes().to_vec(),
            ))
        }
    }

    async fn send_key_command(
        &mut self,
        key: FrontPanelKey,
        phase: KeyPhase,
        sequence: u8,
    ) -> Result<(), Error> {
        let request = format!(
            "GM K{:02X},{}{:02X}\r",
            key.as_raw(),
            phase.as_raw(),
            sequence
        );
        let expected = format!(
            "GM K{:02X},{}{:02X}00\r",
            key.as_raw(),
            phase.as_raw(),
            sequence
        );
        self.radio
            .strict_expect(request.as_bytes(), expected.as_bytes())
            .await
    }

    async fn capture_screen_once(
        &mut self,
        sequence: u32,
        expected_command_count: u32,
        expected_seqlock: u32,
    ) -> Result<CaptureAttempt, Error> {
        let request = format!("GM S{sequence:06X}\r");
        let reply = self
            .radio
            .strict_cat_exchange(request.as_bytes(), 13)
            .await?;
        let stable = match reply_status(request.as_bytes(), &reply) {
            Some(b"00") => true,
            Some(b"01") => false,
            _ => {
                return Err(Radio::<T>::strict_protocol_error(
                    "the command again with the status 00 or 01",
                    reply,
                ));
            }
        };

        let metadata_before_raw = self.read_range(METADATA_OFFSET, METADATA_LENGTH).await?;
        let metadata = Self::parse_metadata(&metadata_before_raw, self.abi)?;
        if !stable {
            Self::validate_unstable_snapshot_metadata(
                &metadata_before_raw,
                &metadata,
                sequence,
                self.last_generation,
                expected_command_count,
                expected_seqlock,
            )?;
            let metadata_after_raw = self.read_range(METADATA_OFFSET, METADATA_LENGTH).await?;
            if metadata_after_raw != metadata_before_raw {
                return Err(mismatch(REPORT_CHANGED, metadata_after_raw));
            }
            return Ok(CaptureAttempt::Unstable(metadata));
        }
        Self::validate_snapshot_metadata(
            &metadata_before_raw,
            &metadata,
            sequence,
            self.last_generation.wrapping_add(1),
            expected_command_count,
            expected_seqlock,
        )?;

        let pixels = if metadata.rle_encoded_length == 0 {
            self.read_range(PIXEL_OFFSET, PIXEL_LENGTH).await?
        } else {
            let encoded = self
                .read_range(RLE_OFFSET, metadata.rle_encoded_length)
                .await?;
            Self::decode_rle(&encoded)?
        };
        let metadata_after_raw = self.read_range(METADATA_OFFSET, METADATA_LENGTH).await?;
        if metadata_after_raw != metadata_before_raw {
            return Err(mismatch(REPORT_CHANGED, metadata_after_raw));
        }

        let frame = ScreenFrame::from_rgb565_le(pixels).map_err(|error| {
            mismatch(
                "the picture does not have the size of the screen",
                error.to_string().into_bytes(),
            )
        })?;
        let actual_crc = frame.crc32();
        if actual_crc != metadata.crc32 {
            return Err(mismatch(
                "the picture of the screen does not have the checksum that the radio reports",
                actual_crc.to_le_bytes().to_vec(),
            ));
        }

        Ok(CaptureAttempt::Stable(AutomationSnapshot {
            frame,
            metadata,
        }))
    }

    /// Reads the report of the radio twice, and accepts it only if both are the
    /// same.
    async fn read_stable_metadata(&mut self) -> Result<(Vec<u8>, AutomationMetadata), Error> {
        let first = self.read_range(METADATA_OFFSET, METADATA_LENGTH).await?;
        let metadata = Self::parse_metadata(&first, self.abi)?;
        let second = self.read_range(METADATA_OFFSET, METADATA_LENGTH).await?;
        if first != second {
            return Err(mismatch(REPORT_CHANGED, second));
        }
        if metadata.seqlock & 1 != 0 {
            return Err(mismatch(REPORT_BEING_WRITTEN, first));
        }
        Ok((first, metadata))
    }

    async fn read_range(&mut self, start: u32, total: u32) -> Result<Vec<u8>, Error> {
        self.radio.strict_automation_range(start, total).await
    }

    /// Unpacks a picture: each three bytes are a number of pixels and their color.
    fn decode_rle(encoded: &[u8]) -> Result<Vec<u8>, Error> {
        let mut decoded = Vec::with_capacity(SCREEN_BYTES);
        let (runs, rest) = encoded.as_chunks::<3>();
        for &[count, low, high] in runs {
            for _ in 0..count {
                decoded.extend_from_slice(&[low, high]);
            }
            if count == 0 || decoded.len() > SCREEN_BYTES {
                return Err(mismatch(PICTURE_NOT_UNPACKED, encoded.to_vec()));
            }
        }
        if rest.is_empty() && decoded.len() == SCREEN_BYTES {
            Ok(decoded)
        } else {
            Err(mismatch(PICTURE_NOT_UNPACKED, encoded.to_vec()))
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the fields are checked one after the other, in the order of the report"
    )]
    fn parse_metadata(
        raw: &[u8],
        expected_abi: AutomationAbi,
    ) -> Result<AutomationMetadata, Error> {
        if raw.len() != 256 {
            return Err(mismatch(OTHER_REPORT, raw.to_vec()));
        }

        let magic = Self::metadata_word(raw, 0x00)?;
        let abi_version = Self::metadata_word(raw, 0x04)?;
        let seqlock = Self::metadata_word(raw, 0x08)?;
        let features = Self::metadata_word(raw, 0x0C)?;
        let width = Self::metadata_word(raw, 0x10)?;
        let height = Self::metadata_word(raw, 0x14)?;
        let stride = Self::metadata_word(raw, 0x18)?;
        let pixel_format = Self::metadata_word(raw, 0x1C)?;
        let pixel_length = Self::metadata_word(raw, 0x20)?;
        let pixel_offset = Self::metadata_word(raw, 0x24)?;
        let generation = Self::metadata_word(raw, 0x28)?;
        let capture_result = Self::metadata_word(raw, 0x2C)?;
        let crc32 = Self::metadata_word(raw, 0x30)?;
        let capture_attempts = Self::metadata_word(raw, 0x34)?;
        let command_count = Self::metadata_word(raw, 0x38)?;
        let last_command = Self::metadata_word(raw, 0x3C)?;
        let last_host_sequence = Self::metadata_word(raw, 0x40)?;
        let last_key = Self::metadata_word(raw, 0x44)?;
        let last_phase = Self::metadata_word(raw, 0x48)?;
        let last_key_result = Self::metadata_word(raw, 0x4C)?;
        let framebuffer_address = Self::metadata_word(raw, 0x50)?;
        let snapshot_address = Self::metadata_word(raw, 0x54)?;
        let limits = Self::metadata_word(raw, 0x58)?;
        let rle_magic = Self::metadata_word(raw, 0x5C)?;
        let rle_relative_offset = Self::metadata_word(raw, 0x60)?;
        let rle_encoded_length = Self::metadata_word(raw, 0x64)?;
        let route_ascii = Self::metadata_word(raw, 0x68)?;
        let route_guard_count = Self::metadata_word(raw, 0x6C)?;
        let route_completed_taps = Self::metadata_word(raw, 0x70)?;
        let route_event_mask = Self::metadata_word(raw, 0x74)?;
        let trailing_magic = Self::metadata_word(raw, 0xFC)?;

        let expected_limits =
            u32::from(AUTOMATION_MAX_KEY) | (u32::from(AUTOMATION_MAX_PHASE) << 8);
        let static_valid = magic == AUTOMATION_MAGIC
            && abi_version == u32::from(expected_abi.version)
            && features == u32::from(expected_abi.features)
            && width == FRAME_WIDTH
            && height == FRAME_HEIGHT
            && stride == FRAME_STRIDE
            && pixel_format == PIXEL_FORMAT_RGB565LE
            && pixel_length == PIXEL_LENGTH
            && pixel_offset == METADATA_LENGTH
            && framebuffer_address == FRAMEBUFFER_ADDRESS
            && snapshot_address == SNAPSHOT_ADDRESS
            && limits == expected_limits
            && rle_magic == RLE_MAGIC
            && rle_relative_offset == RLE_RELATIVE_OFFSET
            && rle_encoded_length <= PIXEL_LENGTH
            && (rle_encoded_length == 0 || rle_encoded_length % 3 == 0)
            && trailing_magic == AUTOMATION_MAGIC
            && raw
                .get(0x78..0xFC)
                .is_some_and(|unused| unused.iter().all(|&byte| byte == 0));
        if !static_valid {
            return Err(mismatch(OTHER_REPORT, raw.to_vec()));
        }

        let route_fields = [
            route_ascii,
            route_guard_count,
            route_completed_taps,
            route_event_mask,
        ];
        let route_fields_valid = match last_command {
            COMMAND_GUARDED_DECIMAL_ROUTE => {
                let [first, second, third, high] = route_ascii.to_le_bytes();
                let ascii_digits = [first, second, third];
                let digits_valid = high == 0 && ascii_digits.iter().all(u8::is_ascii_digit);
                let last_digit_index = if last_key_result == RESULT_OK {
                    Some(2_usize)
                } else if last_key_result == RESULT_CONTEXT_CHANGED && route_completed_taps == 0 {
                    Some(0_usize)
                } else {
                    None
                };
                let last_digit_matches = last_digit_index.is_some_and(|index| {
                    ascii_digits
                        .get(index)
                        .and_then(|ascii| ascii.checked_sub(b'0'))
                        .is_some_and(|digit| {
                            digit <= 9 && last_key == u32::from(0x0A_u8.wrapping_add(digit))
                        })
                });
                let outcome_valid = if last_key_result == RESULT_OK {
                    route_guard_count == 1
                        && route_completed_taps == 3
                        && route_event_mask == 0x3F
                        && last_phase == u32::from(KeyPhase::Release.as_raw())
                } else {
                    last_key_result == RESULT_CONTEXT_CHANGED
                        && route_completed_taps == 0
                        && route_guard_count == 1
                        && route_event_mask == 0
                        && last_phase == u32::from(KeyPhase::Press.as_raw())
                };
                digits_valid
                    && last_host_sequence <= 0xFF
                    && rle_encoded_length == 0
                    && last_digit_matches
                    && outcome_valid
            }
            _ => route_fields.iter().all(|&value| value == 0),
        };
        if !route_fields_valid {
            return Err(mismatch(
                "the report of the radio about the last digits contradicts itself",
                raw.to_vec(),
            ));
        }

        Ok(AutomationMetadata {
            seqlock,
            features,
            generation,
            capture_result,
            crc32,
            capture_attempts,
            command_count,
            last_command,
            last_host_sequence,
            last_key,
            last_phase,
            last_key_result,
            rle_encoded_length,
            route_ascii,
            route_guard_count,
            route_completed_taps,
            route_event_mask,
        })
    }

    fn metadata_word(raw: &[u8], offset: usize) -> Result<u32, Error> {
        raw.get(offset..)
            .and_then(<[u8]>::first_chunk)
            .map(|bytes| u32::from_le_bytes(*bytes))
            .ok_or_else(|| mismatch(OTHER_REPORT, raw.to_vec()))
    }

    fn validate_key_metadata(
        raw: &[u8],
        metadata: &AutomationMetadata,
        key: FrontPanelKey,
        phase: KeyPhase,
        sequence: u8,
        expected_command_count: u32,
        expected_seqlock: u32,
    ) -> Result<(), Error> {
        if metadata.seqlock == expected_seqlock
            && metadata.command_count == expected_command_count
            && metadata.last_command == COMMAND_KEY
            && metadata.last_host_sequence == u32::from(sequence)
            && metadata.last_key == u32::from(key.as_raw())
            && metadata.last_phase == u32::from(phase.as_raw())
            && metadata.last_key_result == RESULT_OK
        {
            Ok(())
        } else {
            Err(mismatch(
                "the radio does not report the key press that it confirmed, so the key may still \
                 be down",
                raw.to_vec(),
            ))
        }
    }

    fn validate_guarded_context_changed_metadata(
        raw: &[u8],
        metadata: &AutomationMetadata,
        key: FrontPanelKey,
        sequence: u8,
        expected_command_count: u32,
        expected_seqlock: u32,
    ) -> Result<(), Error> {
        if metadata.seqlock == expected_seqlock
            && metadata.command_count == expected_command_count
            && metadata.last_command == COMMAND_GUARDED_KEY
            && metadata.last_host_sequence == u32::from(sequence)
            && metadata.last_key == u32::from(key.as_raw())
            && metadata.last_phase == u32::from(KeyPhase::Press.as_raw())
            && metadata.last_key_result == RESULT_CONTEXT_CHANGED
        {
            Ok(())
        } else {
            Err(mismatch(
                "the radio does not report the refusal of the key that it answered, so the key \
                 may be down",
                raw.to_vec(),
            ))
        }
    }

    fn validate_guarded_decimal_route_metadata(
        raw: &[u8],
        metadata: AutomationMetadata,
        lease: &GuardedInputLease,
        route: GuardedDecimalRoute,
        sequence: u8,
        answer: GuardedKeyResult,
        expected_command_count: u32,
        expected_seqlock: u32,
    ) -> Result<GuardedDecimalRouteReceipt, Error> {
        let fits_answer = match answer {
            GuardedKeyResult::Dispatched => {
                metadata.route_guard_count == 1
                    && metadata.route_completed_taps == 3
                    && metadata.route_event_mask == 0x3F
                    && route
                        .key_at(2)
                        .is_some_and(|key| metadata.last_key == u32::from(key.as_raw()))
                    && metadata.last_phase == u32::from(KeyPhase::Release.as_raw())
                    && metadata.last_key_result == RESULT_OK
            }
            GuardedKeyResult::ContextChanged => {
                let refused_key_matches = route
                    .key_at(0)
                    .is_some_and(|key| metadata.last_key == u32::from(key.as_raw()));
                metadata.route_completed_taps == 0
                    && metadata.route_guard_count == 1
                    && metadata.route_event_mask == 0
                    && refused_key_matches
                    && metadata.last_phase == u32::from(KeyPhase::Press.as_raw())
                    && metadata.last_key_result == RESULT_CONTEXT_CHANGED
            }
        };
        if metadata.seqlock != expected_seqlock
            || metadata.command_count != expected_command_count
            || metadata.last_command != COMMAND_GUARDED_DECIMAL_ROUTE
            || metadata.last_host_sequence != u32::from(sequence)
            || metadata.route_ascii != route.packed_ascii()
            || metadata.rle_encoded_length != 0
            || !fits_answer
        {
            return Err(mismatch(
                "the radio does not report the digits as it answered, so they may have been \
                 entered",
                raw.to_vec(),
            ));
        }
        Self::validate_guarded_frame_receipt(raw, &metadata, lease)?;
        // The report has these numbers, or it would have been refused above.
        let (completed_taps, event_mask) = match answer {
            GuardedKeyResult::Dispatched => (3, 0x3F),
            GuardedKeyResult::ContextChanged => (0, 0),
        };
        Ok(GuardedDecimalRouteReceipt {
            route,
            sequence,
            guard_count: 1,
            completed_taps,
            event_mask,
            metadata,
        })
    }

    fn validate_guarded_frame_receipt(
        raw: &[u8],
        metadata: &AutomationMetadata,
        lease: &GuardedInputLease,
    ) -> Result<(), Error> {
        if metadata.generation == lease.metadata.generation
            && metadata.crc32 == lease.metadata.crc32
            && metadata.capture_result == lease.metadata.capture_result
        {
            Ok(())
        } else {
            Err(mismatch(
                "the radio no longer has the picture that a guarded key is compared with",
                raw.to_vec(),
            ))
        }
    }

    fn validate_guarded_snapshot_state_unchanged(
        raw: &[u8],
        metadata: &AutomationMetadata,
        before: &AutomationMetadata,
    ) -> Result<(), Error> {
        if metadata.generation == before.generation
            && metadata.capture_result == before.capture_result
            && metadata.crc32 == before.crc32
            && metadata.capture_attempts == before.capture_attempts
            && metadata.rle_encoded_length == 0
        {
            Ok(())
        } else {
            Err(mismatch(
                "the radio reports a picture of the screen after it refused a key",
                raw.to_vec(),
            ))
        }
    }

    fn validate_snapshot_metadata(
        raw: &[u8],
        metadata: &AutomationMetadata,
        sequence: u32,
        expected_generation: u32,
        expected_command_count: u32,
        expected_seqlock: u32,
    ) -> Result<(), Error> {
        if metadata.seqlock == expected_seqlock
            && metadata.command_count == expected_command_count
            && metadata.last_command == COMMAND_SNAPSHOT
            && metadata.last_host_sequence == sequence
            && metadata.capture_result == RESULT_OK
            && (1..=MAX_CAPTURE_ATTEMPTS).contains(&metadata.capture_attempts)
            && metadata.generation == expected_generation
        {
            Ok(())
        } else {
            Err(mismatch(
                "the radio does not report the picture of the screen that it confirmed",
                raw.to_vec(),
            ))
        }
    }

    fn validate_unstable_snapshot_metadata(
        raw: &[u8],
        metadata: &AutomationMetadata,
        sequence: u32,
        expected_generation: u32,
        expected_command_count: u32,
        expected_seqlock: u32,
    ) -> Result<(), Error> {
        if metadata.seqlock == expected_seqlock
            && metadata.command_count == expected_command_count
            && metadata.last_command == COMMAND_SNAPSHOT
            && metadata.last_host_sequence == sequence
            && metadata.capture_result == RESULT_UNSTABLE
            && metadata.capture_attempts == MAX_CAPTURE_ATTEMPTS
            && metadata.generation == expected_generation
            && metadata.crc32 == 0
            && metadata.rle_encoded_length == 0
        {
            Ok(())
        } else {
            Err(mismatch(
                "the radio answered that its screen had changed, but does not report it",
                raw.to_vec(),
            ))
        }
    }

    const fn require_valid(&self) -> Result<(), Error> {
        if self.valid {
            Ok(())
        } else {
            Err(Error::AutomationSessionEnded)
        }
    }

    /// Ends the session before the first CAT command of a call, so that it stays
    /// ended if the future of the call is dropped. [`Self::resume`] takes it up
    /// again. The commands themselves mark the radio for a recovery.
    fn suspend(&mut self) -> Result<(), Error> {
        self.require_valid()?;
        self.valid = false;
        Ok(())
    }

    /// Takes the session up again if the radio has answered every CAT command and
    /// takes more of them. In KISS mode it does not.
    const fn resume(&mut self) {
        self.valid = !self.radio.cat_recovery_required();
    }

    const fn begin_operation(&mut self) {
        self.valid = false;
        self.guarded_input_lease = None;
        self.radio.gm_poisoned = true;
        self.radio.desynced = true;
    }

    const fn finish_operation(&mut self) {
        self.radio.desynced = false;
        self.radio.gm_poisoned = false;
        self.valid = true;
    }

    const fn accept_metadata(&mut self, metadata: &AutomationMetadata) {
        self.last_command_count = metadata.command_count;
        self.last_seqlock = metadata.seqlock;
    }
}

impl<T: Transport> Radio<T> {
    /// Checks that the radio runs the firmware `1.03.AZM`, and opens a session for
    /// its screen and its keys.
    ///
    /// Reads the model, the version and the added parts of the firmware, and
    /// compares them with the known ones. This changes nothing on the radio, but a
    /// capture of an earlier session no longer serves for guarded keys.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command),
    /// [`Error::OtherModel`] if the radio is no TH-D75, [`Error::Protocol`] if a
    /// part of the firmware differs, and [`Error::AutomationMismatch`] if its
    /// report does. If the check has started and failed, CAT commands stay blocked
    /// until [`Radio::recover_cat`] succeeds.
    pub async fn open_automation_session(&mut self) -> Result<AutomationSession<'_, T>, Error> {
        self.require_no_open_exchange()?;

        self.gm_poisoned = true;
        self.desynced = true;
        let result = async {
            self.require_strict_quiet().await?;
            self.require_model().await?;
            self.strict_expect(b"FV\r", EXPECTED_FIRMWARE_FRAME).await?;
            self.require_strict_quiet().await?;

            self.attest_automation_bytes("V1.03.AZM", READ_HOOK_ATTESTATION_OFFSET, &[0xC0])
                .await?;
            self.attest_automation_bytes(
                "V1.03.AZM",
                DISPATCH_ATTESTATION_OFFSET,
                DISPATCH_ATTESTATION,
            )
            .await?;
            self.attest_automation_bytes(
                "V1.03.AZM",
                ADAPTER_ATTESTATION_OFFSET,
                ADAPTER_ATTESTATION,
            )
            .await?;
            self.attest_automation_bytes("V1.03.AZM", BOUND_ATTESTATION_OFFSET, BOUND_ATTESTATION)
                .await?;
            self.attest_automation_bytes(
                "V1.03.AZM",
                READ_HOOK_ATTESTATION_OFFSET,
                READ_HOOK_ATTESTATION,
            )
            .await?;
            self.attest_automation_bytes(
                "V1.03.AZM",
                AUTOMATION_RUNTIME_OFFSET,
                AUTOMATION_RUNTIME,
            )
            .await?;

            self.strict_expect(ABI_QUERY, ABI_REPLY).await?;
            self.strict_checkpoint().await?;
            self.strict_expect(CROSSING_READ, CROSSING_REFUSAL).await?;
            self.strict_checkpoint().await?;

            let first = self
                .strict_automation_range(METADATA_OFFSET, METADATA_LENGTH)
                .await?;
            let metadata = AutomationSession::<T>::parse_metadata(&first, EXPECTED_ABI)?;
            let second = self
                .strict_automation_range(METADATA_OFFSET, METADATA_LENGTH)
                .await?;
            if first != second {
                return Err(mismatch(REPORT_CHANGED, second));
            }
            if metadata.seqlock & 1 != 0 {
                return Err(mismatch(REPORT_BEING_WRITTEN, first));
            }
            Ok(metadata)
        }
        .await;

        match result {
            Ok(metadata) => {
                self.desynced = false;
                self.gm_poisoned = false;
                self.record_cat_response();
                self.firmware_version = Some(crate::types::FirmwareIdentity::new(
                    super::AZIMUTH_AUTOMATION_FIRMWARE,
                )?);
                Ok(AutomationSession {
                    radio: self,
                    abi: EXPECTED_ABI,
                    valid: true,
                    next_key_sequence: 0,
                    next_snapshot_sequence: 0,
                    last_generation: metadata.generation,
                    last_command_count: metadata.command_count,
                    last_seqlock: metadata.seqlock,
                    guarded_input_lease: None,
                })
            }
            Err(error) => Err(error),
        }
    }

    async fn attest_automation_bytes(
        &mut self,
        revision: &'static str,
        start: u32,
        expected: &[u8],
    ) -> Result<(), Error> {
        let mut offset = start;
        for chunk in expected.chunks(256) {
            let length = u16::try_from(chunk.len()).unwrap_or(u16::MAX);
            let actual = self
                .strict_gm_read(MemoryReadOffset::new(offset)?, ReadLen::new(length)?)
                .await?;
            if actual != chunk {
                return Err(Self::strict_protocol_error(
                    &format!("the bytes of {revision} at 0x{offset:06X}"),
                    actual,
                ));
            }
            self.strict_checkpoint().await?;
            offset = offset.saturating_add(u32::from(length));
        }
        Ok(())
    }

    /// Reads `total` bytes of the report or of the picture, and nothing else of the
    /// memory.
    async fn strict_automation_range(&mut self, start: u32, total: u32) -> Result<Vec<u8>, Error> {
        let end = start.saturating_add(total);
        let in_report_or_picture = start >= METADATA_OFFSET && end <= RAW_APERTURE_END;
        let in_packed_picture = start >= RLE_OFFSET && end <= RLE_APERTURE_END;
        if total == 0 || !(in_report_or_picture || in_packed_picture) {
            return Err(Self::strict_protocol_error(
                "addresses of the report or the picture",
                format!("0x{start:06X}..0x{end:06X}").into_bytes(),
            ));
        }
        let mut output = Vec::new();
        let mut offset = start;
        while offset < end {
            let length = u16::try_from(end - offset).unwrap_or(u16::MAX).min(256);
            let bytes = self
                .strict_gm_read(MemoryReadOffset::new(offset)?, ReadLen::new(length)?)
                .await?;
            output.extend_from_slice(&bytes);
            offset = offset.saturating_add(u32::from(length));
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        ABI_QUERY, ABI_REPLY, ADAPTER_ATTESTATION, ADAPTER_ATTESTATION_OFFSET, AUTOMATION_MAGIC,
        AUTOMATION_MAX_KEY, AUTOMATION_MAX_PHASE, AUTOMATION_RUNTIME, AUTOMATION_RUNTIME_OFFSET,
        AutomationAbi, AutomationSession, AutomationSnapshot, BOUND_ATTESTATION,
        BOUND_ATTESTATION_OFFSET, COMMAND_GUARDED_DECIMAL_ROUTE, COMMAND_GUARDED_KEY, COMMAND_KEY,
        COMMAND_SNAPSHOT, CROSSING_READ, CROSSING_REFUSAL, DISPATCH_ATTESTATION,
        DISPATCH_ATTESTATION_OFFSET, EXPECTED_ABI, FRAME_HEIGHT, FRAME_STRIDE, FRAME_WIDTH,
        FRAMEBUFFER_ADDRESS, FrontPanelKey, GUARDED_ROUTE_MAX_DURATION, GUARDED_SNAPSHOT_MAX_AGE,
        GuardedDecimalRoute, GuardedDecimalRouteOutcome, GuardedInputLease, GuardedKeyError,
        GuardedKeyOutcome, GuardedKeyOutcomeKind, GuardedKeyResult, IfTapConfig, IfTapSavedState,
        KeyPhase, MAX_CAPTURE_ATTEMPTS, METADATA_LENGTH, METADATA_OFFSET, PIXEL_FORMAT_RGB565LE,
        PIXEL_LENGTH, PIXEL_OFFSET, RAW_APERTURE_END, READ_HOOK_ATTESTATION,
        READ_HOOK_ATTESTATION_OFFSET, REPORT_CHANGED, RESULT_CONTEXT_CHANGED, RESULT_OK,
        RLE_APERTURE_END, RLE_MAGIC, RLE_OFFSET, RLE_RELATIVE_OFFSET, SNAPSHOT_ADDRESS,
        TncDataBand, reply_status,
    };
    use crate::IfTapRestoreStep;
    use crate::error::Error;
    use crate::protocol::memread::encode_hex_upper;
    use crate::radio::tests::assert_tells_recovery;
    use crate::radio::{BinaryProtocolProof, CatState, Radio};
    use crate::screen::{SCREEN_BYTES, ScreenFrame};
    use crate::types::{Frequency, OperatingMode, StepSize, UsbAudioOutput};
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn qualification_rejects_untrusted_cat_boundaries_before_io() -> TestResult {
        for cat_state in [
            CatState::RecoveryRequired,
            CatState::BinaryProven(BinaryProtocolProof::Mmdvm),
        ] {
            let mut radio = Radio::new(MockTransport::new());
            radio.cat_state = cat_state;

            let result = radio.open_automation_session().await;

            assert!(matches!(result, Err(Error::CatRecoveryRequired)));
            assert!(!radio.gm_poisoned);
            assert!(!radio.desynced);
        }
        Ok(())
    }

    #[derive(Debug, Clone, Copy)]
    struct MetadataFixture {
        seqlock: u32,
        generation: u32,
        capture_result: u32,
        crc32: u32,
        capture_attempts: u32,
        command_count: u32,
        last_command: u32,
        last_host_sequence: u32,
        last_key: u32,
        last_phase: u32,
        last_key_result: u32,
        rle_encoded_length: u32,
        route_ascii: u32,
        route_guard_count: u32,
        route_completed_taps: u32,
        route_event_mask: u32,
    }

    impl Default for MetadataFixture {
        fn default() -> Self {
            Self {
                seqlock: 0,
                generation: 0,
                capture_result: 1,
                crc32: 0,
                capture_attempts: 0,
                command_count: 0,
                last_command: 0,
                last_host_sequence: 0,
                last_key: 0,
                last_phase: 0,
                last_key_result: 0,
                rle_encoded_length: 0,
                route_ascii: 0,
                route_guard_count: 0,
                route_completed_taps: 0,
                route_event_mask: 0,
            }
        }
    }

    fn put_word(raw: &mut [u8], offset: usize, value: u32) -> TestResult {
        let end = offset.checked_add(4).ok_or("metadata offset overflow")?;
        raw.get_mut(offset..end)
            .ok_or("metadata fixture field is out of range")?
            .copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn metadata_bytes(fixture: MetadataFixture) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        metadata_bytes_for(EXPECTED_ABI, fixture)
    }

    fn metadata_bytes_for(
        abi: AutomationAbi,
        fixture: MetadataFixture,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut raw = vec![0_u8; 256];
        put_word(&mut raw, 0x00, AUTOMATION_MAGIC)?;
        put_word(&mut raw, 0x04, u32::from(abi.version))?;
        put_word(&mut raw, 0x08, fixture.seqlock)?;
        put_word(&mut raw, 0x0C, u32::from(abi.features))?;
        put_word(&mut raw, 0x10, FRAME_WIDTH)?;
        put_word(&mut raw, 0x14, FRAME_HEIGHT)?;
        put_word(&mut raw, 0x18, FRAME_STRIDE)?;
        put_word(&mut raw, 0x1C, PIXEL_FORMAT_RGB565LE)?;
        put_word(&mut raw, 0x20, PIXEL_LENGTH)?;
        put_word(&mut raw, 0x24, METADATA_LENGTH)?;
        put_word(&mut raw, 0x28, fixture.generation)?;
        put_word(&mut raw, 0x2C, fixture.capture_result)?;
        put_word(&mut raw, 0x30, fixture.crc32)?;
        put_word(&mut raw, 0x34, fixture.capture_attempts)?;
        put_word(&mut raw, 0x38, fixture.command_count)?;
        put_word(&mut raw, 0x3C, fixture.last_command)?;
        put_word(&mut raw, 0x40, fixture.last_host_sequence)?;
        put_word(&mut raw, 0x44, fixture.last_key)?;
        put_word(&mut raw, 0x48, fixture.last_phase)?;
        put_word(&mut raw, 0x4C, fixture.last_key_result)?;
        put_word(&mut raw, 0x50, FRAMEBUFFER_ADDRESS)?;
        put_word(&mut raw, 0x54, SNAPSHOT_ADDRESS)?;
        put_word(
            &mut raw,
            0x58,
            u32::from(AUTOMATION_MAX_KEY) | (u32::from(AUTOMATION_MAX_PHASE) << 8),
        )?;
        put_word(&mut raw, 0x5C, RLE_MAGIC)?;
        put_word(&mut raw, 0x60, RLE_RELATIVE_OFFSET)?;
        put_word(&mut raw, 0x64, fixture.rle_encoded_length)?;
        put_word(&mut raw, 0x68, fixture.route_ascii)?;
        put_word(&mut raw, 0x6C, fixture.route_guard_count)?;
        put_word(&mut raw, 0x70, fixture.route_completed_taps)?;
        put_word(&mut raw, 0x74, fixture.route_event_mask)?;
        put_word(&mut raw, 0xFC, AUTOMATION_MAGIC)?;
        Ok(raw)
    }

    fn reply(offset: u32, data: &[u8]) -> Vec<u8> {
        format!("GM {offset:06X},{}\r", encode_hex_upper(data)).into_bytes()
    }

    fn queue_range(
        mock: &mut MockTransport,
        start: u32,
        data: &[u8],
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut cursor = start;
        for chunk in data.chunks(256) {
            let wire_length = if chunk.len() == 256 { 0 } else { chunk.len() };
            let request = format!("GM {cursor:06X},{wire_length:02X}\r");
            mock.expect(request.as_bytes(), reply(cursor, chunk));
            cursor = cursor
                .checked_add(u32::try_from(chunk.len())?)
                .ok_or("mock range cursor overflow")?;
        }
        Ok(())
    }

    fn queue_attestation(
        mock: &mut MockTransport,
        start: u32,
        expected: &[u8],
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut cursor = start;
        for chunk in expected.chunks(256) {
            queue_range(mock, cursor, chunk)?;
            mock.expect(b"ID\r", b"ID TH-D75\r");
            cursor = cursor
                .checked_add(u32::try_from(chunk.len())?)
                .ok_or("mock attestation cursor overflow")?;
        }
        Ok(())
    }

    fn queue_qualification(
        mock: &mut MockTransport,
        metadata: &[u8],
    ) -> Result<(), Box<dyn std::error::Error>> {
        mock.pend_when_empty();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        queue_attestation(mock, READ_HOOK_ATTESTATION_OFFSET, &[0xC0])?;
        queue_attestation(mock, DISPATCH_ATTESTATION_OFFSET, DISPATCH_ATTESTATION)?;
        queue_attestation(mock, ADAPTER_ATTESTATION_OFFSET, ADAPTER_ATTESTATION)?;
        queue_attestation(mock, BOUND_ATTESTATION_OFFSET, BOUND_ATTESTATION)?;
        queue_attestation(mock, READ_HOOK_ATTESTATION_OFFSET, READ_HOOK_ATTESTATION)?;
        queue_attestation(mock, AUTOMATION_RUNTIME_OFFSET, AUTOMATION_RUNTIME)?;
        mock.expect(ABI_QUERY, ABI_REPLY);
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(CROSSING_READ, CROSSING_REFUSAL);
        mock.expect(b"ID\r", b"ID TH-D75\r");
        queue_range(mock, METADATA_OFFSET, metadata)?;
        queue_range(mock, METADATA_OFFSET, metadata)?;
        Ok(())
    }

    fn direct_session(
        radio: &mut Radio<MockTransport>,
        generation: u32,
    ) -> AutomationSession<'_, MockTransport> {
        direct_session_with_receipt(radio, generation, 0, 0)
    }

    fn direct_session_with_receipt(
        radio: &mut Radio<MockTransport>,
        generation: u32,
        command_count: u32,
        seqlock: u32,
    ) -> AutomationSession<'_, MockTransport> {
        AutomationSession {
            radio,
            abi: EXPECTED_ABI,
            valid: true,
            next_key_sequence: 0,
            next_snapshot_sequence: 0,
            last_generation: generation,
            last_command_count: command_count,
            last_seqlock: seqlock,
            guarded_input_lease: None,
        }
    }

    fn automation_snapshot(
        generation: u32,
        command_count: u32,
        seqlock: u32,
    ) -> Result<AutomationSnapshot, Box<dyn std::error::Error>> {
        let (pixels, crc32) = zero_frame()?;
        let raw = metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                seqlock,
                generation,
                capture_result: RESULT_OK,
                crc32,
                capture_attempts: 1,
                command_count,
                last_command: COMMAND_SNAPSHOT,
                ..MetadataFixture::default()
            },
        )?;
        Ok(AutomationSnapshot {
            frame: ScreenFrame::from_rgb565_le(pixels)?,
            metadata: AutomationSession::<MockTransport>::parse_metadata(&raw, EXPECTED_ABI)?,
        })
    }

    fn direct_automation_session<'a>(
        radio: &'a mut Radio<MockTransport>,
        snapshot: &AutomationSnapshot,
    ) -> AutomationSession<'a, MockTransport> {
        AutomationSession {
            radio,
            abi: EXPECTED_ABI,
            valid: true,
            next_key_sequence: 0,
            next_snapshot_sequence: 0,
            last_generation: snapshot.metadata.generation,
            last_command_count: snapshot.metadata.command_count,
            last_seqlock: snapshot.metadata.seqlock,
            guarded_input_lease: Some(GuardedInputLease {
                metadata: snapshot.metadata.clone(),
                validated_at: tokio::time::Instant::now(),
            }),
        }
    }

    fn direct_automation_session_without_snapshot(
        radio: &mut Radio<MockTransport>,
    ) -> AutomationSession<'_, MockTransport> {
        AutomationSession {
            radio,
            abi: EXPECTED_ABI,
            valid: true,
            next_key_sequence: 0,
            next_snapshot_sequence: 0,
            last_generation: 0,
            last_command_count: 0,
            last_seqlock: 0,
            guarded_input_lease: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_of_kiss_mode_keeps_the_session_and_success_ends_it() -> TestResult {
        let mut mock = MockTransport::new();
        // Band A is in DR mode.
        mock.expect(b"TN\r", b"TN 0,0\r");
        mock.expect(b"TN 2,0\r", b"N\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"MD 0\r", b"MD 0,7\r");
        // The other interface gets the packets.
        mock.expect(b"TN\r", b"TN 0,0\r");
        mock.expect(b"TN 2,0\r", b"TN 2,0\r");
        mock.expect(b"\xC0\xFF\xC0", b"");
        mock.expect(b"TN\r", b"?\r");
        mock.expect(b"TN\r", b"TN 2,0\r");
        mock.expect(b"TN 0,0\r", b"TN 0,0\r");
        // This one gets them.
        mock.expect(b"TN\r", b"TN 0,0\r");
        mock.expect(b"TN 2,0\r", b"TN 2,0\r");
        mock.expect(b"\xC0\xFF\xC0", b"");
        mock.expect(b"TN\r", b"TN 0,0\r");
        mock.expect(b"TN 2,0\r", b"TN 2,0\r");
        let mut radio = Radio::new(mock);

        let mut session = direct_automation_session_without_snapshot(&mut radio);
        let refused = session.transition_to_kiss(TncDataBand::A).await;
        assert!(
            matches!(refused, Err(Error::KissNeedsFm { .. })),
            "{refused:?}"
        );
        assert!(session.is_valid(), "after a refusal");
        let elsewhere = session.transition_to_kiss(TncDataBand::A).await;
        assert!(
            matches!(elsewhere, Err(Error::KissOnOtherPort)),
            "{elsewhere:?}"
        );
        assert!(session.is_valid(), "while the other interface has packets");
        session.transition_to_kiss(TncDataBand::A).await?;
        assert!(!session.is_valid(), "KISS mode ends the session");

        let transport = radio.into_kiss_session()?.into_transport();
        transport.assert_complete();
        Ok(())
    }

    fn queue_if_tap_entry(mock: &mut MockTransport) {
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"BC 1\r", b"BC 1\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"DL 1\r", b"DL 1\r");
        mock.expect(b"DL\r", b"DL 1\r");
        mock.expect(b"SF 1,0\r", b"SF 1,0\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"MD 1,4\r", b"MD 1,4\r");
        mock.expect(b"MD 1\r", b"MD 1,4\r");
        mock.expect(b"SQ 1,0\r", b"SQ 1,0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,0\r");
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");
    }

    fn queue_if_tap_retune_to_145_025(mock: &mut MockTransport) {
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,0\r");
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        for frequency in [
            145_005_000,
            145_010_000,
            145_015_000,
            145_020_000,
            145_025_000,
        ] {
            mock.expect(b"UP\r", b"UP\r");
            mock.expect(b"FQ 1\r", format!("FQ 1,{frequency:010}\r").as_bytes());
        }
        mock.expect(b"IO 1\r", b"IO 1\r");
        mock.expect(b"IO\r", b"IO 1\r");
    }

    fn queue_if_tap_restore_from_145_025(mock: &mut MockTransport) {
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"SF 1,5\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145025000\r");
        mock.expect(b"BC\r", b"BC 1\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145012500\r");
        mock.expect(b"DW\r", b"DW\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"SQ 1,2\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"DL 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"BC 0\r");
        mock.expect(b"BC\r", b"BC 0\r");
    }

    fn queue_if_tap_clean_rejection_and_exact_rollback(mock: &mut MockTransport) {
        mock.expect(b"VM 1\r", b"VM 1,0\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"BC 1\r", b"N\r");
        mock.expect(b"BC\r", b"BC 0\r");
        mock.expect(b"IO 0\r", b"IO 0\r");
        mock.expect(b"IO\r", b"IO 0\r");
        mock.expect(b"SF 1,5\r", b"N\r");
        mock.expect(b"SF 1\r", b"SF 1,5\r");
        mock.expect(b"FQ 1\r", b"FQ 1,0145000000\r");
        mock.expect(b"SQ 1,2\r", b"N\r");
        mock.expect(b"SQ 1\r", b"SQ 1,2\r");
        mock.expect(b"MD 1,0\r", b"MD 1,0\r");
        mock.expect(b"MD 1\r", b"MD 1,0\r");
        mock.expect(b"DL 0\r", b"N\r");
        mock.expect(b"DL\r", b"DL 0\r");
        mock.expect(b"BC 0\r", b"N\r");
        mock.expect(b"BC\r", b"BC 0\r");
    }

    #[tokio::test]
    async fn if_tap_lifecycle_retains_one_attested_session_without_requalification() -> TestResult {
        let mut mock = MockTransport::new();
        queue_if_tap_entry(&mut mock);
        queue_if_tap_retune_to_145_025(&mut mock);
        queue_if_tap_restore_from_145_025(&mut mock);
        let snapshot = automation_snapshot(9, 14, 28)?;
        let mut radio = Radio::new(mock);

        let mut session = direct_automation_session(&mut radio, &snapshot);
        let saved = session
            .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?.with_step(StepSize::Hz5000))
            .await?;
        assert!(session.guarded_input_lease.is_none());
        assert!(session.is_valid());

        let landed = session
            .retune_if_tap(
                &saved,
                Frequency::new(145_025_000),
                UsbAudioOutput::IntermediateFrequency,
            )
            .await?;
        assert_eq!(landed.as_hz(), 145_025_000);
        assert!(session.is_valid());

        let report = session.restore_if_tap(saved).await;
        assert!(report.is_complete(), "exact restore failed: {report:?}");
        assert!(session.is_valid());

        radio.transport.assert_complete();
        let qualification_commands = radio
            .transport
            .writes()
            .iter()
            .filter(|command| {
                command.as_slice() == b"ID\r"
                    || command.as_slice() == b"FV\r"
                    || command.starts_with(b"GM ")
            })
            .count();
        assert_eq!(
            qualification_commands, 0,
            "IF prepare/retune/restore must not repeat firmware qualification"
        );
        Ok(())
    }

    #[tokio::test]
    async fn malformed_if_entry_poisons_the_attested_session_and_refuses_followup() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VM 1\r", b"VM malformed\r");
        let mut radio = Radio::new(mock);
        let mut session = direct_automation_session_without_snapshot(&mut radio);

        let result = session
            .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?)
            .await;
        let Err(error) = result else {
            return Err("malformed IF entry unexpectedly succeeded".into());
        };
        assert!(matches!(*error.source, Error::Protocol(_)));
        assert!(!session.is_valid());
        let writes_before_followup = session.radio.transport.writes().len();
        let followup = session.capture_screen().await;
        let Err(error @ Error::AutomationSessionEnded) = followup else {
            return Err(format!("the session has ended: {followup:?}").into());
        };
        assert_tells_recovery(&error, session.radio);
        assert_eq!(
            session.radio.transport.writes().len(),
            writes_before_followup,
            "a poisoned session must refuse follow-up automation before I/O"
        );
        session.radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn malformed_if_restore_poisons_the_attested_session_and_refuses_followup() -> TestResult
    {
        let mut mock = MockTransport::new();
        queue_if_tap_entry(&mut mock);
        mock.expect(b"IO 0\r", b"IO malformed\r");
        let mut radio = Radio::new(mock);
        let mut session = direct_automation_session_without_snapshot(&mut radio);
        let saved = session
            .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?.with_step(StepSize::Hz5000))
            .await?;

        let report = session.restore_if_tap(saved).await;
        assert!(!report.is_complete());
        assert!(!session.is_valid());
        let writes_before_followup = session.radio.transport.writes().len();
        assert!(matches!(
            session.capture_screen().await,
            Err(Error::AutomationSessionEnded)
        ));
        assert_eq!(
            session.radio.transport.writes().len(),
            writes_before_followup,
            "a poisoned session must refuse follow-up automation before I/O"
        );
        session.radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn clean_if_rejection_with_exact_rollback_keeps_attested_session_valid() -> TestResult {
        let mut mock = MockTransport::new();
        queue_if_tap_clean_rejection_and_exact_rollback(&mut mock);
        let snapshot = automation_snapshot(4, 8, 16)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_automation_session(&mut radio, &snapshot);

        let result = session
            .enter_if_tap(IfTapConfig::new(OperatingMode::Usb)?.with_step(StepSize::Hz5000))
            .await;
        let Err(error) = result else {
            return Err("unavailable IF entry unexpectedly succeeded".into());
        };
        assert!(matches!(
            *error.source,
            Error::NotAvailableInCurrentMode { .. }
        ));
        assert!(error.rollback.is_complete());
        assert!(error.snapshot.is_none());
        assert!(session.is_valid());
        assert!(session.guarded_input_lease.is_none());
        session.radio.transport.assert_complete();
        Ok(())
    }

    /// The calls of a session that send CAT commands.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum CatCall {
        RecoveryState,
        Kiss,
        EnterIfTap,
        RetuneIfTap,
        RestoreIfTap,
    }

    impl CatCall {
        const ALL: [Self; 5] = [
            Self::RecoveryState,
            Self::Kiss,
            Self::EnterIfTap,
            Self::RetuneIfTap,
            Self::RestoreIfTap,
        ];

        const fn first_command(self) -> &'static [u8] {
            match self {
                Self::RecoveryState => b"AE\r",
                Self::Kiss => b"TN\r",
                Self::EnterIfTap => b"VM 1\r",
                Self::RetuneIfTap => b"FQ 1\r",
                Self::RestoreIfTap => b"IO 0\r",
            }
        }

        /// Runs the call, and returns whether it was refused because the session has
        /// ended. `saved` is from an IF session.
        async fn is_refused(
            self,
            session: &mut AutomationSession<'_, MockTransport>,
            saved: IfTapSavedState,
        ) -> Result<bool, crate::error::ValidationError> {
            Ok(match self {
                Self::RecoveryState => matches!(
                    session.aprs_recovery_state().await,
                    Err(Error::AutomationSessionEnded)
                ),
                Self::Kiss => matches!(
                    session.transition_to_kiss(TncDataBand::A).await,
                    Err(Error::AutomationSessionEnded)
                ),
                Self::EnterIfTap => {
                    let config = IfTapConfig::new(OperatingMode::Usb)?;
                    session.enter_if_tap(config).await.is_err_and(|error| {
                        matches!(*error.source, Error::AutomationSessionEnded)
                            && error.rollback.is_complete()
                            && error.snapshot.is_none()
                    })
                }
                Self::RetuneIfTap => {
                    let target = Frequency::new(145_025_000);
                    let output = UsbAudioOutput::IntermediateFrequency;
                    matches!(
                        session.retune_if_tap(&saved, target, output).await,
                        Err(Error::AutomationSessionEnded)
                    )
                }
                Self::RestoreIfTap => {
                    let report = session.restore_if_tap(saved).await;
                    !report.not_attempted().is_empty()
                        && matches!(
                            report.failures(),
                            [(
                                IfTapRestoreStep::MatchSnapshot,
                                Error::AutomationSessionEnded
                            )]
                        )
                }
            })
        }
    }

    /// If the call were not the end of the session, `tap_key` would take the late
    /// reply for the one to its press, and the key would stay down.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_call_ends_the_session_before_a_key_is_pressed() -> TestResult {
        for call in CatCall::ALL {
            let mut mock = MockTransport::new();
            queue_if_tap_entry(&mut mock);
            mock.expect_hang(call.first_command());
            let mut radio = Radio::new(mock);
            let mut session = direct_automation_session_without_snapshot(&mut radio);
            let config = IfTapConfig::new(OperatingMode::Usb)?.with_step(StepSize::Hz5000);
            let saved = session.enter_if_tap(config).await?;
            if call == CatCall::EnterIfTap {
                // Another session can only begin after this one.
                session.radio.if_tap_saved = None;
            }

            let waits = call.is_refused(&mut session, saved.clone());
            let dropped = tokio::time::timeout(Duration::from_secs(1), waits).await;
            assert!(dropped.is_err(), "{call:?} waits for a reply");
            assert!(!session.is_valid(), "{call:?} ends the session");

            let key = session.tap_key(FrontPanelKey::Menu).await;
            assert!(
                matches!(key, Err(Error::AutomationSessionEnded)),
                "{call:?}: {key:?}"
            );
            for later in CatCall::ALL {
                assert!(
                    later.is_refused(&mut session, saved.clone()).await?,
                    "{later:?} after {call:?}"
                );
            }
            assert!(radio.cat_recovery_required(), "{call:?} blocks CAT");
            radio.transport.assert_complete();
        }
        Ok(())
    }

    fn zero_frame() -> Result<(Vec<u8>, u32), Box<dyn std::error::Error>> {
        let bytes = vec![0_u8; SCREEN_BYTES];
        let crc = ScreenFrame::from_rgb565_le(bytes.clone())?.crc32();
        Ok((bytes, crc))
    }

    fn encode_solid_frame(low: u8, high: u8) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut pixels_remaining = SCREEN_BYTES / 2;
        let mut encoded = Vec::new();
        while pixels_remaining > 0 {
            let run = pixels_remaining.min(255);
            encoded.extend_from_slice(&[u8::try_from(run)?, low, high]);
            pixels_remaining -= run;
        }
        Ok(encoded)
    }

    fn key_metadata(
        generation: u32,
        key: FrontPanelKey,
        phase: KeyPhase,
        sequence: u8,
        command_count: u32,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        key_metadata_with_seqlock(
            generation,
            key,
            phase,
            sequence,
            command_count,
            command_count.wrapping_mul(2),
        )
    }

    fn key_metadata_with_seqlock(
        generation: u32,
        key: FrontPanelKey,
        phase: KeyPhase,
        sequence: u8,
        command_count: u32,
        seqlock: u32,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        metadata_bytes(MetadataFixture {
            seqlock,
            generation,
            command_count,
            last_command: COMMAND_KEY,
            last_host_sequence: u32::from(sequence),
            last_key: u32::from(key.as_raw()),
            last_phase: u32::from(phase.as_raw()),
            last_key_result: RESULT_OK,
            ..MetadataFixture::default()
        })
    }

    fn command_metadata(
        snapshot: &AutomationSnapshot,
        key: FrontPanelKey,
        phase: KeyPhase,
        sequence: u8,
        command_count: u32,
        seqlock: u32,
        command: u32,
        result: u32,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                seqlock,
                generation: snapshot.metadata.generation,
                capture_result: snapshot.metadata.capture_result,
                crc32: snapshot.metadata.crc32,
                capture_attempts: snapshot.metadata.capture_attempts,
                command_count,
                last_command: command,
                last_host_sequence: u32::from(sequence),
                last_key: u32::from(key.as_raw()),
                last_phase: u32::from(phase.as_raw()),
                last_key_result: result,
                ..MetadataFixture::default()
            },
        )
    }

    fn route_metadata(
        snapshot: &AutomationSnapshot,
        route: GuardedDecimalRoute,
        sequence: u8,
        command_count: u32,
        seqlock: u32,
        completed_taps: u32,
        result: u32,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let success = result == RESULT_OK;
        if !success && completed_taps != 0 {
            return Err("ABI 3 refusals cannot contain a completed prefix".into());
        }
        let key_index = if success { 2 } else { 0 };
        let event_mask = if success { 0x3F } else { 0 };
        let last_key = route
            .key_at(key_index)
            .ok_or("route fixture key index must be in range")?;
        metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                seqlock,
                generation: snapshot.metadata.generation,
                capture_result: snapshot.metadata.capture_result,
                crc32: snapshot.metadata.crc32,
                capture_attempts: snapshot.metadata.capture_attempts,
                command_count,
                last_command: COMMAND_GUARDED_DECIMAL_ROUTE,
                last_host_sequence: u32::from(sequence),
                last_key: u32::from(last_key.as_raw()),
                last_phase: u32::from(if success {
                    KeyPhase::Release.as_raw()
                } else {
                    KeyPhase::Press.as_raw()
                }),
                last_key_result: result,
                route_ascii: route.packed_ascii(),
                route_guard_count: 1,
                route_completed_taps: completed_taps,
                route_event_mask: event_mask,
                ..MetadataFixture::default()
            },
        )
    }

    fn snapshot_metadata(
        generation: u32,
        sequence: u32,
        crc32: u32,
        rle_encoded_length: u32,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        metadata_bytes(MetadataFixture {
            seqlock: 2,
            generation,
            capture_result: RESULT_OK,
            crc32,
            capture_attempts: 1,
            command_count: 1,
            last_command: COMMAND_SNAPSHOT,
            last_host_sequence: sequence,
            rle_encoded_length,
            ..MetadataFixture::default()
        })
    }

    fn unstable_metadata(
        generation: u32,
        sequence: u32,
        command_count: u32,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        metadata_bytes(MetadataFixture {
            seqlock: command_count.wrapping_mul(2),
            generation,
            capture_result: 1,
            crc32: 0,
            capture_attempts: MAX_CAPTURE_ATTEMPTS,
            command_count,
            last_command: COMMAND_SNAPSHOT,
            last_host_sequence: sequence,
            ..MetadataFixture::default()
        })
    }

    #[test]
    fn raw_key_conversions_cover_only_the_verified_domain() -> TestResult {
        for raw in 0_u8..=AUTOMATION_MAX_KEY {
            let key = FrontPanelKey::try_from(raw)?;
            assert_eq!(key.as_raw(), raw, "front-panel key must round-trip");
        }
        assert!(FrontPanelKey::try_from(0x19).is_err());
        assert!(KeyPhase::try_from(0).is_ok());
        assert!(KeyPhase::try_from(1).is_ok());
        assert!(KeyPhase::try_from(2).is_ok());
        assert!(KeyPhase::try_from(3).is_err());
        Ok(())
    }

    #[test]
    fn frozen_runtime_fixture_has_the_audited_shape() {
        assert_eq!(AUTOMATION_RUNTIME.len(), 1_300);
        assert_eq!(
            READ_HOOK_ATTESTATION,
            [
                0xC0, 0x26, 0x36, 0x06, 0x01, 0x99, 0x89, 0x19, 0x02, 0xA8, 0x00, 0x9A, 0x2D, 0xF1,
                0x1F, 0xFF,
            ]
        );
        assert_eq!(
            AUTOMATION_RUNTIME.get(..4),
            Some([0xF8, 0xB5, 0x84, 0xB0].as_slice())
        );
        assert_eq!(
            AUTOMATION_RUNTIME.get(0x46E..0x472),
            Some([0xF8, 0xB5, 0x04, 0x00].as_slice())
        );
        assert_eq!(
            AUTOMATION_RUNTIME.get(1_292..),
            Some([0x00, 0x53, 0xF1, 0xC0, 0x80, 0xA4, 0xF2, 0xC0].as_slice())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn qualification_attests_exact_runtime_abi_and_metadata() -> TestResult {
        let initial = metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                seqlock: 84,
                generation: 8,
                command_count: 42,
                ..MetadataFixture::default()
            },
        )?;
        let mut mock = MockTransport::new();
        queue_qualification(&mut mock, &initial)?;
        let mut radio = Radio::new(mock);
        let session = radio.open_automation_session().await?;
        assert_eq!(session.abi(), EXPECTED_ABI);
        assert_eq!(session.last_generation, 8);
        assert_eq!(session.last_command_count, 42);
        assert_eq!(session.last_seqlock, 84);
        assert!(session.is_valid());
        radio.transport.assert_complete();
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(start_paused = true)]
    async fn pairing_refuses_bluetooth_before_first_capture() -> TestResult {
        let initial = metadata_bytes_for(EXPECTED_ABI, MetadataFixture::default())?;
        let mut mock = MockTransport::new();
        queue_qualification(&mut mock, &initial)?;
        let mut radio = Radio::new(crate::radio::tests::BluetoothMock(mock));
        let mut session = radio.open_automation_session().await?;
        assert!(
            matches!(
                session.enter_bluetooth_pairing_mode().await,
                Err(crate::radio::pairing::PairingError::BluetoothControlActive)
            ),
            "pairing attempted over the active Bluetooth service"
        );
        radio.transport.0.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn guarded_input_without_a_capture_is_refused_before_io() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            session.guarded_input_lease = None;
            let result = session
                .guarded_tap_key(&snapshot, FrontPanelKey::Menu)
                .await;
            assert!(matches!(result, Err(GuardedKeyError::SnapshotUnavailable)));
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn missing_snapshot_canary_authenticates_exact_abi3_refusal() -> TestResult {
        let initial = metadata_bytes_for(EXPECTED_ABI, MetadataFixture::default())?;
        let refused = metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                seqlock: 2,
                command_count: 1,
                last_command: COMMAND_GUARDED_KEY,
                last_key: u32::from(FrontPanelKey::Menu.as_raw()),
                last_phase: u32::from(KeyPhase::Press.as_raw()),
                last_key_result: RESULT_CONTEXT_CHANGED,
                ..MetadataFixture::default()
            },
        )?;
        let mut mock = MockTransport::new();
        queue_range(&mut mock, METADATA_OFFSET, &initial)?;
        queue_range(&mut mock, METADATA_OFFSET, &initial)?;
        mock.expect(b"GM G01,000\r", b"GM G01,00002\r");
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session_without_snapshot(&mut radio);
            let outcome = session
                .verify_missing_snapshot_refusal(FrontPanelKey::Menu)
                .await?;
            assert_eq!(outcome.kind(), GuardedKeyOutcomeKind::ContextChanged);
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn changed_context_canary_authenticates_refusal_after_safe_tap() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let refused = command_metadata(
            &snapshot,
            FrontPanelKey::Menu,
            KeyPhase::Press,
            2,
            13,
            26,
            COMMAND_GUARDED_KEY,
            RESULT_CONTEXT_CHANGED,
        )?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        mock.expect(b"GM K01,101\r", b"GM K01,10100\r");
        mock.expect(b"GM G01,002\r", b"GM G01,00202\r");
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session
                .verify_changed_context_refusal(&snapshot, FrontPanelKey::Menu, FrontPanelKey::Menu)
                .await?;
            let GuardedKeyOutcome {
                kind: GuardedKeyOutcomeKind::ContextChanged,
                metadata,
                receipts,
            } = outcome
            else {
                return Err("changed context did not return a typed refusal".into());
            };
            assert_eq!(metadata.last_command, COMMAND_GUARDED_KEY);
            assert_eq!(metadata.last_key_result, RESULT_CONTEXT_CHANGED);
            assert_eq!(metadata.command_count, 13);
            assert_eq!(metadata.seqlock, 26);
            assert_eq!(receipts.len(), 1);
            let receipt = receipts.first().ok_or("one changed-context receipt")?;
            assert_eq!(receipt.press_sequence, 2);
            assert_eq!(receipt.release_sequence, None);
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn decimal_route_canary_authenticates_zero_prefix_refusal() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let route = GuardedDecimalRoute::new([9, 9, 1])?;
        let refused = route_metadata(&snapshot, route, 2, 13, 26, 0, RESULT_CONTEXT_CHANGED)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        mock.expect(b"GM K01,101\r", b"GM K01,10100\r");
        mock.expect(b"GM R991,02\r", b"GM R991,0202\r");
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session
                .verify_decimal_route_changed_context_refusal(&snapshot, FrontPanelKey::Menu, route)
                .await?;
            let GuardedDecimalRouteOutcome {
                result: GuardedKeyResult::ContextChanged,
                receipt,
            } = outcome
            else {
                return Err("changed context did not return a decimal-route refusal".into());
            };
            assert_eq!(receipt.route, route);
            assert_eq!(receipt.sequence, 2);
            assert_eq!(receipt.guard_count, 1);
            assert_eq!(receipt.completed_taps, 0);
            assert_eq!(receipt.event_mask, 0);
            assert_eq!(receipt.metadata.command_count, 13);
            assert_eq!(receipt.metadata.seqlock, 26);
            assert_eq!(session.next_key_sequence, 3);
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn decimal_route_canary_unexpected_dispatch_poisons() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let route = GuardedDecimalRoute::new([9, 9, 1])?;
        let dispatched = route_metadata(&snapshot, route, 2, 13, 26, 3, RESULT_OK)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        mock.expect(b"GM K01,101\r", b"GM K01,10100\r");
        mock.expect(b"GM R991,02\r", b"GM R991,0200\r");
        queue_range(&mut mock, METADATA_OFFSET, &dispatched)?;
        queue_range(&mut mock, METADATA_OFFSET, &dispatched)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let result = session
                .verify_decimal_route_changed_context_refusal(&snapshot, FrontPanelKey::Menu, route)
                .await;
            assert!(result.is_err());
            assert!(!session.is_valid());
        }
        assert!(radio.gm_poisoned);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn guarded_three_key_route_dispatches_and_consumes_lease() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let keys = [
            FrontPanelKey::Vfo1,
            FrontPanelKey::Mr2,
            FrontPanelKey::Call3,
        ];
        let final_metadata = command_metadata(
            &snapshot,
            FrontPanelKey::Call3,
            KeyPhase::Release,
            5,
            16,
            32,
            COMMAND_KEY,
            RESULT_OK,
        )?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM G0B,000\r", b"GM G0B,00000\r");
        mock.expect(b"GM K0B,101\r", b"GM K0B,10100\r");
        mock.expect(b"GM G0C,002\r", b"GM G0C,00200\r");
        mock.expect(b"GM K0C,103\r", b"GM K0C,10300\r");
        mock.expect(b"GM G0D,004\r", b"GM G0D,00400\r");
        mock.expect(b"GM K0D,105\r", b"GM K0D,10500\r");
        queue_range(&mut mock, METADATA_OFFSET, &final_metadata)?;
        queue_range(&mut mock, METADATA_OFFSET, &final_metadata)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session.guarded_tap_keys(&snapshot, &keys).await?;
            let GuardedKeyOutcome {
                kind: GuardedKeyOutcomeKind::Dispatched,
                metadata,
                receipts,
            } = outcome
            else {
                return Err("matching guarded route was not dispatched".into());
            };
            assert_eq!(metadata.command_count, 16);
            assert_eq!(metadata.seqlock, 32);
            assert_eq!(receipts.len(), 3);
            assert!(receipts.iter().all(|receipt| {
                receipt.result == GuardedKeyResult::Dispatched && receipt.release_sequence.is_some()
            }));
            assert!(session.is_valid());

            let reused = session
                .guarded_tap_key(&snapshot, FrontPanelKey::Menu)
                .await;
            assert!(matches!(reused, Err(GuardedKeyError::SnapshotUnavailable)));
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[test]
    fn guarded_decimal_route_is_exactly_three_typed_digits() -> TestResult {
        let route = GuardedDecimalRoute::new([0, 4, 9])?;
        assert_eq!(route.digits(), [0, 4, 9]);
        assert_eq!(route.to_string(), "049");
        assert_eq!(route.packed_ascii(), 0x0039_3430);
        assert!(GuardedDecimalRoute::new([0, 10, 9]).is_err());
        Ok(())
    }

    #[test]
    fn route_metadata_accepts_only_atomic_success_or_zero_prefix_refusal() -> TestResult {
        let route = GuardedDecimalRoute::new([9, 8, 0])?;
        let common = MetadataFixture {
            seqlock: 2,
            generation: 7,
            capture_result: RESULT_OK,
            command_count: 1,
            last_command: COMMAND_GUARDED_DECIMAL_ROUTE,
            last_host_sequence: 0xA1,
            route_ascii: route.packed_ascii(),
            route_guard_count: 1,
            ..MetadataFixture::default()
        };

        let success = metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                last_key: u32::from(FrontPanelKey::Mark0.as_raw()),
                last_phase: u32::from(KeyPhase::Release.as_raw()),
                last_key_result: RESULT_OK,
                route_completed_taps: 3,
                route_event_mask: 0x3F,
                ..common
            },
        )?;
        let _success_metadata =
            AutomationSession::<MockTransport>::parse_metadata(&success, EXPECTED_ABI)?;

        let refused = metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                last_key: u32::from(FrontPanelKey::Pf1_9.as_raw()),
                last_phase: u32::from(KeyPhase::Press.as_raw()),
                last_key_result: RESULT_CONTEXT_CHANGED,
                ..common
            },
        )?;
        let _refused_metadata =
            AutomationSession::<MockTransport>::parse_metadata(&refused, EXPECTED_ABI)?;

        let partial = metadata_bytes_for(
            EXPECTED_ABI,
            MetadataFixture {
                last_key: u32::from(FrontPanelKey::Tone8.as_raw()),
                last_phase: u32::from(KeyPhase::Press.as_raw()),
                last_key_result: RESULT_CONTEXT_CHANGED,
                route_completed_taps: 1,
                route_event_mask: 0x03,
                ..common
            },
        )?;
        assert!(
            AutomationSession::<MockTransport>::parse_metadata(&partial, EXPECTED_ABI).is_err(),
            "ABI 3 must reject every partial-prefix route receipt"
        );
        Ok(())
    }

    #[tokio::test]
    async fn guarded_decimal_route_authenticates_one_complete_command() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let route = GuardedDecimalRoute::new([9, 9, 1])?;
        let final_metadata = route_metadata(&snapshot, route, 0, 11, 22, 3, RESULT_OK)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM R991,00\r", b"GM R991,0000\r");
        queue_range(&mut mock, METADATA_OFFSET, &final_metadata)?;
        queue_range(&mut mock, METADATA_OFFSET, &final_metadata)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session.guarded_decimal_route(&snapshot, route).await?;
            let GuardedDecimalRouteOutcome {
                result: GuardedKeyResult::Dispatched,
                receipt,
            } = outcome
            else {
                return Err("matching batch route was not dispatched".into());
            };
            assert_eq!(receipt.route, route);
            assert_eq!(receipt.sequence, 0);
            assert_eq!(receipt.guard_count, 1);
            assert_eq!(receipt.completed_taps, 3);
            assert_eq!(receipt.event_mask, 0x3F);
            assert_eq!(receipt.metadata.command_count, 11);
            assert_eq!(receipt.metadata.seqlock, 22);
            assert_eq!(session.last_command_count, 11);
            assert_eq!(session.last_seqlock, 22);
            assert!(session.guarded_input_lease.is_none());
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn guarded_decimal_route_zero_digit_refusal_remains_usable() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let route = GuardedDecimalRoute::new([9, 9, 1])?;
        let refused = route_metadata(&snapshot, route, 0, 11, 22, 0, RESULT_CONTEXT_CHANGED)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM R991,00\r", b"GM R991,0002\r");
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        queue_range(&mut mock, METADATA_OFFSET, &refused)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session.guarded_decimal_route(&snapshot, route).await?;
            let GuardedDecimalRouteOutcome {
                result: GuardedKeyResult::ContextChanged,
                receipt,
            } = &outcome
            else {
                return Err("changed framebuffer did not return a zero-digit refusal".into());
            };
            assert_eq!(receipt.guard_count, 1);
            assert_eq!(receipt.completed_taps, 0);
            assert_eq!(receipt.event_mask, 0);
            assert!(!outcome.requires_recovery());
            assert!(session.is_valid());
            assert!(matches!(
                session.guarded_decimal_route(&snapshot, route).await,
                Err(GuardedKeyError::SnapshotUnavailable)
            ));
            assert!(session.is_valid());
        }
        assert!(!radio.gm_poisoned);
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn guarded_decimal_route_timeout_is_ambiguous_and_poisons() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let route = GuardedDecimalRoute::new([9, 9, 1])?;
        let mut mock = MockTransport::new();
        mock.queue_read_delayed(
            b"GM R991,0000\r",
            GUARDED_ROUTE_MAX_DURATION + Duration::from_millis(1),
        );
        mock.expect(b"GM R991,00\r", b"");
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let result = session.guarded_decimal_route(&snapshot, route).await;
            assert!(matches!(
                result,
                Err(GuardedKeyError::Automation(Error::Timeout(timeout)))
                    if timeout == GUARDED_ROUTE_MAX_DURATION
            ));
            assert!(!session.is_valid());
        }
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn guarded_context_change_is_authenticated_without_a_release() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let changed = command_metadata(
            &snapshot,
            FrontPanelKey::Menu,
            KeyPhase::Press,
            0,
            11,
            22,
            COMMAND_GUARDED_KEY,
            RESULT_CONTEXT_CHANGED,
        )?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM G01,000\r", b"GM G01,00002\r");
        queue_range(&mut mock, METADATA_OFFSET, &changed)?;
        queue_range(&mut mock, METADATA_OFFSET, &changed)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session
                .guarded_tap_key(&snapshot, FrontPanelKey::Menu)
                .await?;
            let GuardedKeyOutcome {
                kind: GuardedKeyOutcomeKind::ContextChanged,
                metadata,
                receipts,
            } = outcome
            else {
                return Err("changed framebuffer did not return a typed refusal".into());
            };
            assert_eq!(metadata.last_command, COMMAND_GUARDED_KEY);
            assert_eq!(metadata.last_key_result, RESULT_CONTEXT_CHANGED);
            assert_eq!(metadata.command_count, 11);
            assert_eq!(metadata.seqlock, 22);
            assert_eq!(receipts.len(), 1);
            let receipt = receipts.first().ok_or("one guarded refusal receipt")?;
            assert_eq!(receipt.release_sequence, None);
            assert_eq!(receipt.result, GuardedKeyResult::ContextChanged);
            assert!(session.is_valid());
            assert_eq!(session.last_command_count, 11);
            assert_eq!(session.last_seqlock, 22);
            assert!(session.guarded_input_lease.is_none());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn guarded_press_deadline_cancellation_poisons_session_and_stream() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let mut mock = MockTransport::new();
        mock.queue_read_delayed(
            b"GM G0B,00000\r",
            GUARDED_ROUTE_MAX_DURATION + Duration::from_millis(1),
        );
        mock.expect(b"GM G0B,000\r", b"");
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let result = session
                .guarded_tap_keys(&snapshot, &[FrontPanelKey::Vfo1, FrontPanelKey::Mr2])
                .await;
            assert!(matches!(
                result,
                Err(GuardedKeyError::Automation(Error::Timeout(timeout)))
                    if timeout == GUARDED_ROUTE_MAX_DURATION
            ));
            assert!(
                !session.is_valid(),
                "cancelling an in-flight guarded press leaves dispatch unknowable"
            );
        }
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn guarded_only_tap_crossing_deadline_is_released_and_authenticated() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let final_release = command_metadata(
            &snapshot,
            FrontPanelKey::Menu,
            KeyPhase::Release,
            1,
            12,
            24,
            COMMAND_KEY,
            RESULT_OK,
        )?;
        let press_delay = GUARDED_ROUTE_MAX_DURATION.saturating_sub(Duration::from_millis(20));
        let mut mock = MockTransport::new();
        mock.queue_read_delayed(b"GM G01,00000\r", press_delay);
        mock.expect(b"GM G01,000\r", b"");
        mock.expect(b"GM K01,101\r", b"GM K01,10100\r");
        queue_range(&mut mock, METADATA_OFFSET, &final_release)?;
        queue_range(&mut mock, METADATA_OFFSET, &final_release)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session
                .guarded_tap_key(&snapshot, FrontPanelKey::Menu)
                .await?;
            let GuardedKeyOutcome {
                kind: GuardedKeyOutcomeKind::DeadlineExpired,
                metadata,
                receipts,
            } = outcome
            else {
                return Err("overdue final tap did not return its authenticated prefix".into());
            };
            assert_eq!(metadata.command_count, 12);
            assert_eq!(receipts.len(), 1);
            let receipt = receipts.first().ok_or("one overdue tap receipt")?;
            assert_eq!(receipt.release_sequence, Some(1));
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn slow_guarded_release_prevents_the_next_press() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let first_release = command_metadata(
            &snapshot,
            FrontPanelKey::Vfo1,
            KeyPhase::Release,
            1,
            12,
            24,
            COMMAND_KEY,
            RESULT_OK,
        )?;
        let mut mock = MockTransport::new();
        mock.queue_read(b"GM G0B,00000\r");
        mock.queue_read_delayed(
            b"GM K0B,10100\r",
            GUARDED_ROUTE_MAX_DURATION + Duration::from_millis(1),
        );
        mock.expect(b"GM G0B,000\r", b"");
        mock.expect(b"GM K0B,101\r", b"");
        queue_range(&mut mock, METADATA_OFFSET, &first_release)?;
        queue_range(&mut mock, METADATA_OFFSET, &first_release)?;
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let outcome = session
                .guarded_tap_keys(&snapshot, &[FrontPanelKey::Vfo1, FrontPanelKey::Mr2])
                .await?;
            let GuardedKeyOutcome {
                kind: GuardedKeyOutcomeKind::DeadlineExpired,
                metadata,
                receipts,
            } = outcome
            else {
                return Err("slow release did not stop the remaining guarded route".into());
            };
            assert_eq!(metadata.command_count, 12);
            assert_eq!(receipts.len(), 1);
            let receipt = receipts.first().ok_or("one slow-release receipt")?;
            assert_eq!(receipt.key, FrontPanelKey::Vfo1);
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn stale_or_wrong_guarded_snapshot_is_refused_before_io() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let mut wrong = snapshot.clone();
        wrong.metadata.command_count = wrong.metadata.command_count.wrapping_add(1);
        let mock = MockTransport::new();
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let wrong_result = session.guarded_tap_key(&wrong, FrontPanelKey::Menu).await;
            assert!(matches!(
                wrong_result,
                Err(GuardedKeyError::SnapshotReceiptMismatch)
            ));
            assert!(session.is_valid());

            tokio::time::advance(GUARDED_SNAPSHOT_MAX_AGE + Duration::from_millis(1)).await;
            let stale = session
                .guarded_tap_key(&snapshot, FrontPanelKey::Menu)
                .await;
            assert!(matches!(
                stale,
                Err(GuardedKeyError::SnapshotExpired { .. })
            ));
            assert!(session.is_valid());
            assert!(session.guarded_input_lease.is_none());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_guarded_release_poisons_session_and_stream() -> TestResult {
        let snapshot = automation_snapshot(7, 10, 20)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM G01,000\r", b"GM G01,00000\r");
        mock.expect_hang(b"GM K01,101\r");
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_automation_session(&mut radio, &snapshot);
            let cancelled = tokio::time::timeout(
                Duration::from_millis(41),
                session.guarded_tap_key(&snapshot, FrontPanelKey::Menu),
            )
            .await;
            assert!(cancelled.is_err(), "outer cancellation must win");
            assert!(!session.is_valid());
        }
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn key_event_validates_exact_ack_and_stable_metadata() -> TestResult {
        let key = FrontPanelKey::Menu;
        let metadata = key_metadata(7, key, KeyPhase::Press, 0, 1)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let observed = session.key_event(key, KeyPhase::Press).await?;
        assert_eq!(observed.last_key, 1);
        assert_eq!(observed.last_phase, 0);
        assert!(session.is_valid());
        Ok(())
    }

    #[tokio::test]
    async fn key_event_rejects_command_count_or_seqlock_discontinuity() -> TestResult {
        let key = FrontPanelKey::Menu;
        for (command_count, seqlock) in [(2, 2), (1, 4)] {
            let metadata =
                key_metadata_with_seqlock(7, key, KeyPhase::Press, 0, command_count, seqlock)?;
            let mut mock = MockTransport::new();
            mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
            queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
            queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
            let mut radio = Radio::new(mock);
            let mut session = direct_session(&mut radio, 7);
            let Err(error) = session.key_event(key, KeyPhase::Press).await else {
                return Err(format!("{command_count}/{seqlock} fits no single command").into());
            };
            assert!(!session.is_valid());
            assert!(
                matches!(error, Error::AutomationMismatch { .. }) && error.requires_recovery(),
                "{error:?}"
            );
            let text = error.to_string();
            assert!(
                text.contains("the key may still be down")
                    && text.contains("CAT commands are blocked"),
                "it says in what state the radio is: {text}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_new_picture_after_a_key_ends_the_session() -> TestResult {
        let key = FrontPanelKey::Menu;
        let metadata = key_metadata(8, key, KeyPhase::Press, 0, 1)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.key_event(key, KeyPhase::Press).await;
        assert!(
            matches!(result, Err(Error::AutomationMismatch { problem, .. })
                if problem.contains("a new picture")),
            "{result:?}"
        );
        assert!(!session.is_valid(), "the session goes on");
        Ok(())
    }

    #[test]
    fn a_reply_has_the_command_and_a_status() {
        let request = b"GM K01,000\r";
        assert_eq!(
            reply_status(request, b"GM K01,00000\r"),
            Some(b"00".as_slice())
        );
        for reply in ["GM K01,00100\r", "GM K01,00000", "GM K01,00\r", "N\r"] {
            assert_eq!(reply_status(request, reply.as_bytes()), None, "{reply:?}");
        }
    }

    #[tokio::test]
    async fn only_the_report_and_the_picture_are_read() -> TestResult {
        let mut radio = Radio::new(MockTransport::new());
        for (start, total) in [
            (METADATA_OFFSET - 1, 2),
            (METADATA_OFFSET, 0),
            (RAW_APERTURE_END - 1, 2),
            (RLE_OFFSET - 1, 2),
            (RLE_APERTURE_END - 1, 2),
        ] {
            let result = radio.strict_automation_range(start, total).await;
            assert!(
                matches!(&result, Err(Error::Protocol(_))),
                "{total} bytes at 0x{start:06X}: {result:?}"
            );
        }
        radio.disconnect().await?;
        Ok(())
    }

    #[tokio::test]
    async fn key_event_accepts_exact_wrapping_receipt_continuity() -> TestResult {
        let key = FrontPanelKey::Menu;
        let metadata = key_metadata_with_seqlock(7, key, KeyPhase::Press, 0, 0, 0)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session_with_receipt(&mut radio, 7, u32::MAX, u32::MAX - 1);
        let observed = session.key_event(key, KeyPhase::Press).await?;
        assert_eq!(observed.command_count, 0);
        assert_eq!(observed.seqlock, 0);
        assert!(session.is_valid());
        Ok(())
    }

    #[tokio::test]
    async fn wrong_key_echo_poisons_session_and_stream() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00100\r");
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_session(&mut radio, 7);
            let result = session
                .key_event(FrontPanelKey::Menu, KeyPhase::Press)
                .await;
            assert!(result.is_err(), "wrong key echo must fail");
            assert!(!session.is_valid(), "wrong key echo must poison capability");
        }
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn tap_key_owns_press_hold_release_sequences() -> TestResult {
        let key = FrontPanelKey::Menu;
        let release = key_metadata(7, key, KeyPhase::Release, 1, 2)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        mock.expect(b"GM K01,101\r", b"GM K01,10100\r");
        queue_range(&mut mock, METADATA_OFFSET, &release)?;
        queue_range(&mut mock, METADATA_OFFSET, &release)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let observed = session.tap_key(key).await?;
        assert_eq!(observed.last_phase, 1);
        assert_eq!(observed.last_host_sequence, 1);
        assert_eq!(observed.command_count, 2);
        assert_eq!(observed.seqlock, 4);
        assert!(session.is_valid());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn tap_key_requires_two_command_aggregate_receipt() -> TestResult {
        let key = FrontPanelKey::Menu;
        let release = key_metadata(7, key, KeyPhase::Release, 1, 1)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        mock.expect(b"GM K01,101\r", b"GM K01,10100\r");
        queue_range(&mut mock, METADATA_OFFSET, &release)?;
        queue_range(&mut mock, METADATA_OFFSET, &release)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.tap_key(key).await;
        assert!(result.is_err());
        assert!(!session.is_valid());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn tap_key_continuity_survives_more_than_three_hundred_taps() -> TestResult {
        const TAP_COUNT: u32 = 301;

        let key = FrontPanelKey::Menu;
        let mut mock = MockTransport::new();
        for tap_index in 0..TAP_COUNT {
            let press_sequence = u8::try_from(tap_index.wrapping_mul(2) & 0xFF)?;
            let release_sequence = press_sequence.wrapping_add(1);
            let command_count = tap_index.wrapping_add(1).wrapping_mul(2);
            let seqlock = tap_index.wrapping_add(1).wrapping_mul(4);
            let press_request = format!("GM K01,0{press_sequence:02X}\r");
            let press_reply = format!("GM K01,0{press_sequence:02X}00\r");
            let release_request = format!("GM K01,1{release_sequence:02X}\r");
            let release_reply = format!("GM K01,1{release_sequence:02X}00\r");
            let release = key_metadata_with_seqlock(
                7,
                key,
                KeyPhase::Release,
                release_sequence,
                command_count,
                seqlock,
            )?;

            mock.expect(press_request.as_bytes(), press_reply.as_bytes());
            mock.expect(release_request.as_bytes(), release_reply.as_bytes());
            queue_range(&mut mock, METADATA_OFFSET, &release)?;
            queue_range(&mut mock, METADATA_OFFSET, &release)?;
        }

        let mut radio = Radio::new(mock);
        {
            let mut session = direct_session(&mut radio, 7);
            for tap_index in 0..TAP_COUNT {
                let observed = session.tap_key(key).await?;
                assert_eq!(observed.command_count, tap_index.wrapping_add(1) * 2);
                assert_eq!(observed.seqlock, tap_index.wrapping_add(1) * 4);
            }
            assert_eq!(session.next_key_sequence, 0x5A);
            assert_eq!(session.last_command_count, 602);
            assert_eq!(session.last_seqlock, 1_204);
            assert!(session.is_valid());
        }
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_tap_poisons_session_and_underlying_stream() -> TestResult {
        let key = FrontPanelKey::Menu;
        let mut mock = MockTransport::new();
        mock.expect(b"GM K01,000\r", b"GM K01,00000\r");
        mock.expect_hang(b"GM K01,101\r");
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_session(&mut radio, 7);
            let cancelled =
                tokio::time::timeout(Duration::from_millis(41), session.tap_key(key)).await;
            assert!(cancelled.is_err(), "outer cancellation must win");
            assert!(!session.is_valid(), "cancelled tap must poison capability");
        }
        let ordinary = radio.identify().await;
        assert!(matches!(ordinary, Err(Error::MemoryReadUnfinished)));
        Ok(())
    }

    #[tokio::test]
    async fn raw_snapshot_builds_screen_and_validates_crc() -> TestResult {
        let (pixels, crc) = zero_frame()?;
        let metadata = snapshot_metadata(8, 0, crc, 0)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM S000000\r", b"GM S00000000\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        queue_range(&mut mock, PIXEL_OFFSET, &pixels)?;
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let snapshot = session.capture_screen().await?;
        assert_eq!(snapshot.frame.rgb565_le(), pixels);
        assert_eq!(snapshot.metadata.generation, 8);
        assert_eq!(snapshot.metadata.crc32, crc);
        assert!(session.is_valid());
        Ok(())
    }

    #[tokio::test]
    async fn rle_snapshot_decodes_exact_frame_and_validates_raw_crc() -> TestResult {
        let (pixels, crc) = zero_frame()?;
        let encoded = encode_solid_frame(0, 0)?;
        assert_eq!(encoded.len(), 510);
        let encoded_length = u32::try_from(encoded.len())?;
        let metadata = snapshot_metadata(8, 0, crc, encoded_length)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM S000000\r", b"GM S00000000\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        queue_range(&mut mock, RLE_OFFSET, &encoded)?;
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let snapshot = session.capture_screen().await?;
        assert_eq!(snapshot.frame.rgb565_le(), pixels);
        assert_eq!(snapshot.metadata.rle_encoded_length, encoded_length);
        assert!(session.is_valid());
        Ok(())
    }

    #[test]
    fn rle_decoder_rejects_zero_run_overflow_and_underflow() -> TestResult {
        let mut zero_run = encode_solid_frame(0, 0)?;
        zero_run.extend_from_slice(&[0, 0, 0]);
        assert!(
            AutomationSession::<MockTransport>::decode_rle(&zero_run).is_err(),
            "a whole picture and a run of no pixels"
        );

        let mut overflow = encode_solid_frame(0, 0)?;
        overflow.extend_from_slice(&[1, 0, 0]);
        assert!(AutomationSession::<MockTransport>::decode_rle(&overflow).is_err());

        let underflow = AutomationSession::<MockTransport>::decode_rle(&[1, 0, 0]);
        assert!(underflow.is_err());
        assert!(AutomationSession::<MockTransport>::decode_rle(&[1, 0]).is_err());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn validated_unstable_results_retry_and_leave_session_usable() -> TestResult {
        let mut mock = MockTransport::new();
        for sequence in 0_u32..3 {
            let request = format!("GM S{sequence:06X}\r");
            let response = format!("GM S{sequence:06X}01\r");
            mock.expect(request.as_bytes(), response.as_bytes());
            let metadata = unstable_metadata(7, sequence, sequence + 1)?;
            queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
            queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        }
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.capture_screen().await;
        assert!(matches!(
            result,
            Err(Error::AutomationScreenUnstable { attempts: 3 })
        ));
        assert!(
            session.is_valid(),
            "validated unstable status is not corruption"
        );
        assert_eq!(session.next_snapshot_sequence, 3);
        assert_eq!(session.last_command_count, 3);
        assert_eq!(session.last_seqlock, 6);
        Ok(())
    }

    #[tokio::test]
    async fn unstable_snapshot_requires_zero_rle_length() -> TestResult {
        let metadata = metadata_bytes(MetadataFixture {
            seqlock: 2,
            generation: 7,
            capture_result: 1,
            crc32: 0,
            capture_attempts: MAX_CAPTURE_ATTEMPTS,
            command_count: 1,
            last_command: COMMAND_SNAPSHOT,
            last_host_sequence: 0,
            rle_encoded_length: 3,
            ..MetadataFixture::default()
        })?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM S000000\r", b"GM S00000001\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.capture_screen().await;
        assert!(result.is_err());
        assert!(!session.is_valid());
        Ok(())
    }

    #[tokio::test]
    async fn malformed_snapshot_status_poisons() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"GM S000000\r", b"GM S00000002\r");
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.capture_screen().await;
        assert!(result.is_err());
        assert!(!session.is_valid());
        Ok(())
    }

    #[tokio::test]
    async fn wrong_generation_poisons_before_pixel_reads() -> TestResult {
        let metadata = snapshot_metadata(9, 0, 0, 0)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM S000000\r", b"GM S00000000\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.capture_screen().await;
        assert!(result.is_err());
        assert!(!session.is_valid());
        Ok(())
    }

    #[tokio::test]
    async fn snapshot_rejects_command_count_or_seqlock_discontinuity() -> TestResult {
        for (command_count, seqlock) in [(2, 2), (1, 4)] {
            let metadata = metadata_bytes(MetadataFixture {
                seqlock,
                generation: 8,
                capture_result: RESULT_OK,
                crc32: 0,
                capture_attempts: 1,
                command_count,
                last_command: COMMAND_SNAPSHOT,
                last_host_sequence: 0,
                ..MetadataFixture::default()
            })?;
            let mut mock = MockTransport::new();
            mock.expect(b"GM S000000\r", b"GM S00000000\r");
            queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
            let mut radio = Radio::new(mock);
            let mut session = direct_session(&mut radio, 7);
            let result = session.capture_screen().await;
            assert!(
                result.is_err(),
                "receipt {command_count}/{seqlock} skipped exact continuity"
            );
            assert!(!session.is_valid());
        }
        Ok(())
    }

    #[tokio::test]
    async fn metadata_change_during_rle_transfer_poisons() -> TestResult {
        let (_pixels, crc) = zero_frame()?;
        let encoded = encode_solid_frame(0, 0)?;
        let encoded_length = u32::try_from(encoded.len())?;
        let before = snapshot_metadata(8, 0, crc, encoded_length)?;
        let after = metadata_bytes(MetadataFixture {
            seqlock: 4,
            generation: 8,
            capture_result: RESULT_OK,
            crc32: crc,
            capture_attempts: 1,
            command_count: 1,
            last_command: COMMAND_SNAPSHOT,
            rle_encoded_length: encoded_length,
            ..MetadataFixture::default()
        })?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM S000000\r", b"GM S00000000\r");
        queue_range(&mut mock, METADATA_OFFSET, &before)?;
        queue_range(&mut mock, RLE_OFFSET, &encoded)?;
        queue_range(&mut mock, METADATA_OFFSET, &after)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.capture_screen().await;
        assert!(
            matches!(result, Err(Error::AutomationMismatch { problem, .. })
                if problem == REPORT_CHANGED),
            "{result:?}"
        );
        assert!(!session.is_valid());
        Ok(())
    }

    #[tokio::test]
    async fn crc_mismatch_poisons_after_complete_rle_transfer() -> TestResult {
        let encoded = encode_solid_frame(0, 0)?;
        let encoded_length = u32::try_from(encoded.len())?;
        let metadata = snapshot_metadata(8, 0, 0xDEAD_BEEF, encoded_length)?;
        let mut mock = MockTransport::new();
        mock.expect(b"GM S000000\r", b"GM S00000000\r");
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        queue_range(&mut mock, RLE_OFFSET, &encoded)?;
        queue_range(&mut mock, METADATA_OFFSET, &metadata)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_session(&mut radio, 7);
        let result = session.capture_screen().await;
        assert!(
            matches!(result, Err(Error::AutomationMismatch { problem, .. })
                if problem.contains("checksum")),
            "{result:?}"
        );
        assert!(!session.is_valid());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_snapshot_poisons_session_and_stream() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"GM S000000\r");
        let mut radio = Radio::new(mock);
        {
            let mut session = direct_session(&mut radio, 7);
            let cancelled =
                tokio::time::timeout(Duration::from_millis(1), session.capture_screen()).await;
            assert!(cancelled.is_err());
            assert!(!session.is_valid());
        }
        assert!(matches!(
            radio.identify().await,
            Err(Error::MemoryReadUnfinished)
        ));
        Ok(())
    }
}
