//! Experimental Menu 934 navigation for qualified ABI 3 sessions on macOS.
//!
//! Use a USB connection with Bluetooth enabled and the English top-level Menu
//! displayed. First qualify zero-hold routes on this firmware and display with
//! the Menu 991 round trip described by [`AutomationSession::guarded_decimal_route`].
//! The screen rules below are unverified on hardware. No passkey is returned,
//! logged or confirmed. Check both displays and confirm pairing manually.

use std::time::Duration;

use super::automation::{
    AutomationSession, GuardedDecimalRoute, GuardedKeyError, GuardedKeyResult,
};
use crate::screen::{
    ScreenFrame,
    ui::{TOP_MENU_CATEGORY_LABELS, v103_selection_bands},
    vision::{TextObservation, VisionOcrError, unique_physical_text_locus},
};
use kenwood_transport::Transport;

/// A displayed Menu 934 interval of one through sixty seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairingCountdown(Duration);

impl PairingCountdown {
    /// Time remaining at the moment of capture.
    #[must_use]
    pub const fn remaining(self) -> Duration {
        self.0
    }
}

/// A screen observation, independent of operating-system bond state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingDisplay {
    /// The pairing page shows a countdown in the range 1 through 60 seconds.
    Waiting(PairingCountdown),
    /// The display reports completion. Verify the new connection with CAT.
    Completed,
    /// The display returned to the Menu 934 row after the countdown interval.
    Expired,
    /// The original top-level Menu pixels match exactly.
    Restored,
    /// Inspect the radio in person. This includes passkey and unknown screens.
    CheckRadio,
}

/// Failure to establish the starting screen, dispatch the route or read a frame.
#[derive(Debug, thiserror::Error)]
pub enum PairingError {
    /// The control link uses the Bluetooth service being configured.
    #[error("Use USB control to request Menu 934")]
    BluetoothControlActive,
    /// The two starting frames differ or fail the top-level Menu checks.
    #[error("Show the English top-level Menu and keep the screen steady")]
    MenuRequired,
    /// Firmware refused the route before any digit was pressed.
    #[error("The Menu changed before input. Check the radio")]
    ContextChanged,
    /// The initial countdown could not be verified after dispatch.
    #[error("Menu 934 was sent. Check the radio before any further input")]
    CountdownUnverified,
    /// The authenticated screen could not be acquired.
    #[error(transparent)]
    Capture(#[from] crate::Error),
    /// Native text recognition failed.
    #[error(transparent)]
    Recognition(#[from] VisionOcrError),
    /// The route exchange failed. Do not resend after ambiguous dispatch.
    #[error(transparent)]
    Route(#[from] GuardedKeyError),
}

/// Screen monitor borrowing the session that entered Menu 934.
///
/// After entry, observation sends only screen reads. Dropping the monitor
/// releases the borrow without sending keys. Return to the original Menu
/// manually and observe [`PairingDisplay::Restored`] to verify restoration.
pub struct PairingWindow<'a, 'radio, T: Transport> {
    session: &'a mut AutomationSession<'radio, T>,
    menu: ScreenFrame,
    started: tokio::time::Instant,
    initial: PairingCountdown,
}

impl<T: Transport> std::fmt::Debug for PairingWindow<'_, '_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingWindow")
            .field("initial", &self.initial)
            .finish_non_exhaustive()
    }
}

impl<T: Transport> PairingWindow<'_, '_, T> {
    /// Countdown observed immediately after dispatch.
    #[must_use]
    pub const fn initial_countdown(&self) -> PairingCountdown {
        self.initial
    }

    /// Capture one new screen without taking any action on a passkey.
    ///
    /// # Errors
    ///
    /// Returns [`PairingError::Capture`] or [`PairingError::Recognition`].
    /// Cancellation during capture requires reconnecting and requalifying.
    pub async fn observe(&mut self) -> Result<PairingDisplay, PairingError> {
        let snapshot = self.session.capture_screen().await?;
        if snapshot.frame() == &self.menu {
            return Ok(PairingDisplay::Restored);
        }
        Ok(classify(
            &snapshot.frame().recognize_text()?,
            self.started.elapsed(),
        ))
    }
}

impl<'radio, T: Transport> AutomationSession<'radio, T> {
    /// Confirm two identical top-level Menu frames, dispatch 934 once and
    /// verify the displayed countdown. Follow the [module prerequisites](self).
    ///
    /// The route consumes the second capture within its five-second lease.
    /// Waits 140 ms before checking the result. Cancellation during I/O
    /// poisons the session. After dispatch the radio can remain discoverable
    /// even if this method fails or is cancelled. Never retry automatically.
    ///
    /// # Errors
    ///
    /// [`PairingError::BluetoothControlActive`] refuses a known Bluetooth
    /// connection before capture. [`PairingError::MenuRequired`] precedes any
    /// key. A context refusal sends no digits. Other failures may occur after
    /// the complete route ran.
    pub async fn enter_bluetooth_pairing_mode(
        &mut self,
    ) -> Result<PairingWindow<'_, 'radio, T>, PairingError> {
        if self.uses_bluetooth() {
            return Err(PairingError::BluetoothControlActive);
        }
        let first = self.capture_screen().await?;
        let menu = first.into_parts().0;
        if !top_menu(&menu, &menu.recognize_text()?) {
            return Err(PairingError::MenuRequired);
        }
        let fresh = self.capture_screen().await?;
        if fresh.frame() != &menu {
            return Err(PairingError::MenuRequired);
        }
        let route = GuardedDecimalRoute::new([9, 3, 4]).map_err(crate::Error::from)?;
        let started = tokio::time::Instant::now();
        if self.guarded_decimal_route(&fresh, route).await?.result() != GuardedKeyResult::Dispatched
        {
            return Err(PairingError::ContextChanged);
        }
        tokio::time::sleep(Duration::from_millis(140)).await;
        let page = self.capture_screen().await?;
        let PairingDisplay::Waiting(initial) =
            classify(&page.frame().recognize_text()?, started.elapsed())
        else {
            return Err(PairingError::CountdownUnverified);
        };
        Ok(PairingWindow {
            session: self,
            menu,
            started,
            initial,
        })
    }
}

fn top_menu(frame: &ScreenFrame, words: &[TextObservation]) -> bool {
    let strong = words.iter().filter(|word| word.confidence() >= 0.90);
    let titles = strong
        .clone()
        .filter(|word| word.bounds().x() < 0.35 && word.bounds().y() < 0.15)
        .collect::<Vec<_>>();
    let controls = strong
        .clone()
        .filter(|word| word.text() == "OK" && word.bounds().y() > 0.85)
        .collect::<Vec<_>>();
    let categories = strong
        .filter(|word| {
            (0.15..0.90).contains(&word.bounds().y())
                && TOP_MENU_CATEGORY_LABELS.contains(&word.text())
        })
        .map(TextObservation::text)
        .collect::<std::collections::BTreeSet<_>>();
    matches!(titles.as_slice(), [title] if title.text() == "Menu")
        && unique_physical_text_locus(&controls).is_some()
        && categories.len() >= 2
        && v103_selection_bands(frame).is_empty()
        && !words
            .iter()
            .any(|word| word.text() == "Back" || word.text().contains('.'))
}

fn classify(words: &[TextObservation], elapsed: Duration) -> PairingDisplay {
    let strong = words.iter().filter(|word| word.confidence() >= 0.90);
    let body = strong
        .clone()
        .filter(|word| (0.15..0.85).contains(&word.bounds().y()));
    let message = body.clone().map(TextObservation::text).collect::<Vec<_>>();
    if matches!(
        message.as_slice(),
        ["Pairing Completed" | "Pairing Complete"]
    ) {
        return PairingDisplay::Completed;
    }
    if elapsed >= Duration::from_secs(60)
        && message.contains(&"Pairing Mode")
        && message.contains(&"934")
    {
        return PairingDisplay::Expired;
    }
    if !strong
        .clone()
        .any(|word| word.text() == "Pairing Mode" && word.bounds().y() < 0.15)
    {
        return PairingDisplay::CheckRadio;
    }
    if let [text] = message.as_slice() {
        let digits = text
            .strip_suffix(" sec")
            .or_else(|| text.strip_suffix('s'))
            .unwrap_or(text);
        if digits.len() <= 2
            && digits.bytes().all(|byte| byte.is_ascii_digit())
            && let Ok(seconds @ 1..=60) = digits.parse::<u64>()
        {
            return PairingDisplay::Waiting(PairingCountdown(Duration::from_secs(seconds)));
        }
    }
    PairingDisplay::CheckRadio
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{SCREEN_BYTES, vision::NormalizedBounds};

    fn label(text: &str, y: f32) -> Result<TextObservation, Box<dyn std::error::Error>> {
        Ok(TextObservation::new(
            text,
            1.0,
            NormalizedBounds::new(0.1, y, 0.2, 0.05)?,
        )?)
    }

    #[test]
    fn pairing_requires_menu_and_rejects_passkeys() -> Result<(), Box<dyn std::error::Error>> {
        let frame = ScreenFrame::from_rgb565_le(vec![0; SCREEN_BYTES])?;
        let mut menu = vec![
            label("Menu", 0.0)?,
            label("APRS", 0.3)?,
            label("GPS", 0.5)?,
            label("OK", 0.9)?,
        ];
        assert!(top_menu(&frame, &menu), "valid Menu");
        menu.push(label("Back", 0.9)?);
        assert!(!top_menu(&frame, &menu), "unexpected submenu");
        let title = label("Pairing Mode", 0.0)?;
        for invalid in ["000042", "61", "0", "Passkey"] {
            assert_eq!(
                classify(&[title.clone(), label(invalid, 0.4)?], Duration::ZERO),
                PairingDisplay::CheckRadio,
                "unexpected text"
            );
        }
        assert_eq!(
            classify(&[title, label("60", 0.4)?], Duration::ZERO),
            PairingDisplay::Waiting(PairingCountdown(Duration::from_secs(60))),
            "countdown"
        );
        let row = [label("934", 0.3)?, label("Pairing Mode", 0.4)?];
        assert_eq!(
            classify(&row, Duration::from_secs(61)),
            PairingDisplay::Expired,
            "expired row"
        );
        assert_eq!(
            classify(&[label("Pairing Completed", 0.4)?], Duration::ZERO),
            PairingDisplay::Completed,
            "completion screen"
        );
        Ok(())
    }
}
