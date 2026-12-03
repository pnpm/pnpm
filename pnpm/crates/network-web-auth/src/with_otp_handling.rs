use pnpm_diagnostics::miette::{
    self,
    Diagnostic,
};
use pnpm_reporter::Reporter;
use serde_json::Value;

use crate::{
    WebAuthTimeoutError,
    capabilities::{
        Clock,
        EnterKeyListener,
        OpenUrl,
        PromptError,
        PromptOtp,
        Sleep,
        StdinIsTty,
        StdoutIsTty,
        WebAuthFetch,
    },
    format_auth_url_message::format_auth_url_message,
    global_log::{
        global_info,
        global_warn,
    },
    npm_notices::report_npm_notices,
    poll_for_web_auth_token::{
        WebAuthFetchOptions,
        WebAuthTokenPollParams,
        poll_for_web_auth_token,
    },
    prompt_browser_open::prompt_browser_open,
};

/// The `authUrl` / `doneUrl` an OTP challenge may carry. Both are optional
/// because a registry may send neither (a classic OTP) or a malformed
/// body.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OtpErrorBody {
    pub auth_url: Option<String>,
    pub done_url: Option<String>,
}

/// An EOTP challenge surfaced by an operation's error: the registry
/// signalled `code: 'EOTP'`, optionally carrying a challenge body.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OtpChallenge {
    pub body: Option<OtpErrorBody>,
    /// The [`npm_notices`](pnpm_network::npm_notices) of the response that carried
    /// the challenge, shown before the user is asked to authenticate.
    pub notices: Vec<String>,
}

impl OtpChallenge {
    #[must_use]
    pub fn with_notices(mut self, notices: Vec<String>) -> Self {
        self.notices = notices;
        self
    }
}

/// Implemented by an operation's error type so [`with_otp_handling`] can
/// detect an EOTP challenge and read its body. Returning `Some` signals
/// that the error is an EOTP challenge (`code: 'EOTP'`).
pub trait OtpError {
    fn as_otp_challenge(&self) -> Option<OtpChallenge>;
}

/// The challenge a `401` response body carries, or `None` when the body is
/// a plain authentication failure: a JSON body with both `authUrl` and
/// `doneUrl` is the web-based flow, a body mentioning `one-time pass` (npm's
/// classic wording) is a classic OTP challenge.
#[must_use]
pub fn otp_challenge_from_unauthorized_body(body: &[u8]) -> Option<OtpChallenge> {
    if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(body)
        && let (Some(auth_url), Some(done_url)) = (map.get("authUrl"), map.get("doneUrl"))
    {
        return Some(OtpChallenge {
            body: Some(OtpErrorBody {
                auth_url: auth_url.as_str().map(str::to_owned),
                done_url: done_url.as_str().map(str::to_owned),
            }),
            notices: Vec::new(),
        });
    }
    if String::from_utf8_lossy(body).to_ascii_lowercase().contains("one-time pass") {
        return Some(OtpChallenge::default());
    }
    None
}

/// Synthetic EOTP error meant to be thrown by an operation passed to
/// [`with_otp_handling`] and caught by it, never to propagate elsewhere.
#[derive(Debug, derive_more::Display, derive_more::Error, Clone)]
#[display(
    "This error was meant to be caught by `with_otp_handling`, not to propagate to other parts of \
     the code"
)]
pub struct SyntheticOtpError {
    body: Option<OtpErrorBody>,
}

impl SyntheticOtpError {
    #[must_use]
    pub fn new(body: Option<OtpErrorBody>) -> Self {
        SyntheticOtpError { body }
    }

    /// Build a challenge from an arbitrary JSON body, keeping only string
    /// `authUrl` / `doneUrl` fields and warning (via the `R: Reporter`
    /// global-warn seam) when either is present with a non-string type.
    #[must_use]
    pub fn from_unknown_body<Reporter: self::Reporter>(body: Option<&Value>) -> Self {
        let Some(Value::Object(map)) = body else {
            return SyntheticOtpError { body: None };
        };
        let auth_url = extract_url_field::<Reporter>(map, "authUrl");
        let done_url = extract_url_field::<Reporter>(map, "doneUrl");
        SyntheticOtpError { body: Some(OtpErrorBody { auth_url, done_url }) }
    }
}

impl OtpError for SyntheticOtpError {
    fn as_otp_challenge(&self) -> Option<OtpChallenge> {
        Some(OtpChallenge { body: self.body.clone(), notices: Vec::new() })
    }
}

fn extract_url_field<Reporter: self::Reporter>(
    map: &serde_json::Map<String, Value>,
    field: &str,
) -> Option<String> {
    match map.get(field) {
        None => None,
        Some(Value::String(value)) => Some(value.clone()),
        Some(other) => {
            global_warn::<Reporter>(format!(
                "OTP error body: {field} has type {}, expected string",
                js_typeof(other),
            ));
            None
        }
    }
}

/// JavaScript's `typeof` for a JSON value, used in the warning text.
/// Note `typeof null === 'object'` and `typeof [] === 'object'`.
fn js_typeof(value: &Value) -> &'static str {
    match value {
        Value::Null | Value::Array(_) | Value::Object(_) => "object",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
    }
}

/// The registry required additional authentication but the terminal is not
/// interactive (`ERR_PNPM_OTP_NON_INTERACTIVE`).
#[derive(Debug, derive_more::Display, derive_more::Error, Diagnostic)]
#[display(
    "The registry requires additional authentication, but pnpm is not running in an interactive \
     terminal"
)]
#[diagnostic(
    code(ERR_PNPM_OTP_NON_INTERACTIVE),
    help(
        "Re-run this command in an interactive terminal to complete authentication, or provide the \
         --otp option if you are using a classic one-time password (OTP)"
    )
)]
pub struct OtpNonInteractiveError {
    #[error(not(source))]
    pub auth_url: Option<String>,
    #[error(not(source))]
    pub done_url: Option<String>,
}

impl OtpNonInteractiveError {
    #[must_use]
    pub fn new(body: Option<OtpErrorBody>) -> Self {
        match body {
            Some(OtpErrorBody { auth_url, done_url }) => OtpNonInteractiveError {
                auth_url: auth_url.as_deref().and_then(canonical_http_url),
                done_url: done_url.as_deref().and_then(canonical_http_url),
            },
            None => OtpNonInteractiveError { auth_url: None, done_url: None },
        }
    }
}

/// Canonical serialization of an `http`/`https` URL with any userinfo
/// (`user:pass@`) stripped; `None` for an unparsable URL or any other scheme.
///
/// These URLs come from the registry and get displayed, opened in a browser,
/// and carried on errors for machine consumption: the scheme restriction
/// keeps a malicious registry from injecting e.g. a `javascript:` URL into
/// something that opens it, and stripping userinfo keeps credential-shaped
/// data out of logs (the capability tokens automation needs live in the
/// path/query, which are preserved).
fn canonical_http_url(value: &str) -> Option<String> {
    let mut parsed = url::Url::parse(value).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    parsed.set_username("").ok()?;
    parsed.set_password(None).ok()?;
    Some(parsed.to_string())
}

/// The registry asked for an OTP a second time after one was already
/// supplied (`ERR_PNPM_OTP_SECOND_CHALLENGE`).
#[derive(Debug, derive_more::Display, derive_more::Error, Diagnostic)]
#[display(
    "The registry requested a one-time password (OTP) a second time after one was already provided"
)]
#[diagnostic(
    code(ERR_PNPM_OTP_SECOND_CHALLENGE),
    help(
        "This is unexpected behavior from the registry. Try the command again later and, if the \
         issue persists, verify that your registry supports OTP-based authentication or contact \
         the registry administrator."
    )
)]
pub struct OtpSecondChallengeError;

/// Failure surface of [`with_otp_handling`]. `Operation` carries the
/// caller's own error (the original challenge re-thrown, or a non-OTP
/// failure from either operation attempt); the rest are this crate's
/// errors.
#[derive(Debug, derive_more::Display, derive_more::Error, Diagnostic)]
pub enum WithOtpError<Error: Diagnostic + 'static> {
    #[diagnostic(transparent)]
    Operation(Error),

    #[diagnostic(transparent)]
    NonInteractive(OtpNonInteractiveError),

    #[diagnostic(transparent)]
    SecondChallenge(OtpSecondChallengeError),

    #[diagnostic(transparent)]
    Timeout(WebAuthTimeoutError),

    Prompt(PromptError),
}

/// OTP challenge handling shared across a series of operations.
///
/// The first operation runs without a one-time password (the caller may
/// still send a configured `--otp`); the password a challenge yields is
/// kept and passed to every later operation, so a batch of operations
/// costs one proof of presence instead of one per operation. When a kept
/// password stops being accepted (a classic OTP expires within a minute)
/// the challenge that follows obtains a new one and the operation that
/// triggered it is retried with it.
#[derive(Debug, Clone)]
pub struct OtpSession {
    fetch_options: WebAuthFetchOptions,
    otp: Option<String>,
}

impl OtpSession {
    #[must_use]
    pub fn new(fetch_options: WebAuthFetchOptions) -> Self {
        OtpSession { fetch_options, otp: None }
    }

    /// Run `operation` with the one-time password this session holds,
    /// obtaining one on demand. See [`with_otp_handling`] for the
    /// single-operation form and for the `Operation` bound's rationale.
    pub async fn run<Sys, Reporter, Token, Error, Operation, Fut>(
        &mut self,
        mut operation: Operation,
    ) -> Result<Token, WithOtpError<Error>>
    where
        Sys: Clock
            + Sleep
            + WebAuthFetch
            + StdinIsTty
            + StdoutIsTty
            + EnterKeyListener
            + OpenUrl
            + PromptOtp,
        Reporter: self::Reporter,
        Error: OtpError + Diagnostic + 'static,
        Operation: FnMut(Option<String>) -> Fut,
        Fut: Future<Output = Result<Token, Error>>,
    {
        let error = match operation(self.otp.clone()).await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };

        let Some(challenge) = error.as_otp_challenge() else {
            return Err(WithOtpError::Operation(error));
        };

        let Some(otp) =
            resolve_otp_challenge::<Sys, Reporter, Error>(challenge, self.fetch_options.clone())
                .await?
        else {
            return Err(WithOtpError::Operation(error));
        };
        self.otp = Some(otp.clone());

        match operation(Some(otp)).await {
            Ok(value) => Ok(value),
            Err(retry_error) if retry_error.as_otp_challenge().is_some() => {
                Err(WithOtpError::SecondChallenge(OtpSecondChallengeError))
            }
            Err(retry_error) => Err(WithOtpError::Operation(retry_error)),
        }
    }
}

/// Satisfy an OTP challenge, either through the web-based authentication
/// flow (when the challenge carries both `authUrl` and `doneUrl`) or by
/// prompting for a classic one-time password. `Ok(None)` means the user
/// supplied none, which leaves the challenge unsatisfied.
async fn resolve_otp_challenge<Sys, Reporter, Error>(
    challenge: OtpChallenge,
    fetch_options: WebAuthFetchOptions,
) -> Result<Option<String>, WithOtpError<Error>>
where
    Sys: Clock
        + Sleep
        + WebAuthFetch
        + StdinIsTty
        + StdoutIsTty
        + EnterKeyListener
        + OpenUrl
        + PromptOtp,
    Reporter: self::Reporter,
    Error: Diagnostic + 'static,
{
    report_npm_notices::<Reporter>(&challenge.notices);
    if !Sys::stdin_is_tty() || !Sys::stdout_is_tty() {
        return Err(WithOtpError::NonInteractive(OtpNonInteractiveError::new(challenge.body)));
    }

    let web_auth_urls = match &challenge.body {
        Some(OtpErrorBody {
            auth_url: Some(auth_url),
            done_url: Some(done_url),
        }) => canonical_http_url(auth_url).zip(canonical_http_url(done_url)),
        _ => None,
    };

    match web_auth_urls {
        Some((auth_url, done_url)) => {
            global_info::<Reporter>(format_auth_url_message::<Reporter>(&auth_url).to_string());
            let poll = poll_for_web_auth_token::<Sys>(WebAuthTokenPollParams {
                done_url,
                fetch_options,
                timeout_ms: None,
            });
            prompt_browser_open::<Sys, Reporter, _, _>(&auth_url, poll).await
                .map(Some)
                .map_err(WithOtpError::Timeout)
        }
        None => {
            match Sys::input("This operation requires a one-time password.\nEnter OTP").await {
                Ok(value) => Ok(value.filter(|otp| !otp.is_empty())),
                // The user aborted the prompt: leave the challenge unsatisfied.
                Err(PromptError::Cancelled) => Ok(None),
                Err(other) => Err(WithOtpError::Prompt(other)),
            }
        }
    }
}

/// Run `operation`, transparently satisfying an OTP challenge if it raises
/// one.
///
/// On the first [`OtpError`] the operation returns, this either drives the
/// web-based authentication flow (when the challenge body carries both
/// `authUrl` and `doneUrl`) or prompts for a classic OTP, then retries the
/// operation once with the obtained one-time password. Any non-OTP error,
/// or an OTP challenge with no usable code, propagates unchanged.
///
/// Use [`OtpSession`] instead when several operations authenticate against
/// the same registry in one run, so they share one one-time password.
pub async fn with_otp_handling<Sys, Reporter, Token, Error, Operation, Fut>(
    fetch_options: WebAuthFetchOptions,
    operation: Operation,
) -> Result<Token, WithOtpError<Error>>
where
    Sys: Clock
        + Sleep
        + WebAuthFetch
        + StdinIsTty
        + StdoutIsTty
        + EnterKeyListener
        + OpenUrl
        + PromptOtp,
    Reporter: self::Reporter,
    Error: OtpError + Diagnostic + 'static,
    // The operation is a plain `FnMut` returning a named future `Fut`, not an
    // `AsyncFnMut`. `AsyncFnMut`'s per-call `CallRefFuture<'a>` is higher-ranked
    // over the closure's `&mut` borrow, so a `Send` bound on the resulting
    // future would have to hold `for<'a>`, which the compiler cannot prove for
    // the CLI's `Send`-required command future. A concrete `Fut` makes `Send`
    // an ordinary, non-higher-ranked obligation. The one-time password is passed
    // by value so `Fut` borrows nothing from the closure.
    Operation: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<Token, Error>>,
{
    OtpSession::new(fetch_options).run::<Sys, Reporter, Token, Error, Operation, Fut>(operation)
        .await
}

#[cfg(test)]
mod tests;
