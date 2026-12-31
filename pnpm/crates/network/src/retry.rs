//! Registry requests, metadata reads and archive extraction share a backoff policy.
//! Each operation owns one retry budget around all the steps it can repeat.

use std::{
    future::Future,
    time::Duration,
};

use reqwest::{
    Client,
    RequestBuilder,
    Response,
    StatusCode,
};

use crate::{
    AuthHeaders,
    SecureAuthResponse,
    ThrottledClient,
    ThrottledClientGuard,
    is_permanent_error,
    redact_url_credentials,
    redact_url_for_display,
};

/// A retry budget counts retries after the initial attempt.
#[derive(Debug, Clone, Copy)]
pub struct RetryOpts {
    pub retries: u32,
    pub factor: u32,
    pub min_timeout: Duration,
    pub max_timeout: Duration,
}

impl Default for RetryOpts {
    fn default() -> Self {
        Self {
            retries: 2,
            factor: 4,
            min_timeout: Duration::from_millis(Self::DEFAULT_MIN_MS),
            max_timeout: Duration::from_millis(Self::DEFAULT_MAX_MS),
        }
    }
}

impl RetryOpts {
    pub const DEFAULT_MIN_MS: u64 = 500;
    pub const DEFAULT_MAX_MS: u64 = 60_000;

    /// Zero-based exponential backoff with up to one base interval of jitter.
    #[must_use]
    pub fn delay_for(self, attempt: u32) -> Duration {
        self.delay_after(attempt, Duration::ZERO)
    }

    /// The server can extend the backoff up to the configured ceiling.
    #[must_use]
    pub fn delay_after(self, attempt: u32, retry_after: Duration) -> Duration {
        let random = getrandom::u64()
            .unwrap_or_else(|error| {
                tracing::debug!(%error, "Retrying without jitter");
                0
            });
        self.jittered_delay(attempt, retry_after, random)
    }

    fn jittered_delay(self, attempt: u32, retry_after: Duration, random: u64) -> Duration {
        let factor = u64::from(self.factor).saturating_pow(attempt);
        let millis = u64::try_from(self.min_timeout.as_millis()).unwrap_or(u64::MAX);
        let base = millis.saturating_mul(factor);
        let jitter = Duration::from_millis(random % base.saturating_add(1));
        Duration::from_millis(base)
            .max(retry_after)
            .saturating_add(jitter)
            .min(self.max_timeout)
    }
}

/// Delay requested by a rate-limited or unavailable registry.
#[must_use]
pub fn registry_retry_after(response: &Response) -> Duration {
    match response.status() {
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => retry_after(response),
        _ => Duration::ZERO,
    }
}

/// Parse Retry-After as delay seconds or an HTTP date.
#[must_use]
pub fn retry_after(response: &Response) -> Duration {
    let Some(value) = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .map(reqwest::header::HeaderValue::to_str)
        .and_then(Result::ok)
    else {
        return Duration::ZERO;
    };
    if value.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(seconds) = value.parse::<u64>()
    {
        return Duration::from_secs(seconds);
    }
    httpdate::parse_http_date(value)
        .ok()
        .and_then(|date| {
            date.duration_since(std::time::SystemTime::now())
                .ok()
        })
        .unwrap_or_default()
}

#[must_use]
pub fn should_retry_status(status: StatusCode) -> bool {
    status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

/// Issue the request built by `build_request` against `url`, retrying
/// transport errors and retryable responses ([`should_retry_status`])
/// under `retry_opts`'s exponential backoff.
///
/// Returns the final [`Response`] of *any* status (including 304, 404,
/// and non-retryable 4xx) paired with the [`ThrottledClientGuard`]
/// whose permit was held for the winning attempt. The caller inspects
/// the status (`error_for_status`, 304/404 short-circuits, ...) and keeps
/// the guard alive through body streaming; dropping it earlier would
/// stop the semaphore from bounding the real concurrent socket count
/// (see [`ThrottledClientGuard`]).
///
/// The network permit is acquired once per attempt *inside* the loop,
/// and both the response and its guard are dropped before each backoff
/// sleep, so a flapping registry never pins a socket or parks a
/// concurrency permit during the wait.
pub async fn send_with_retry<'client>(
    http_client: &'client ThrottledClient,
    url: &str,
    retry_opts: RetryOpts,
    build_request: impl FnMut(&Client) -> RequestBuilder,
) -> Result<(ThrottledClientGuard<'client>, Response), reqwest::Error> {
    send_with_retry_at_priority(http_client, url, crate::UNPRIORITIZED, retry_opts, build_request)
        .await
}

/// [`send_with_retry`] queueing at an explicit `priority`, the way a
/// caller opts its requests into the [`crate::BACKGROUND`] class.
pub async fn send_with_retry_at_priority<'client>(
    http_client: &'client ThrottledClient,
    url: &str,
    priority: u64,
    retry_opts: RetryOpts,
    mut build_request: impl FnMut(&Client) -> RequestBuilder,
) -> Result<(ThrottledClientGuard<'client>, Response), reqwest::Error> {
    let mut retry = RequestRetry::new(url, retry_opts);
    loop {
        let client = http_client.acquire_for_url_with_priority(url, priority).await?;
        let result = build_request(&client)
            .send()
            .await
            .inspect_err(|error| http_client.downscale_on_timeout(url, error))
            .map(|response| (client, response));
        if let Some(result) = retry.finish_attempt(result).await {
            return result;
        }
    }
}

pub(super) struct RequestRetry<'a> {
    url: &'a str,
    opts: RetryOpts,
    attempt: u32,
}

impl<'a> RequestRetry<'a> {
    pub(super) fn new(url: &'a str, opts: RetryOpts) -> Self {
        Self { url, opts, attempt: 0 }
    }

    pub(super) async fn finish_attempt<'client>(
        &mut self,
        result: Result<(ThrottledClientGuard<'client>, Response), reqwest::Error>,
    ) -> Option<Result<(ThrottledClientGuard<'client>, Response), reqwest::Error>> {
        let delay = match result {
            Ok((guard, response))
                if should_retry_status(response.status())
                    && self.attempt < self.opts.retries =>
            {
                let delay = self.opts.delay_after(self.attempt, registry_retry_after(&response));
                warn_retry_status(self.url, response.status(), self.attempt, self.opts, delay);
                drop((guard, response));
                delay
            }
            Ok(result) => return Some(Ok(result)),
            Err(error) => {
                if self.attempt >= self.opts.retries || is_permanent_error(&error) {
                    return Some(Err(error));
                }
                let delay = self.opts.delay_for(self.attempt);
                warn_retry_error(self.url, error, self.attempt, self.opts, delay);
                delay
            }
        };
        tokio::time::sleep(delay).await;
        self.attempt += 1;
        None
    }
}

fn warn_retry_status(
    url: &str,
    status: reqwest::StatusCode,
    attempt: u32,
    retry_opts: RetryOpts,
    delay: std::time::Duration,
) {
    tracing::warn!(
        target: "pnpm_network::retry",
        url = %redact_url_for_display(url),
        ?status,
        attempt = attempt + 1,
        max_attempts = u64::from(retry_opts.retries) + 1,
        ?delay,
        "Request failed; retrying after backoff",
    );
}

fn warn_retry_error(
    url: &str,
    error: reqwest::Error,
    attempt: u32,
    retry_opts: RetryOpts,
    delay: std::time::Duration,
) {
    // reqwest embeds the full request URL in its error, which can
    // carry a secret in the path (e.g. `logout`'s revoke token).
    // The `url=` field already logs the URL the caller handed us
    // (token-free for such callers), so drop the URL from the
    // error to keep it out of the log.
    let error = error.without_url();
    tracing::warn!(
        target: "pnpm_network::retry",
        url = %redact_url_for_display(url),
        error = %redact_url_credentials(&format!("{error:?}")),
        attempt = attempt + 1,
        max_attempts = u64::from(retry_opts.retries) + 1,
        ?delay,
        "Request errored; retrying after backoff",
    );
}

/// Retry an operation whose transient failures carry no server delay.
pub async fn retry_async<Value, Err, Fut>(
    url: &str,
    retry_opts: RetryOpts,
    is_retryable: impl Fn(&Err) -> bool,
    attempt_fn: impl FnMut() -> Fut,
) -> Result<Value, Err>
where
    Fut: Future<Output = Result<Value, Err>>,
    Err: std::fmt::Debug,
{
    retry_async_with_delay(
        url,
        retry_opts,
        move |error| is_retryable(error).then_some(Duration::ZERO),
        attempt_fn,
    )
    .await
}

/// The callback returns `None` for permanent failures. The operation must
/// issue only one attempt so transport and body failures share the budget.
pub async fn retry_async_with_delay<Value, Err, Fut>(
    url: &str,
    retry_opts: RetryOpts,
    retry_after: impl Fn(&Err) -> Option<Duration>,
    mut attempt_fn: impl FnMut() -> Fut,
) -> Result<Value, Err>
where
    Fut: Future<Output = Result<Value, Err>>,
    Err: std::fmt::Debug,
{
    let mut attempt = 0;
    loop {
        match attempt_fn().await {
            Ok(value) => return Ok(value),
            Err(error) if attempt < retry_opts.retries => {
                let Some(server_delay) = retry_after(&error) else { return Err(error) };
                let delay = retry_opts.delay_after(attempt, server_delay);
                tracing::warn!(
                    target: "pnpm_network::retry",
                    url = %redact_url_for_display(url),
                    error = %redact_url_credentials(&format!("{error:?}")),
                    attempt = attempt + 1,
                    max_attempts = u64::from(retry_opts.retries) + 1,
                    ?delay,
                    "Request failed; retrying after backoff",
                );
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) async fn get_secure_bytes(
    client: &ThrottledClient,
    url: &str,
    auth: &AuthHeaders,
    accept: Option<&str>,
    retry_opts: RetryOpts,
    body_limit: usize,
) -> Result<SecureAuthResponse, reqwest::Error> {
    get_bytes(url, retry_opts, || {
        client.get_limited_bytes_with_secure_auth_and_accept(url, auth, accept, body_limit)
    })
    .await
}

pub(crate) async fn get_bytes<Fut>(
    url: &str,
    retry_opts: RetryOpts,
    fetch: impl Fn() -> Fut + Send + Sync,
) -> Result<SecureAuthResponse, reqwest::Error>
where
    Fut: Future<Output = Result<SecureAuthResponse, reqwest::Error>> + Send,
{
    let result = retry_async_with_delay(
        url,
        retry_opts,
        |error| match error {
            SecureAttemptError::Response(response) => Some(response.retry_after),
            SecureAttemptError::Request(error) => {
                (!error.is_redirect() && !is_permanent_error(error)).then_some(Duration::ZERO)
            }
        },
        || async {
            let response = fetch().await
                .map_err(crate::redact_request_error)
                .map_err(SecureAttemptError::Request)?;
            if !response.body_truncated && should_retry_status(response.status) {
                Err(SecureAttemptError::Response(response))
            } else {
                Ok(response)
            }
        },
    )
    .await;
    match result {
        Ok(response) | Err(SecureAttemptError::Response(response)) => Ok(response),
        Err(SecureAttemptError::Request(error)) => Err(error),
    }
}

enum SecureAttemptError {
    Response(SecureAuthResponse),
    Request(reqwest::Error),
}

impl std::fmt::Debug for SecureAttemptError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Response(response) => formatter
                .debug_tuple("HTTP")
                .field(&response.status)
                .finish(),
            // Response bodies and transport error URLs can contain registry credentials.
            Self::Request(_) => formatter.write_str("request transport or body error"),
        }
    }
}

#[cfg(test)]
mod tests;
