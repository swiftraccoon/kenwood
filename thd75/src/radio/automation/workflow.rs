//! Navigation through a sequence of known screens on a qualified automation session.
//!
//! Each step names the complete screen expected **before** its key. Choose
//! keys whose effects on those particular screens have been verified. A
//! successful return checks the visible pixels only. The session cannot
//! restore settings changed by a key or detect state absent from the display.

use std::fmt;

use kenwood_transport::Transport;

use super::{
    AutomationSession, AutomationSnapshot, FrontPanelKey, GuardedKeyError, GuardedKeyOutcome,
    GuardedKeyOutcomeKind, NAVIGATION_SETTLE,
};
use crate::screen::ScreenFrame;

/// Menu and row navigation keys available for an exact-screen round trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavigationKey {
    /// The MENU key.
    Menu,
    /// The MODE key, including a verified Back soft key.
    Mode,
    /// Direction pad up.
    Up,
    /// Direction pad down.
    Down,
}

impl From<NavigationKey> for FrontPanelKey {
    fn from(key: NavigationKey) -> Self {
        match key {
            NavigationKey::Menu => Self::Menu,
            NavigationKey::Mode => Self::Mode,
            NavigationKey::Up => Self::Up,
            NavigationKey::Down => Self::Down,
        }
    }
}

/// One expected 240×180 RGB565 screen and the key to tap while it is visible.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NavigationStep<'a> {
    /// All pixels must match before dispatch, including transient indicators.
    pub before: &'a ScreenFrame,
    /// The key whose effect the next capture checks.
    pub key: NavigationKey,
}

impl fmt::Debug for NavigationStep<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NavigationStep")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// Why a round trip stopped. No subsequent key or recovery input was sent.
///
/// Counts include only previously authenticated, on-time taps. The current
/// tap may also have run on a deadline or exchange failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NavigationError {
    /// A capture failed before a key or during the final return check.
    #[error("screen capture failed after {completed} taps: {source}")]
    Capture {
        /// Number of completed taps.
        completed: usize,
        /// Underlying capture failure.
        #[source]
        source: crate::Error,
    },
    /// The observed screen differed from the required pixels.
    #[error("unexpected screen after {completed} taps. Check the display before further input")]
    ScreenMismatch {
        /// Zero at entry and the full step count on a failed return check.
        completed: usize,
    },
    /// The key guard refused dispatch or the dispatch deadline elapsed.
    #[error("guarded navigation stopped after {completed} prior taps ({kind:?})", kind = .outcome.kind())]
    Stopped {
        /// Number of taps before the affected key.
        completed: usize,
        /// The checked refusal or deadline result, including any release receipt.
        outcome: Box<GuardedKeyOutcome>,
    },
    /// The current tap failed validation or could not be authenticated.
    #[error("guarded input failed after {completed} prior taps: {source}")]
    Input {
        /// Number of taps before the affected key.
        completed: usize,
        /// Failure of the individual guarded transaction.
        #[source]
        source: GuardedKeyError,
    },
}

impl<T: Transport> AutomationSession<'_, T> {
    /// Follow the first and subsequent navigation steps and verify return to the first screen.
    ///
    /// A fresh [capture](Self::capture_screen) must match every byte of each
    /// step's reference before [one guarded tap](Self::guarded_tap_key).
    /// Each tap has its own 1.5 s dispatch deadline. After each release and
    /// receipt check, wait 140 ms before the next capture. The final capture
    /// must match `first.before` exactly and is returned with its fresh lease.
    /// There is no overall deadline or automatic rollback.
    ///
    /// Cancellation sends no additional commands. A cancelled capture or
    /// tap poisons the session and can leave a key pressed. Cancellation
    /// during a settling delay leaves the session usable with an unverified
    /// screen. Inspect the display before attempting further input.
    ///
    /// # Errors
    ///
    /// Returns [`NavigationError::ScreenMismatch`] at the first unexpected
    /// screen, [`NavigationError::Capture`] or [`NavigationError::Input`] on
    /// an underlying error, and [`NavigationError::Stopped`] on an authenticated
    /// context change or deadline expiry.
    pub async fn guarded_round_trip(
        &mut self,
        first: NavigationStep<'_>,
        following: &[NavigationStep<'_>],
    ) -> Result<AutomationSnapshot, NavigationError> {
        let steps = std::iter::once(first).chain(following.iter().copied());
        for (completed, step) in steps.enumerate() {
            let observed = self.check_screen(step.before, completed).await?;
            let outcome = self
                .guarded_tap_key(&observed, step.key.into())
                .await
                .map_err(|source| NavigationError::Input { completed, source })?;
            if outcome.kind() != GuardedKeyOutcomeKind::Dispatched {
                return Err(NavigationError::Stopped {
                    completed,
                    outcome: Box::new(outcome),
                });
            }
            tokio::time::sleep(NAVIGATION_SETTLE).await;
        }
        self.check_screen(first.before, following.len() + 1).await
    }

    async fn check_screen(
        &mut self,
        expected: &ScreenFrame,
        completed: usize,
    ) -> Result<AutomationSnapshot, NavigationError> {
        let observed = self
            .capture_screen()
            .await
            .map_err(|source| NavigationError::Capture { completed, source })?;
        if observed.frame() != expected {
            self.guarded_input_lease = None;
            return Err(NavigationError::ScreenMismatch { completed });
        }
        Ok(observed)
    }
}
