//! The client of the XLX registry.

use std::num::NonZeroUsize;
use std::time::Duration;

use dstar_gateway_core::hosts::{HostEntry, HostFileError, parse_xlx_directory};
use tokio::time::{Instant, timeout_at};

const DIRECTORY_URL: &str = "http://xlxapi.rlx.lu/api.php?do=GetReflectorHostname";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_LIMIT: NonZeroUsize = NonZeroUsize::new(2 * 1024 * 1024).unwrap();

/// Why the list was not fetched.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InsecurePlaintextXlxDirectoryFetchError {
    /// The request or the transfer failed.
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    /// The registry answered with an error or a redirect.
    #[error("the registry answered with the HTTP status {0}")]
    Status(reqwest::StatusCode),
    /// The list was not complete within this time.
    #[error("the list did not arrive within {0:?}")]
    Timeout(Duration),
    /// The clock cannot represent the end of this time.
    #[error("a limit of {0:?} is too long")]
    DeadlineOverflow(Duration),
    /// The list is longer than this limit in bytes.
    #[error("the list has more than {0} bytes")]
    TooLarge(NonZeroUsize),
    /// The list is not UTF-8.
    #[error("the list is not UTF-8: {0}")]
    Text(#[from] std::string::FromUtf8Error),
    /// A line of the list is malformed.
    #[error(transparent)]
    Host(#[from] HostFileError),
}

/// Fetches the list of the XLX registry. The program decides which of its
/// addresses it trusts.
///
/// The limits are 10 seconds and 2 MiB, unless [`Self::with_limits`] sets
/// others.
///
/// ```no_run
/// use dstar_gateway::insecure_plaintext_xlx_directory::InsecurePlaintextXlxDirectoryFetcher;
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let fetcher = InsecurePlaintextXlxDirectoryFetcher::new()?;
/// for entry in fetcher.fetch_over_plaintext_http().await? {
///     println!("{} {} {}", entry.name, entry.protocol, entry.endpoint);
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct InsecurePlaintextXlxDirectoryFetcher {
    client: reqwest::Client,
    timeout: Duration,
    limit: NonZeroUsize,
}

impl InsecurePlaintextXlxDirectoryFetcher {
    /// Creates a client that follows no redirect.
    ///
    /// # Errors
    ///
    /// [`InsecurePlaintextXlxDirectoryFetchError::Http`] if the HTTP client
    /// cannot start.
    pub fn new() -> Result<Self, InsecurePlaintextXlxDirectoryFetchError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self::with_client(client))
    }

    /// Uses this HTTP client, which decides about proxies and redirects. The
    /// limits for time and length stay.
    #[must_use]
    pub const fn with_client(client: reqwest::Client) -> Self {
        Self {
            client,
            timeout: DEFAULT_TIMEOUT,
            limit: DEFAULT_LIMIT,
        }
    }

    /// Sets the time for the whole request, and the longest list in bytes.
    #[must_use]
    pub const fn with_limits(mut self, timeout: Duration, limit: NonZeroUsize) -> Self {
        self.timeout = timeout;
        self.limit = limit;
        self
    }

    /// Fetches the list and reads it with [`parse_xlx_directory`].
    ///
    /// The entries have the source [`HostSource::XlxDirectory`], so a
    /// [`HostDirectory`] never prefers them to those of another list.
    ///
    /// [`HostSource::XlxDirectory`]: dstar_gateway_core::hosts::HostSource::XlxDirectory
    /// [`HostDirectory`]: dstar_gateway_core::hosts::HostDirectory
    ///
    /// # Errors
    ///
    /// [`InsecurePlaintextXlxDirectoryFetchError`]. One malformed line refuses
    /// the whole list.
    ///
    /// # Cancellation
    ///
    /// Dropping the future ends the request. The client can be used again.
    pub async fn fetch_over_plaintext_http(
        &self,
    ) -> Result<Vec<HostEntry>, InsecurePlaintextXlxDirectoryFetchError> {
        self.fetch_url(DIRECTORY_URL).await
    }

    async fn fetch_url(
        &self,
        url: &str,
    ) -> Result<Vec<HostEntry>, InsecurePlaintextXlxDirectoryFetchError> {
        if self.timeout.is_zero() {
            return Err(InsecurePlaintextXlxDirectoryFetchError::Timeout(
                self.timeout,
            ));
        }
        let cutoff = Instant::now().checked_add(self.timeout).ok_or(
            InsecurePlaintextXlxDirectoryFetchError::DeadlineOverflow(self.timeout),
        )?;
        timeout_at(cutoff, async {
            let mut response = self.client.get(url).send().await?;
            if !response.status().is_success() {
                return Err(InsecurePlaintextXlxDirectoryFetchError::Status(
                    response.status(),
                ));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                if body.len().saturating_add(chunk.len()) > self.limit.get() {
                    return Err(InsecurePlaintextXlxDirectoryFetchError::TooLarge(
                        self.limit,
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            let text = String::from_utf8(body)?;
            parse_xlx_directory(&text).map_err(Into::into)
        })
        .await
        .map_err(|_| InsecurePlaintextXlxDirectoryFetchError::Timeout(self.timeout))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dstar_gateway_core::ProtocolKind;
    use dstar_gateway_core::hosts::HostSource;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    async fn serve(
        body: Vec<u8>,
    ) -> Result<(String, tokio::task::JoinHandle<std::io::Result<()>>), std::io::Error> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/", listener.local_addr()?);
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await?;
            let mut request = [0_u8; 4096];
            let _bytes = socket.read(&mut request).await?;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(header.as_bytes()).await?;
            socket.write_all(&body).await?;
            Ok(())
        });
        Ok((url, task))
    }

    /// A fetcher for at most 64 bytes in two seconds.
    fn fetcher() -> Result<InsecurePlaintextXlxDirectoryFetcher, reqwest::Error> {
        let client = reqwest::Client::builder().no_proxy().build()?;
        let limit = const { NonZeroUsize::new(64).unwrap() };
        Ok(InsecurePlaintextXlxDirectoryFetcher::with_client(client)
            .with_limits(Duration::from_secs(2), limit))
    }

    #[tokio::test(start_paused = true)]
    async fn the_limit_runs_on_the_clock_of_tokio() -> TestResult {
        let silent = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/", silent.local_addr()?);
        // Tokio's clock is now a minute ahead of that of the computer.
        tokio::time::advance(Duration::from_secs(60)).await;
        let start = Instant::now();
        let result = fetcher()?.fetch_url(&url).await;
        assert!(
            matches!(
                result,
                Err(InsecurePlaintextXlxDirectoryFetchError::Timeout(_))
            ),
            "{result:?}"
        );
        assert_eq!(start.elapsed(), Duration::from_secs(2), "the wait");
        Ok(())
    }

    #[tokio::test]
    async fn limits_and_invalid_rows_reject_the_whole_response() -> TestResult {
        let fetcher = fetcher()?;
        let (url, task) = serve(vec![b'x'; 65]).await?;
        let result = fetcher.fetch_url(&url).await;
        assert!(
            matches!(
                result,
                Err(InsecurePlaintextXlxDirectoryFetchError::TooLarge(_))
            ),
            "{result:?}"
        );
        task.await??;
        let (url, task) = serve(b"REF030 localhost 20001\nXRF030 localhost 0\n".to_vec()).await?;
        let result = fetcher.fetch_url(&url).await;
        assert!(
            matches!(
                result,
                Err(InsecurePlaintextXlxDirectoryFetchError::Host(_))
            ),
            "{result:?}"
        );
        task.await??;
        let (url, task) = serve(b"REF030 localhost 20001\n".to_vec()).await?;
        let rows = fetcher.fetch_url(&url).await?;
        assert_eq!(
            rows.iter()
                .map(|row| (row.protocol, row.source))
                .collect::<Vec<_>>(),
            [(ProtocolKind::DPlus, HostSource::XlxDirectory)],
            "rows of the response"
        );
        task.await??;
        Ok(())
    }
}
