// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The HTTP client of the survey and the harvest.

use std::num::NonZeroUsize;
use std::time::Duration;

/// Why no complete answer came from a server.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// The server was not found or not reached, redirected more than five
    /// times, or did not answer in time.
    #[error("{0}")]
    Http(#[from] reqwest::Error),
    /// The answer is longer than allowed.
    #[error("the answer has more than {maximum} bytes")]
    TooLarge {
        /// How long it may be.
        maximum: NonZeroUsize,
    },
    /// There is not enough memory for the answer.
    #[error("no memory for the answer: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
}

#[derive(Debug)]
pub(crate) struct HttpResponse {
    pub(crate) status: reqwest::StatusCode,
    pub(crate) body: Vec<u8>,
}

/// A client that names itself `user_agent` and gives up after `timeout`.
pub(crate) fn client(
    user_agent: &str,
    timeout: Duration,
) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .user_agent(user_agent)
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(5))
        .pool_max_idle_per_host(1)
        .build()
}

/// Get a page of at most `maximum` bytes. Every status is an answer.
pub(crate) async fn fetch(
    client: &reqwest::Client,
    url: reqwest::Url,
    maximum: NonZeroUsize,
) -> Result<HttpResponse, FetchError> {
    let mut response = client.get(url).send().await?;
    let status = response.status();
    if response
        .content_length()
        .is_some_and(|length| usize::try_from(length).map_or(true, |length| length > maximum.get()))
    {
        return Err(FetchError::TooLarge { maximum });
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let length = body
            .len()
            .checked_add(chunk.len())
            .filter(|length| *length <= maximum.get())
            .ok_or(FetchError::TooLarge { maximum })?;
        body.try_reserve(length - body.len())
            .map_err(FetchError::Allocation)?;
        body.extend_from_slice(&chunk);
    }
    Ok(HttpResponse { status, body })
}
