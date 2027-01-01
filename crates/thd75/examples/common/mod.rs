//! What the examples share that use programming mode: Ctrl-C must not leave the
//! radio in it.

use std::error::Error as StdError;
use std::time::Duration;

use cli_console::Signal;
use kenwood_thd75::Error;
use kenwood_thd75::radio::programming::McpStop;

/// Time after a signal for the rest of the page, the end of programming mode
/// and the new connection.
const PATIENCE: Duration = Duration::from_secs(30);

/// Waits for `work`, which uses programming mode. If `signal` comes first, this
/// ends the mode after the page that is being transferred.
///
/// `stop` must be the one that the radio has; see `Radio::set_mcp_stop`. As
/// long as the radio is in programming mode, `work` must not call `println!` or
/// `eprint!`: after SIGHUP the terminal is gone, and they panic.
///
/// # Errors
///
/// Returns the error of `work`. After a signal it always returns an error, also
/// if the work was completed. This says what state the radio is in and what to
/// do.
pub(crate) async fn until_signal<R>(
    stop: &McpStop,
    signal: impl Future<Output = Signal>,
    work: impl Future<Output = Result<R, Error>>,
) -> Result<R, Box<dyn StdError + Send + Sync>> {
    tokio::pin!(work);
    let signal = tokio::select! {
        biased;
        signal = signal => signal,
        result = &mut work => return Ok(result?),
    };
    stop.request();
    let state = match tokio::time::timeout(PATIENCE, work).await {
        Ok(Ok(_)) => {
            "the transfer was complete, and the radio has left programming mode".to_owned()
        }
        Ok(Err(Error::McpEndedEarly)) => {
            "the radio is not in programming mode, and its memory is unchanged".to_owned()
        }
        // It says what to do at the radio.
        Ok(Err(error)) => error.to_string(),
        Err(_) => format!(
            "the radio did not finish within {PATIENCE:?}; if the display shows PROG MCP, switch \
             the radio off and on"
        ),
    };
    Err(format!("the program was stopped (signal {signal}); {state}").into())
}
