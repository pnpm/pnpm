//! `pnpm login` / `pnpm adduser` authenticates with an npm registry and
//! records the granted token in `auth.ini`.
//!
//! The command first tries the registry's web-based login (`POST -/v1/login`)
//! and, when the registry doesn't support it (HTTP 404 / 405), falls back to
//! classic username / password / email authentication (`PUT
//! -/user/org.couchdb.user:<name>`). Either path may raise a two-factor (OTP)
//! challenge, which is satisfied through [`pnpm_network_web_auth`], a
//! browser round-trip when the registry offers web auth, or a prompted
//! one-time password otherwise.
//!
//! # Dependency-injection seam
//!
//! pnpm injects every side effect the flow touches as a bag of closures on a
//! `context` object. This port threads them through the project's capability
//! seam instead, composed on the single `Sys` type parameter. The registry
//! requests go over the shared [`ThrottledClient`] (a real fixture
//! (`mockito`) in tests) so only the effects a fixture can't stage portably
//! sit behind the `Sys` seam. See the "Dependency injection for tests" section
//! of `pnpm/CODE_STYLE_GUIDE.md`.

pub use classic_login::ClassicLoginOpError;
pub use error::LoginError;
pub use host::Host;
pub use prompt::{
    PromptInput,
    PromptPassword,
};

use std::{
    io,
    path::Path,
};

use pnpm_config::{
    is_json_auth_scope,
    validate_json_auth_registry,
};
use pnpm_network::{
    ThrottledClient,
    nerf_dart,
    redact_and_sanitize,
};
use pnpm_network_web_auth::{
    Clock,
    EnterKeyListener,
    OpenUrl,
    PromptOtp,
    Sleep,
    StdinIsTty,
    StdoutIsTty,
    WebAuthFetch,
    WebAuthFetchOptions,
    WebAuthRetryOptions,
};
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use pnpm_workspace_manifest_writer::{
    ManifestEdit,
    edit_manifest_field,
};

use crate::{
    config_yaml::{
        self,
        GLOBAL_CONFIG_YAML_FILENAME,
    },
    ini::IniSettings,
    logout::{
        DEFAULT_REGISTRY,
        FsReadToString,
        FsRemove,
        FsWrite,
    },
    registry_url::normalize_registry_url,
};

mod cargo_credentials;
mod classic_login;
mod error;
mod host;
mod prompt;
mod web_login;

use cargo_credentials::{
    is_valid_registry_name,
    record_cargo_login,
};
use classic_login::classic_login;
use web_login::{
    WebLoginFlowError,
    web_login,
};

/// The retry / timeout knobs [`login`] passes to the web-auth flow, from
/// pnpm's `fetchRetries` / `fetchTimeout` config.
pub struct FetchKnobs {
    pub retries: u32,
    pub retry_factor: u32,
    pub retry_mintimeout: u64,
    pub retry_maxtimeout: u64,
    pub timeout: u64,
}

/// A `--cargo-registry` request: also record the token in Cargo's
/// `credentials.toml` under the table `registry` maps to.
pub struct CargoLogin<'a> {
    pub registry: &'a str,
    /// `CARGO_HOME` (or `<home>/.cargo`), where `credentials.toml` lives.
    pub home: &'a Path,
}

/// Inputs to [`login`].
pub struct LoginOptions<'a> {
    /// The `--registry` value; `None` falls back to [`DEFAULT_REGISTRY`].
    pub registry: Option<&'a str>,
    /// The scope to key the token to; a scope-to-registry mapping is
    /// recorded alongside it. `None` records an unscoped token.
    pub scope: Option<&'a str>,
    /// pnpm's `configDir`, holding `auth.ini` and the global `config.yaml`.
    pub config_dir: &'a Path,
    /// The `--cargo-registry` request, if any. `None` leaves Cargo's
    /// credential files untouched.
    pub cargo: Option<CargoLogin<'a>>,
    pub fetch: FetchKnobs,
}

/// The full capability set [`login`] requires from its host. The blanket impl
/// covers every type that implements all of them, so the production [`Host`]
/// and the test fakes satisfy it automatically. Bundling the bound lets a
/// caller that re-dispatches into [`login`] (the CLI adapter) name one trait
/// instead of restating the list.
pub trait LoginHost:
    Clock
    + Sleep
    + WebAuthFetch
    + StdinIsTty
    + StdoutIsTty
    + EnterKeyListener
    + OpenUrl
    + PromptOtp
    + PromptInput
    + PromptPassword
    + FsReadToString
    + FsRemove
    + FsWrite
    + 'static
{
}

impl<Sys> LoginHost for Sys where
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
        + FsReadToString
        + FsRemove
        + FsWrite
        + 'static
{
}

/// Log in to `registry`, persist the granted token in `auth.ini`, and return the `Logged in on <registry>` success line.
///
/// Tries web-based login first, falling back to classic
/// username / password / email login when the registry answers the web-login
/// probe with HTTP 404 or 405. Either path may satisfy a two-factor challenge
/// before returning.
///
/// The web-based flow runs without an interactive terminal; it prints the
/// authentication URL and polls the registry until the browser approval
/// completes. Only the classic flow's credential prompts require a TTY.
pub async fn login<Sys, Reporter>(
    http_client: &ThrottledClient,
    opts: LoginOptions<'_>,
) -> Result<String, LoginError>
where
    Sys: LoginHost,
    Reporter: self::Reporter,
{
    let registry = normalize_registry_url(opts.registry.unwrap_or(DEFAULT_REGISTRY));
    // Before the network, not after: a value the reader would refuse must not
    // cost the user a round-trip, and must never be written. A `registries`
    // route holding one fails to load for every later command.
    let registry = validate_json_auth_registry(&registry)
        .map_err(|reason| LoginError::UnrecordableLogin { reason })?;
    if let Some(scope) = normalize_scope(opts.scope)
        && !is_json_auth_scope(&scope)
    {
        return Err(LoginError::UnrecordableLogin {
            reason: format!(r#"the scope {scope:?} is not a package scope like "@org""#),
        });
    }

    if let Some(cargo) = &opts.cargo
        && !is_valid_registry_name(cargo.registry)
    {
        return Err(LoginError::InvalidCargoRegistryName { name: cargo.registry.to_string() });
    }

    let fetch_options = WebAuthFetchOptions {
        timeout: Some(opts.fetch.timeout),
        retry: Some(WebAuthRetryOptions {
            factor: Some(f64::from(opts.fetch.retry_factor)),
            max_timeout: Some(opts.fetch.retry_maxtimeout),
            min_timeout: Some(opts.fetch.retry_mintimeout),
            randomize: None,
            retries: Some(opts.fetch.retries),
        }),
    };

    let token = match web_login::<Sys, Reporter>(http_client, &registry, &fetch_options).await {
        Ok(token) => token,
        // Only a genuine web-login HTTP 404 / 405 means "web login unsupported";
        // every other failure (invalid response, poll timeout, transport) is
        // fatal and propagates.
        Err(WebLoginFlowError::Http { status, .. }) if status == 404 || status == 405 => {
            classic_login::<Sys, Reporter>(http_client, &registry, fetch_options).await?
        }
        Err(error) => return Err(error.into()),
    };

    persist_login::<Sys>(&opts, &registry, &token)?;

    // A registry from an untrusted `.npmrc` / `--registry` can embed
    // `user:pass@` credentials or terminal escape sequences, so redact and
    // sanitize before it reaches stdout. Matches `pnpm logout` / `ping`.
    Ok(format!("Logged in on {}", redact_and_sanitize(&registry)))
}

/// Normalize a scope value the way pnpm does: trim it, treat an empty
/// string or a bare `@` as "no scope", and prefix a missing leading `@`.
fn normalize_scope(scope: Option<&str>) -> Option<String> {
    let trimmed = scope?.trim();
    if trimmed.is_empty() || trimmed == "@" {
        return None;
    }
    Some(if trimmed.starts_with('@') { trimmed.to_owned() } else { format!("@{trimmed}") })
}

/// Record the granted `token` in `auth.ini` / `config.yaml`, and in Cargo's
/// credential file when `--cargo-registry` was given. The pnpm-side files are
/// snapshotted first so a failed Cargo write restores them: a failed login
/// leaves no half-applied state. A file a concurrent command saved after the
/// login is left alone (see [`restore_unless_changed`]).
fn persist_login<Sys: LoginHost>(
    opts: &LoginOptions<'_>,
    registry: &str,
    token: &str,
) -> Result<(), LoginError> {
    let auth_ini_path = opts.config_dir.join("auth.ini");
    let config_path = opts.config_dir.join(GLOBAL_CONFIG_YAML_FILENAME);
    // Only a missing file snapshots as absent; any other read error aborts
    // before any file is changed, so a transient failure cannot be rolled
    // back as an empty file.
    let prior_auth_ini = read_snapshot::<Sys>(&auth_ini_path)
        .map_err(|error| LoginError::ReadAuthIni { path: auth_ini_path.clone(), error })?;
    let prior_config_yaml = read_snapshot::<Sys>(&config_path)
        .map_err(|error| LoginError::ReadConfigYaml { path: config_path.clone(), error })?;
    let config_written = record_login::<Sys>(opts, registry, token)?;
    // What the login left on disk, to tell our own writes apart from a
    // concurrent command's during the rollback.
    let applied_auth_ini = read_snapshot::<Sys>(&auth_ini_path);
    let applied_config_yaml = read_snapshot::<Sys>(&config_path);
    if let Some(cargo) = &opts.cargo
        && let Err(error) = record_cargo_login::<Sys>(Some(cargo.home), cargo.registry, token)
    {
        let mut rollback_failures = Vec::new();
        if let Err(restore_error) =
            restore_unless_changed::<Sys>(&auth_ini_path, prior_auth_ini, applied_auth_ini)
        {
            rollback_failures.push(format!("{}: {restore_error}", auth_ini_path.display()));
        }
        if config_written
            && let Err(restore_error) =
                restore_unless_changed::<Sys>(&config_path, prior_config_yaml, applied_config_yaml)
        {
            rollback_failures.push(format!("{}: {restore_error}", config_path.display()));
        }
        return Err(if rollback_failures.is_empty() {
            error
        } else {
            LoginError::LoginRollbackFailed {
                cargo_error: Box::new(error),
                rollback: rollback_failures.join("; "),
            }
        });
    }
    Ok(())
}

/// The file's contents, or `None` when it does not exist. Any other read
/// error is propagated.
fn read_snapshot<Sys: FsReadToString>(path: &Path) -> io::Result<Option<String>> {
    match Sys::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Restore `prior` contents, removing the file when it did not exist before
/// login so a failed Cargo write leaves no empty credential file behind. A
/// `NotFound` on the removal only means the file is already gone.
fn restore<Sys: FsWrite + FsRemove>(path: &Path, prior: Option<String>) -> io::Result<()> {
    match prior {
        Some(text) => Sys::write(path, text.as_bytes()),
        None => Sys::remove(path)
            .or_else(
                |error| {
                    if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }
                },
            ),
    }
}

/// Roll `path` back to `prior`, but only while it still holds `applied`, the
/// state this login wrote: a concurrent command may have saved newer contents
/// between the login and the failed Cargo write, and restoring over them
/// would erase that write. When `applied` could not be read, restore anyway:
/// a half-applied login is still worse than a redundant overwrite.
fn restore_unless_changed<Sys>(
    path: &Path,
    prior: Option<String>,
    applied: io::Result<Option<String>>,
) -> io::Result<()>
where
    Sys: FsReadToString + FsWrite + FsRemove,
{
    let applied = match applied {
        Ok(applied) => applied,
        Err(_) => return restore::<Sys>(path, prior),
    };
    if read_snapshot::<Sys>(path)? == applied {
        return restore::<Sys>(path, prior);
    }
    Ok(())
}

/// Record the granted `token` in `auth.ini`, and bring the global
/// `config.yaml` in line with it (see [`config_yaml::login_fields`]).
///
/// Both files are read and edited before either is written, and `auth.ini` is
/// restored when the `config.yaml` write fails, so a failed login leaves no
/// token behind.
fn record_login<Sys: FsReadToString + FsWrite>(
    opts: &LoginOptions<'_>,
    registry: &str,
    token: &str,
) -> Result<bool, LoginError> {
    let scope = normalize_scope(opts.scope);
    let auth_ini_path = opts.config_dir.join("auth.ini");
    let (original_auth_ini, auth_ini) =
        auth_ini_with_token::<Sys>(&auth_ini_path, registry, scope.as_deref(), token)?;
    let config_path = opts.config_dir.join(GLOBAL_CONFIG_YAML_FILENAME);
    let config_yaml = config_yaml_after_login::<Sys>(&config_path, registry, scope.as_deref())?;

    Sys::write(&auth_ini_path, auth_ini.as_bytes())
        .map_err(|error| LoginError::WriteAuthIni { path: auth_ini_path.clone(), error })?;
    let Some(text) = config_yaml else {
        return Ok(false);
    };
    Sys::write(&config_path, text.as_bytes())
        .map_err(|error| {
            // Best effort: the error the user needs is the `config.yaml` one.
            let _ = Sys::write(&auth_ini_path, original_auth_ini.as_bytes());
            LoginError::WriteConfigYaml { path: config_path, error }
        })?;
    Ok(true)
}

/// `auth.ini` as read (empty when missing), and with the `//host/:_authToken` key, or `//host/:<scope>:_authToken`
/// for a scoped login, set to `token`.
fn auth_ini_with_token<Sys: FsReadToString>(
    path: &Path,
    registry: &str,
    scope: Option<&str>,
    token: &str,
) -> Result<(String, String), LoginError> {
    let original = match Sys::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(LoginError::ReadAuthIni { path: path.to_path_buf(), error }),
    };
    let mut settings = IniSettings::parse(&original);
    let registry_key = nerf_dart(registry);
    let token_key = match scope {
        Some(scope) => format!("{registry_key}:{scope}:_authToken"),
        None => format!("{registry_key}:_authToken"),
    };
    settings.set(&token_key, token);
    let updated = settings.serialize();
    Ok((original, updated))
}

/// The global `config.yaml` after a login, or `None` when the login leaves it
/// as it is.
fn config_yaml_after_login<Sys: FsReadToString>(
    path: &Path,
    registry: &str,
    scope: Option<&str>,
) -> Result<Option<String>, LoginError> {
    let original = read_config_yaml::<Sys>(path)?;
    let fields = config_yaml::login_fields(original.as_deref(), registry, scope)
        .map_err(LoginError::ParseConfigYaml)?;

    let mut document = original.clone();
    for (key, value) in fields {
        match edit_manifest_field(document.as_deref(), key, &value)
            .map_err(LoginError::EditConfigYaml)?
        {
            ManifestEdit::Write(text) => document = Some(text),
            ManifestEdit::Unchanged => {}
            // Blank rather than delete, as `pnpm logout` does.
            ManifestEdit::Remove => document = Some(String::new()),
        }
    }
    Ok(document.filter(|text| Some(text) != original.as_ref()))
}

/// Read the global `config.yaml`, treating a missing file as absent. Any
/// other read error propagates.
fn read_config_yaml<Sys: FsReadToString>(path: &Path) -> Result<Option<String>, LoginError> {
    match Sys::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(LoginError::ReadConfigYaml { path: path.to_path_buf(), error }),
    }
}

/// Resolve `path` against the registry the way `new URL(path, registry)` does.
fn registry_join(registry: &str, path: &str) -> Result<String, url::ParseError> {
    url::Url::parse(registry)?.join(path).map(String::from)
}

fn global_info<Reporter: self::Reporter>(message: String) {
    Reporter::emit(&LogEvent::Global(GlobalLog { level: LogLevel::Info, message }));
}

#[cfg(test)]
mod support;
#[cfg(test)]
mod test_cargo_persist;
#[cfg(test)]
mod test_classic_login;
#[cfg(test)]
mod test_non_interactive;
#[cfg(test)]
mod test_web_login;
#[cfg(test)]
mod test_web_login_errors;
#[cfg(test)]
mod test_web_login_scope;
