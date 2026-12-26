//! Walks through known screens and back, with a picture of each screen to
//! compare.
//!
//! This example opens the menu and closes it again. `home` and `menu` are
//! captures that you took and checked before:
//!
//! ```rust,no_run
//! use kenwood_thd75::SerialTransport;
//! use kenwood_thd75::radio::automation::AutomationSession;
//! use kenwood_thd75::radio::automation::workflow::{
//!     NavigationError, NavigationKey, NavigationStep,
//! };
//! use kenwood_thd75::screen::ScreenFrame;
//!
//! async fn open_and_close_menu(
//!     session: &mut AutomationSession<'_, SerialTransport>,
//!     home: &ScreenFrame,
//!     menu: &ScreenFrame,
//! ) -> Result<(), NavigationError> {
//!     let open = NavigationStep { before: home, key: NavigationKey::Menu };
//!     let close = NavigationStep { before: menu, key: NavigationKey::Menu };
//!     let _home_again = session.guarded_round_trip(open, &[close]).await?;
//!     Ok(())
//! }
//! ```
//!
//! Every pixel must match, also the clock and the S-meter. Use only keys that
//! move through a menu: a round trip compares screens, and it does not set back
//! a value that a key changed. Leave out screens that ask for a pairing or a
//! passkey.

use std::fmt;

use kenwood_transport::Transport;

use super::{
    AutomationSession, AutomationSnapshot, FrontPanelKey, GuardedKeyError, GuardedKeyOutcome,
    GuardedKeyOutcomeKind, NAVIGATION_SETTLE,
};
use crate::screen::ScreenFrame;

/// A key for a [`NavigationStep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavigationKey {
    /// `[MENU]`, which opens and closes the menu.
    Menu,
    /// `[MODE]`, which goes back where the screen says so.
    Mode,
    /// Up on the direction pad.
    Up,
    /// Down on the direction pad.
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

/// A screen and the key to press on it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NavigationStep<'a> {
    /// The screen must look like this, in every pixel, before the key is pressed.
    pub before: &'a ScreenFrame,
    /// The key to press.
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

/// Why a round trip stopped.
///
/// No further key was sent, so look at the radio before you go on. The counts
/// hold the keys that were pressed for certain; after
/// [`Self::Stopped`] and [`Self::Input`], one more key may have been pressed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NavigationError {
    /// The screen could not be captured.
    #[error("screen capture failed after {completed} taps: {source}")]
    Capture {
        /// Keys pressed so far.
        completed: usize,
        /// Why the capture failed.
        #[source]
        source: crate::Error,
    },
    /// The screen looked different from the picture.
    #[error("unexpected screen after {completed} taps. Check the display before further input")]
    ScreenMismatch {
        /// Keys pressed so far: 0 at the first screen, all of them if only the last
        /// screen differed.
        completed: usize,
    },
    /// The screen changed just before the key, or the time limit of
    /// [`AutomationSession::guarded_tap_key`] ran out.
    #[error("guarded navigation stopped after {completed} prior taps ({kind:?})", kind = .outcome.kind())]
    Stopped {
        /// Keys pressed before this one.
        completed: usize,
        /// What became of this key.
        outcome: Box<GuardedKeyOutcome>,
    },
    /// The key command failed, and the session has ended.
    #[error("guarded input failed after {completed} prior taps: {source}")]
    Input {
        /// Keys pressed before this one.
        completed: usize,
        /// Why the command failed.
        #[source]
        source: GuardedKeyError,
    },
}

impl<T: Transport> AutomationSession<'_, T> {
    /// Goes through the steps, checks that the first screen is back, and returns
    /// the last capture.
    ///
    /// Before each key it captures the screen and compares it with the picture of
    /// the step. After each key it waits 140 ms. The first difference or error
    /// stops the walk; it does not go back. There is no time limit for the whole
    /// walk.
    ///
    /// A dropped future sends nothing more. If a command was under way, the session
    /// has ended and a key can still be down.
    ///
    /// # Errors
    ///
    /// See [`NavigationError`]. After [`NavigationError::ScreenMismatch`] and
    /// [`NavigationError::Stopped`] the session stays usable.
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
