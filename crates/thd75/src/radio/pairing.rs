//! Opens the pairing page of the radio (Menu 934) and watches it, on macOS.
//!
//! This needs a USB connection, Menu 930 (Bluetooth) at `On`, and the top level
//! of the English menu on the screen. Try
//! [`AutomationSession::guarded_decimal_route`] with the number 991 first.
//!
//! Compare and confirm the passkey yourself, on the radio and on the computer.
//! This module never reads or confirms it.
//!
//! The rules that recognize the pairing screens were never checked on a radio.
//! Check a new pairing with a connection over Bluetooth.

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

/// Time that the pairing page shows, 1 to 60 seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairingCountdown(Duration);

impl PairingCountdown {
    /// Time left when the screen was captured.
    #[must_use]
    pub const fn remaining(self) -> Duration {
        self.0
    }
}

/// What the screen of the radio shows. The computer may not have paired yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingDisplay {
    /// The pairing page counts down.
    Waiting(PairingCountdown),
    /// The radio says that the pairing is complete.
    Completed,
    /// The countdown is over, and the radio shows the row of Menu 934.
    Expired,
    /// The radio shows the menu that it showed at the start.
    Restored,
    /// Another screen, such as the one with the passkey. Look at the radio.
    CheckRadio,
}

/// Why the pairing page did not open or could not be read.
#[derive(Debug, thiserror::Error)]
pub enum PairingError {
    /// This link runs over Bluetooth. Use USB.
    #[error("this connection uses Bluetooth; connect over USB to open Menu 934")]
    BluetoothControlActive,
    /// The radio does not show the top level of the English menu, or its screen
    /// changes.
    #[error("the radio must show the top level of its English menu, and keep showing it")]
    MenuRequired,
    /// The screen changed before the first digit. Nothing was entered.
    #[error("the screen changed before the first digit of 934, so nothing was entered")]
    ContextChanged,
    /// The radio got the number 934 but shows no countdown. Look at the radio.
    #[error("934 was entered, but the radio shows no countdown; look at the radio")]
    CountdownUnverified,
    /// The screen could not be captured.
    #[error(transparent)]
    Capture(#[from] crate::Error),
    /// The text of the screen could not be read.
    #[error(transparent)]
    Recognition(#[from] VisionOcrError),
    /// The key command failed. The digits may have been entered, so look at the
    /// radio and do not repeat it.
    #[error(transparent)]
    Route(#[from] GuardedKeyError),
}

/// Watches the pairing page after
/// [`AutomationSession::enter_bluetooth_pairing_mode`].
///
/// It presses no key. When you drop it, the radio stays where it is. Go back to
/// the top level of the menu by hand; [`Self::observe`] then returns
/// [`PairingDisplay::Restored`].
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
    /// The countdown at the start.
    #[must_use]
    pub const fn initial_countdown(&self) -> PairingCountdown {
        self.initial
    }

    /// Captures the screen and says what it shows.
    ///
    /// # Errors
    ///
    /// Returns [`PairingError::Capture`] or [`PairingError::Recognition`]. A
    /// dropped future ends the session if a capture was under way.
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
    /// Enters 934 in the menu of the radio and waits for the countdown.
    ///
    /// It captures the screen twice, and both captures must show the same top level
    /// of the menu. Then it enters the number once, waits 140 ms and reads the
    /// page. See the [module](self) for what must be set before.
    ///
    /// Do not call this again after an error without a look at the radio: it may
    /// already be open for pairing.
    ///
    /// # Errors
    ///
    /// Returns [`PairingError::BluetoothControlActive`] or
    /// [`PairingError::MenuRequired`] before any key, and
    /// [`PairingError::ContextChanged`] if the radio refused the digits. After any
    /// other error, the digits may have been entered.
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
