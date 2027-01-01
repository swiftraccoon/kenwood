//! What ends a run from outside: Ctrl-C, a terminal window that is closed, or a
//! request to end the program.
//!
//! Each of them ends a program that does not listen for it, whatever that is
//! doing. The radio would stay in programming mode then, or a modem, or go on
//! transmitting.

use std::io;

/// Wait for Ctrl-C, for the end of the terminal, or for a request to end the
/// program. From this call on none of them ends it by itself.
#[cfg(unix)]
pub(crate) fn listen() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = hangup.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

/// Wait for Ctrl-C. From this call on it does not end the program by itself.
///
/// A console window that is closed still does. The few seconds that Windows
/// leaves a program then can be too short to put settings of the radio back.
#[cfg(windows)]
pub(crate) fn listen() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        let _pressed = interrupt.recv().await;
    })
}

/// [`listen`], also from this call on. The future has the error, if any.
#[cfg(unix)]
pub(crate) fn received() -> impl Future<Output = io::Result<()>> + Send + 'static {
    let listening = listen();
    async move {
        listening?.await;
        Ok(())
    }
}

/// [`listen`], also from this call on, or wait for the end of the console
/// window. Windows leaves a program some seconds after that, in which it can
/// leave programming mode or end a transmission. The future has the error, if
/// any.
#[cfg(windows)]
pub(crate) fn received() -> impl Future<Output = io::Result<()>> + Send + 'static {
    let closed = tokio::signal::windows::ctrl_close();
    let interrupt = listen();
    async move {
        let mut closed = closed?;
        let interrupt = interrupt?;
        tokio::select! {
            () = interrupt => {}
            _ = closed.recv() => {}
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use std::env;
    use std::error::Error;
    use std::process::Command;
    use std::time::Duration;

    use nix::sys::signal::{Signal, raise};
    use tokio::time::timeout;

    use super::{listen, received};

    type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

    /// Whether this is a copy of the test program that runs the test `name` alone.
    /// If it is not, such a copy runs that test now.
    ///
    /// A signal goes to the whole program, in which other tests wait for Ctrl-C,
    /// too.
    pub(crate) fn is_alone(name: &str) -> TestResult<bool> {
        const COPY: &str = "TMD750_REPL_SIGNAL_TEST";

        if env::var_os(COPY).is_some() {
            return Ok(true);
        }
        let copy = Command::new(env::current_exe()?)
            .args(["--exact", name])
            .env(COPY, "1")
            .output()?;
        assert!(copy.status.success(), "{copy:?}");
        let text = String::from_utf8(copy.stdout)?;
        assert!(text.contains("1 passed"), "{text}");
        Ok(false)
    }

    /// The radio is left in order after a signal, so it may not end the program.
    #[tokio::test]
    async fn a_signal_ends_the_run_and_not_the_program() -> TestResult {
        const NAME: &str = "end_signal::tests::a_signal_ends_the_run_and_not_the_program";
        const LIMIT: Duration = Duration::from_secs(5);

        if !is_alone(NAME)? {
            return Ok(());
        }
        for signal in [Signal::SIGINT, Signal::SIGHUP, Signal::SIGTERM] {
            let ended = listen()?;
            let received = received();
            // Nobody has polled either of them yet.
            raise(signal)?;
            timeout(LIMIT, ended).await?;
            timeout(LIMIT, received).await??;
            // The program goes on although nobody listens any more.
            raise(signal)?;
        }
        Ok(())
    }
}
