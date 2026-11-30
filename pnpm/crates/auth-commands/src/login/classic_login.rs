use std::future::Future;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_network::{
    ThrottledClient,
    UNPRIORITIZED,
    encode_uri_component,
    redact_and_sanitize,
};
use pnpm_network_web_auth::{
    Clock,
    EnterKeyListener,
    OpenUrl,
    OtpChallenge,
    OtpError,
    PromptError,
    PromptOtp,
    Sleep,
    StdinIsTty,
    StdoutIsTty,
    SyntheticOtpError,
    WebAuthFetch,
    WebAuthFetchOptions,
    with_otp_handling,
};
use pnpm_reporter::Reporter;
use serde_json::{
    Value,
    json,
};

use super::{
    error::LoginError,
    global_info,
    prompt::{
        Masking,
        PromptInput,
        PromptPassword,
        prompt_line,
    },
    registry_join,
};

/// Prompt for username / password / email and register the user through
/// `PUT -/user/org.couchdb.user:<name>`, satisfying an OTP challenge if the
/// registry raises one.
///
/// Fails with [`LoginError::NonInteractive`] when either stdin or stdout is
/// not a terminal: unlike the web-based flow (which only prints a URL and
/// polls) the credential prompts need one.
pub(super) async fn classic_login<Sys, Reporter>(
    http_client: &ThrottledClient,
    registry: &str,
    fetch_options: WebAuthFetchOptions,
) -> Result<String, LoginError>
where
    Sys: Clock
        + Sleep
        + WebAuthFetch
        + StdinIsTty
        + StdoutIsTty
        + EnterKeyListener
        + OpenUrl
        + PromptOtp
        + PromptInput
        + PromptPassword
        + 'static,
    Reporter: self::Reporter,
{
    if !Sys::stdin_is_tty() || !Sys::stdout_is_tty() {
        return Err(LoginError::NonInteractive);
    }

    let username = read_credential(prompt_line::<Sys>("Username:", Masking::Visible)).await?;
    let password = read_credential(prompt_line::<Sys>("Password:", Masking::Masked)).await?;
    let email =
        read_credential(prompt_line::<Sys>("Email (this IS public):", Masking::Visible)).await?;

    if username.is_empty() || password.is_empty() || email.is_empty() {
        return Err(LoginError::MissingCredentials);
    }

    let credentials = Credentials { username: &username, password: &password, email: &email };
    let token = with_otp_handling::<Sys, Reporter, String, ClassicLoginOpError, _, _>(
        fetch_options,
        // A plain `FnMut` returning an `async move` block: the future is a
        // concrete type carrying only `Copy` borrows and the by-value OTP, so
        // it borrows nothing from the closure; see `with_otp_handling`'s
        // `Operation` bound.
        move |otp: Option<String>| async move {
            add_user(http_client, registry, credentials, otp.as_deref()).await
                .map_err(add_user_error_to_op::<Reporter>)
        },
    )
    .await
    .map_err(LoginError::ClassicLogin)?;

    global_info::<Reporter>(format!("Logged in as {username}"));

    Ok(token)
}

/// Await a credential prompt, mapping an aborted prompt to
/// [`LoginError::Canceled`] and any other failure to [`LoginError::Prompt`].
async fn read_credential(
    prompt: impl Future<Output = Result<String, PromptError>>,
) -> Result<String, LoginError> {
    match prompt.await {
        Ok(value) => Ok(value),
        Err(PromptError::Cancelled) => Err(LoginError::Canceled),
        Err(error) => Err(LoginError::Prompt { reason: error.to_string() }),
    }
}

/// The user-supplied login credentials that [`add_user`] submits. Bundling the
/// three same-typed `&str` values behind named fields keeps them from being
/// transposed at the call site.
#[derive(Clone, Copy)]
struct Credentials<'a> {
    username: &'a str,
    password: &'a str,
    email: &'a str,
}

/// Register a user via `PUT -/user/org.couchdb.user:<name>`, returning the
/// granted token. The credentials also go in a `Basic` `Authorization` header,
/// which registries such as verdaccio require to log in an existing user.
/// `otp` populates the `npm-otp` header on the retry pass.
async fn add_user(
    http_client: &ThrottledClient,
    registry: &str,
    credentials: Credentials<'_>,
    otp: Option<&str>,
) -> Result<String, AddUserError> {
    let url = registry_join(
        registry,
        &format!("-/user/org.couchdb.user:{}", encode_uri_component(credentials.username)),
    )
    .map_err(|error| AddUserError::Transport { reason: error.to_string() })?;

    let guard = http_client
        .acquire_for_url_without_redirects_with_priority(&url, UNPRIORITIZED)
        .await
        .map_err(|error| AddUserError::Transport {
            reason: pnpm_network::walk_reqwest_chain(&pnpm_network::redact_request_error(error)),
        })?;
    let mut request = guard
        .put(&url)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("npm-auth-type", "web")
        .basic_auth(credentials.username, Some(credentials.password))
        .body(add_user_document(&credentials));
    if let Some(otp) = otp {
        request = request.header("npm-otp", otp);
    }

    let response = request
        .send()
        .await
        .map_err(|error| AddUserError::Transport {
            reason: pnpm_network::walk_reqwest_chain(&pnpm_network::redact_request_error(error)),
        })?;
    let ok = response.status().is_success();
    let status = response.status().as_u16();
    let www_authenticate = joined_www_authenticate(&response);
    let text = response.text().await.unwrap_or_default();

    if !ok {
        return Err(AddUserError::Http { status, text, www_authenticate });
    }

    token_from_response(&text)
}

fn add_user_document(credentials: &Credentials<'_>) -> String {
    let Credentials { username, password, email } = *credentials;
    let document = json!({
        "_id": format!("org.couchdb.user:{username}"),
        "name": username,
        "password": password,
        "email": email,
        "type": "user",
    });
    serde_json::to_string(&document).expect("serialize addUser document")
}

/// Join every `WWW-Authenticate` header the way the Fetch `Headers.get`
/// pnpm relies on does, so an `otp` challenge that isn't the first of
/// several challenge headers is still detected.
fn joined_www_authenticate(response: &reqwest::Response) -> Option<String> {
    let joined = response
        .headers()
        .get_all(reqwest::header::WWW_AUTHENTICATE)
        .iter()
        .map(reqwest::header::HeaderValue::to_str)
        .filter_map(Result::ok)
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn token_from_response(text: &str) -> Result<String, AddUserError> {
    match serde_json::from_str::<Value>(text) {
        Ok(parsed) => match parsed.get("token").and_then(Value::as_str) {
            Some(token) if !token.is_empty() => Ok(token.to_owned()),
            _ => Err(AddUserError::NoToken),
        },
        Err(_) => Err(AddUserError::NoToken),
    }
}

/// Classify an [`add_user`] failure for [`with_otp_handling`]: a `401` that
/// advertises `otp` in `WWW-Authenticate` becomes an OTP challenge (its body
/// parsed for `authUrl` / `doneUrl`), everything else a terminal error.
fn add_user_error_to_op<Reporter: self::Reporter>(error: AddUserError) -> ClassicLoginOpError {
    match error {
        // Mirrors pnpm's `err.responseHeaders.get('www-authenticate')?.includes('otp')`.
        AddUserError::Http { status, text, www_authenticate }
            if status == 401
                && www_authenticate
                    .as_deref()
                    .is_some_and(|value| value.contains("otp")) =>
        {
            let json = serde_json::from_str::<Value>(&text).ok();
            let challenge = SyntheticOtpError::from_unknown_body::<Reporter>(json.as_ref())
                .as_otp_challenge()
                .expect("SyntheticOtpError is always an OTP challenge");
            ClassicLoginOpError::Otp { challenge }
        }
        AddUserError::Http { status, text, .. } => {
            ClassicLoginOpError::Failed { status, text: redact_and_sanitize(&text) }
        }
        AddUserError::NoToken => ClassicLoginOpError::NoToken,
        AddUserError::Transport { reason } => ClassicLoginOpError::Transport { reason },
    }
}

/// Failure surface of [`add_user`]. Internal to this module: mapped into a
/// [`ClassicLoginOpError`] for [`with_otp_handling`].
enum AddUserError {
    /// The registry returned a non-success status.
    Http { status: u16, text: String, www_authenticate: Option<String> },
    /// The registry accepted the request but returned no token.
    NoToken,
    /// The request never produced a response.
    Transport { reason: String },
}

/// The error the classic-login operation hands to [`with_otp_handling`]. The
/// [`Otp`](Self::Otp) arm is the only challenge it acts on; the rest are
/// terminal and surface (transparently) as the login result's error, carrying
/// pnpm's stable codes.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum ClassicLoginOpError {
    #[display("The registry requires a one-time password to complete the login")]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_LOGIN_OTP_REQUIRED))]
    Otp {
        #[error(not(source))]
        challenge: OtpChallenge,
    },

    #[display("Login failed (HTTP {status}): {text}")]
    #[diagnostic(code(ERR_PNPM_LOGIN_FAILED))]
    Failed { status: u16, text: String },

    #[display("The registry did not return an authentication token")]
    #[diagnostic(code(ERR_PNPM_LOGIN_NO_TOKEN))]
    NoToken,

    #[display("The login request failed: {reason}")]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_LOGIN_REQUEST_FAILED))]
    Transport {
        #[error(not(source))]
        reason: String,
    },
}

impl OtpError for ClassicLoginOpError {
    fn as_otp_challenge(&self) -> Option<OtpChallenge> {
        match self {
            ClassicLoginOpError::Otp { challenge } => Some(challenge.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
