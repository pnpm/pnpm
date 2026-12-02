use pnpm_network::{
    ThrottledClient,
    redact_and_sanitize,
};
use pnpm_network_web_auth::{
    AuthUrlMessage,
    Clock,
    EnterKeyListener,
    OpenUrl,
    Sleep,
    StdinIsTty,
    StdoutIsTty,
    WebAuthFetch,
    WebAuthFetchOptions,
    WebAuthTimeoutError,
    WebAuthTokenPollParams,
    format_auth_url_message,
    poll_for_web_auth_token,
    prompt_browser_open,
};
use pnpm_reporter::Reporter;
use pnpm_text_sanitize::sanitize_inline;
use serde_json::Value;

use super::{
    error::LoginError,
    global_info,
    registry_join,
};

/// Drive the registry's web-based login: probe `-/v1/login`, print any
/// `npm-notice` headers it returned, then poll the returned `doneUrl` for the
/// granted token while offering to open the login URL in a browser.
pub(super) async fn web_login<Sys, Reporter>(
    http_client: &ThrottledClient,
    registry: &str,
    fetch_options: &WebAuthFetchOptions,
) -> Result<String, WebLoginFlowError>
where
    Sys: Clock + Sleep + WebAuthFetch + StdinIsTty + StdoutIsTty + EnterKeyListener + OpenUrl,
    Reporter: self::Reporter,
{
    let login_url = registry_join(registry, "-/v1/login")
        .map_err(|error| WebLoginFlowError::Transport { reason: error.to_string() })?;
    let response = web_login_post(http_client, &login_url).await?;
    if !response.ok {
        let text = redact_and_sanitize(&response.body);
        return Err(WebLoginFlowError::Http { status: response.status, text });
    }

    let json = serde_json::from_str::<Value>(&response.body).unwrap_or(Value::Null);
    let read = |field: &str| {
        json.get(field)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let (Some(auth_url), Some(done_url)) = (read("loginUrl"), read("doneUrl")) else {
        return Err(WebLoginFlowError::InvalidResponse);
    };

    // A legitimate login / done URL is a plain URL; a control character (a
    // terminal escape, CR, or LF) is never valid in one and signals a malicious
    // or compromised registry trying to spoof the terminal. Reject the login so
    // the user learns the registry misbehaved, rather than sanitizing the URL and
    // authenticating against it anyway.
    if auth_url.contains(char::is_control) || done_url.contains(char::is_control) {
        return Err(WebLoginFlowError::UnsafeUrl);
    }

    report_notices::<Reporter>(&response.notices);

    // A non-TTY stdout (a CI log, a pipe) cannot render the QR code block, so
    // print the URL on its own.
    let auth_url_message = if Sys::stdout_is_tty() {
        format_auth_url_message::<Reporter>(&auth_url).to_string()
    } else {
        AuthUrlMessage::UrlOnly { auth_url: &auth_url }.to_string()
    };
    global_info::<Reporter>(auth_url_message);

    let poll = poll_for_web_auth_token::<Sys>(WebAuthTokenPollParams {
        done_url,
        fetch_options: fetch_options.clone(),
        timeout_ms: None,
    });
    prompt_browser_open::<Sys, Reporter, WebAuthTimeoutError, _>(&auth_url, poll)
        .await
        .map_err(WebLoginFlowError::Timeout)
}

/// Send the `POST -/v1/login` web-login probe and materialize its response.
async fn web_login_post(
    http_client: &ThrottledClient,
    login_url: &str,
) -> Result<HttpResponse, WebLoginFlowError> {
    let guard = http_client
        .acquire_for_url(login_url)
        .await
        .map_err(|error| WebLoginFlowError::Transport {
            reason: pnpm_network::walk_reqwest_chain(&pnpm_network::redact_request_error(error)),
        })?;
    let response = guard
        .post(login_url)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("npm-auth-type", "web")
        .body("{}")
        .send()
        .await
        .map_err(|error| WebLoginFlowError::Transport {
            reason: pnpm_network::walk_reqwest_chain(&pnpm_network::redact_request_error(error)),
        })?;
    let ok = response.status().is_success();
    let status = response.status().as_u16();
    // The headers must be read before `text()` consumes the response.
    // Non-UTF-8 bytes are decoded lossily so a malformed notice cannot
    // fail the login.
    let notices = response
        .headers()
        .get_all("npm-notice")
        .iter()
        .map(reqwest::header::HeaderValue::as_bytes)
        .map(String::from_utf8_lossy)
        .map(std::borrow::Cow::into_owned)
        .collect();
    let body = response.text().await.unwrap_or_default();
    Ok(HttpResponse { ok, status, body, notices })
}

/// Print the `npm-notice` values of the probe response in the order received.
/// The text is registry-controlled, so control and formatting characters are
/// removed first. A notice that is empty afterwards is skipped. A notice never
/// fails the login.
fn report_notices<Reporter: self::Reporter>(notices: &[String]) {
    for notice in notices {
        let sanitized = sanitize_inline(notice);
        if !sanitized.is_empty() {
            global_info::<Reporter>(sanitized.into_owned());
        }
    }
}

/// A materialized registry response, the fields [`web_login`] and
/// `add_user` read after the request completes.
struct HttpResponse {
    ok: bool,
    status: u16,
    body: String,
    /// The `npm-notice` header values, in the order received.
    notices: Vec<String>,
}

/// Failure surface of the web-based login flow. Internal to this module: the
/// caller either falls back to classic login (on [`Http`](Self::Http) 404/405)
/// or maps the rest into a [`LoginError`] via [`From`].
pub(super) enum WebLoginFlowError {
    /// The web-login probe returned a non-success status.
    Http { status: u16, text: String },
    /// The probe succeeded but the body lacked a usable `loginUrl` / `doneUrl`.
    InvalidResponse,
    /// A `loginUrl` / `doneUrl` carried control characters (a terminal-spoofing
    /// attempt) so the login is rejected rather than used.
    UnsafeUrl,
    /// The token poll exceeded its budget.
    Timeout(WebAuthTimeoutError),
    /// The probe request never produced a response.
    Transport { reason: String },
}

impl From<WebLoginFlowError> for LoginError {
    fn from(error: WebLoginFlowError) -> Self {
        match error {
            WebLoginFlowError::Http { status, text } => LoginError::WebLoginFailed { status, text },
            WebLoginFlowError::InvalidResponse => LoginError::InvalidResponse,
            WebLoginFlowError::UnsafeUrl => LoginError::UnsafeLoginUrl,
            WebLoginFlowError::Timeout(timeout) => LoginError::WebAuthTimeout(timeout),
            WebLoginFlowError::Transport { reason } => LoginError::Request { reason },
        }
    }
}
