//! The Tokio runtime of a program.

use std::io;
use std::time::Duration;

use tokio::runtime::{Builder, Handle};

/// How long the end of the runtime waits for work in threads.
const END: Duration = Duration::from_secs(1);

/// The system starts no threads for the runtime.
#[derive(Debug, thiserror::Error)]
#[error("cannot start the threads of the program: {0}")]
pub struct RuntimeError(#[source] io::Error);

/// A Tokio runtime with several threads that ends within a second.
///
/// A name lookup runs in a thread, and nothing can stop it. While the name
/// server is silent, it goes on for many seconds. `#[tokio::main]` waits for
/// that at its end, so the program still runs after Ctrl-C and does not react
/// to another one. This runtime waits for one second. What still runs then
/// ends with the process.
///
/// That holds for all work of `tokio::task::spawn_blocking`. If it saves
/// something, wait for it before the future of [`Self::block_on`] ends.
///
/// ```
/// use cli_console::runtime::{Runtime, RuntimeError};
///
/// # async fn record() {}
/// # async fn save() {}
/// fn run() -> Result<(), RuntimeError> {
///     Runtime::new()?.block_on(async {
///         record().await;
///         save().await;
///     });
///     Ok(())
/// }
/// # run()?;
/// # Ok::<(), RuntimeError>(())
/// ```
#[derive(Debug)]
pub struct Runtime {
    /// `None` after the end.
    runtime: Option<tokio::runtime::Runtime>,
    handle: Handle,
}

impl Runtime {
    /// Start the threads, with the clock and the network of Tokio.
    ///
    /// # Errors
    ///
    /// Returns an error if the system refuses that.
    pub fn new() -> Result<Self, RuntimeError> {
        let runtime = Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(RuntimeError)?;
        let handle = runtime.handle().clone();
        Ok(Self {
            runtime: Some(runtime),
            handle,
        })
    }

    /// Run a future on this thread until it ends.
    ///
    /// # Panics
    ///
    /// Panics inside of another future of Tokio.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.handle.block_on(future)
    }

    /// The handle with which other threads start tasks.
    #[must_use]
    pub const fn handle(&self) -> &Handle {
        &self.handle
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(END);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A runtime with a thread that is busy for this time and then sends a
    /// message.
    fn busy(time: Duration) -> Result<(Runtime, mpsc::Receiver<()>), Box<dyn std::error::Error>> {
        let runtime = Runtime::new()?;
        let (start, started) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        let _work = runtime.handle().spawn_blocking(move || {
            let _sent = start.send(());
            thread::sleep(time);
            let _sent = finish.send(());
        });
        started.recv()?;
        Ok((runtime, finished))
    }

    #[test]
    fn the_end_does_not_wait_for_a_thread_that_hangs() -> TestResult {
        let (runtime, _finished) = busy(Duration::from_secs(20))?;
        let start = Instant::now();
        drop(runtime);
        let time = start.elapsed();
        assert!(time < Duration::from_secs(10), "it took {time:?}");
        Ok(())
    }

    #[test]
    fn work_that_takes_less_than_a_second_is_done() -> TestResult {
        let (runtime, finished) = busy(Duration::from_millis(50))?;
        drop(runtime);
        assert_eq!(finished.try_recv(), Ok(()), "the message after the work");
        Ok(())
    }
}
