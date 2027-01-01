//! The radio while it sends its IF: tuning, and setting it back.
//!
//! `kenwood_thd75` saves the settings, changes them and sets them back. This
//! module decides what follows after an error, and tells the person.

use cli_console::aprintln;
use cli_console::signals::EndSignals;
use kenwood_thd75::types::UsbAudioOutput;
use kenwood_thd75::{Error, IfTapConfig, IfTapSavedState, IfTapSession, Radio};
use kenwood_transport::Transport;
use thd75_listen::output;
use thd75_listen::parser::ListenerFrequency;
use tokio::runtime::Runtime;

use crate::with_end;

#[cfg(test)]
mod tests;

/// Switch the radio to its IF, let `session` use it, and set the radio back.
///
/// `session` gets the settings from before, which [`start`] and [`tune`] need,
/// and the signals that ask the program to end. From the first change of the
/// radio on, none of them ends the program: it waits until `session` looks, or
/// until the radio is set back.
///
/// # Errors
///
/// Returns why the radio does not send its IF, or the error of `session`. An
/// error for a radio that is not as before comes behind it, or alone.
pub(super) fn run<T: Transport, S>(
    rt: &Runtime,
    radio: &mut Radio<T>,
    config: IfTapConfig,
    session: impl FnOnce(&mut Radio<T>, &IfTapSavedState, &mut EndSignals) -> Result<S, String>,
) -> Result<S, String> {
    let mut signals = {
        let _reactor = rt.enter();
        EndSignals::with_hangup().map_err(|error| error.to_string())?
    };
    let entered = rt
        .block_on(radio.enter_if_tap(config))
        .map(IfTapSession::into_saved_state);
    let (saved, result) = match entered {
        Ok(saved) => {
            let result = session(radio, &saved, &mut signals);
            (Some(saved), result)
        }
        Err(error) => {
            let message = format!("configuring the radio for listening: {error}");
            // The library returns the settings only if it could not set them back.
            (error.snapshot, Err(message))
        }
    };
    let restored = saved.map_or(Ok(()), |saved| rt.block_on(restore(radio, &saved)));
    with_end(result, restored)
}

/// Tune Band B. The IF is off meanwhile, because the radio does not tune while
/// it is on.
async fn retune<T: Transport>(
    radio: &mut Radio<T>,
    saved: &IfTapSavedState,
    target: ListenerFrequency,
) -> Result<(), Error> {
    let output = UsbAudioOutput::IntermediateFrequency;
    let _landed = radio
        .retune_if_tap(saved, target.frequency(), output)
        .await?;
    Ok(())
}

/// Tune the radio at the start of a session.
///
/// # Errors
///
/// Returns why the radio is not on the frequency.
pub(super) async fn start<T: Transport>(
    radio: &mut Radio<T>,
    saved: &IfTapSavedState,
    target: ListenerFrequency,
) -> Result<(), String> {
    retune(radio, saved, target)
        .await
        .map_err(|error| output::not_tuned(target, &error.to_string()))
}

/// Do the command `tune`, and return the frequency of the radio after it.
///
/// A radio that stops on the way can be on any frequency, and can send the
/// received sound instead of the IF. So it goes back to `present`, which also
/// selects the IF again.
///
/// # Errors
///
/// Returns why the radio did not go back. Then nobody knows what it sends.
pub(super) async fn tune<T: Transport>(
    radio: &mut Radio<T>,
    saved: &IfTapSavedState,
    present: ListenerFrequency,
    target: ListenerFrequency,
) -> Result<ListenerFrequency, String> {
    let Err(error) = retune(radio, saved, target).await else {
        aprintln!("{}", output::tuned(target));
        return Ok(target);
    };
    aprintln!("Error: {}", output::not_tuned(target, &error.to_string()));
    if matches!(error, Error::VfoTuningRequired { .. }) {
        // Somebody has selected a memory channel at the radio. This was found
        // before anything was changed.
        return Ok(present);
    }
    let returned = match radio.recover_cat().await {
        Ok(()) => retune(radio, saved, present).await,
        blocked => blocked,
    };
    returned.map_err(|error| output::not_returned(present, &error.to_string()))?;
    aprintln!("{}", output::still_listening(present));
    Ok(present)
}

/// Set the radio back, and print the result.
///
/// # Errors
///
/// Returns an error if a setting is not as before.
async fn restore<T: Transport>(
    radio: &mut Radio<T>,
    saved: &IfTapSavedState,
) -> Result<(), String> {
    let warnings = set_back(radio, saved).await;
    if warnings.is_empty() {
        aprintln!("{}", output::goodbye());
        return Ok(());
    }
    for warning in warnings {
        aprintln!("{warning}");
    }
    Err(output::not_restored().to_owned())
}

/// Set the radio back. Returns a line for each setting that is not as before,
/// with its old value and how to set it at the radio.
async fn set_back<T: Transport>(radio: &mut Radio<T>, saved: &IfTapSavedState) -> Vec<String> {
    let connection = radio.recover_cat().await;
    // Without a connection this sends nothing and names every setting.
    let first = radio.restore_if_tap(saved.clone()).await;
    // After a command without an answer, the library leaves out the others.
    let interrupted = connection.is_ok() && radio.cat_recovery_required();
    let report = if interrupted && radio.recover_cat().await.is_ok() {
        radio.restore_if_tap(saved.clone()).await
    } else {
        first
    };

    let failed = report.failures().iter().map(|(step, error)| {
        let cause = connection.as_ref().err().unwrap_or(error);
        let by_hand = saved.by_hand(*step);
        output::restore_warning(&step.to_string(), &cause.to_string(), by_hand.as_deref())
    });
    let left_out = report.not_attempted().iter().map(|step| {
        let by_hand = saved.by_hand(*step);
        output::restore_left_out(&step.to_string(), by_hand.as_deref())
    });
    failed.chain(left_out).collect()
}
