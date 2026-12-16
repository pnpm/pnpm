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
        FsLockCredentials,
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
    + FsLockCredentials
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
        + FsLockCredentials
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
/// credential file when `--cargo-registry` was given. A failed Cargo write
/// rolls the pnpm-side files back entry by entry (see [`LoginRollback`]) to
/// what the login's edit reads saw: a failed login leaves no half-applied
/// state, and entries a concurrent login wrote in the meantime survive.
fn persist_login<Sys: LoginHost>(
    opts: &LoginOptions<'_>,
    registry: &str,
    token: &str,
) -> Result<(), LoginError> {
    let recorded = record_login::<Sys>(opts, registry, token)?;
    let Some(cargo) = &opts.cargo else {
        return Ok(());
    };
    if let Err(error) = record_cargo_login::<Sys>(Some(cargo.home), cargo.registry, token) {
        let scope = normalize_scope(opts.scope);
        let token_key = auth_ini_token_key(registry, scope.as_deref());
        let rollback =
            LoginRollback { token, token_key: &token_key, registry, scope: scope.as_deref() };
        let auth_ini_path = opts.config_dir.join("auth.ini");
        let config_path = opts.config_dir.join(GLOBAL_CONFIG_YAML_FILENAME);
        let mut rollback_failures = Vec::new();
        if let Err(rollback_error) =
            rollback.auth_ini::<Sys>(&auth_ini_path, recorded.prior_auth_ini.as_deref())
        {
            rollback_failures.push(format!("{}: {rollback_error}", auth_ini_path.display()));
        }
        if !recorded.changed_keys.is_empty()
            && let Err(rollback_error) = rollback.config_yaml::<Sys>(
                &config_path,
                recorded.prior_config_yaml.as_deref(),
                &recorded.changed_keys,
            )
        {
            rollback_failures.push(format!("{}: {rollback_error}", config_path.display()));
        }
        return Err(if rollback_failures.is_empty() {
            error
        } else {
            LoginError::LoginRollbackFailed {
                write_error: Box::new(error),
                rollback: rollback_failures.join("; "),
            }
        });
    }
    Ok(())
}

/// What a failed login rolls back: the token it wrote, the `auth.ini` key it
/// wrote it under, and the registry and scope its `config.yaml` edits belong
/// to.
struct LoginRollback<'a> {
    token: &'a str,
    token_key: &'a str,
    registry: &'a str,
    scope: Option<&'a str>,
}

impl LoginRollback<'_> {
    /// Roll `path`'s `token_key` entry back to what `prior` held, rewriting
    /// only that entry. A concurrent login may have saved its own token for
    /// the same key; when the entry now holds a different token that login's
    /// success is left alone, and the entry is restored only when it still
    /// holds this login's token or has gone missing. A file the login created
    /// goes away entirely when nothing else remains, so a failed Cargo write
    /// leaves no credential file behind.
    fn auth_ini<Sys: FsReadToString + FsWrite + FsRemove>(
        &self,
        path: &Path,
        prior: Option<&str>,
    ) -> io::Result<()> {
        let Some(current) = read_snapshot::<Sys>(path)? else {
            return Ok(());
        };
        let mut settings = IniSettings::parse(&current);
        if !matches!(settings.get(self.token_key), Some(value) if value != self.token) {
            match prior.map(|text| IniSettings::parse(text).get(self.token_key).map(str::to_owned))
            {
                Some(Some(value)) => settings.set(self.token_key, &value),
                Some(None) | None => {
                    settings.remove(self.token_key);
                }
            }
        }
        let restored = settings.serialize();
        if restored.is_empty() && prior.is_none() {
            // The file held only this login's entry, and nothing held it
            // before.
            return remove_ignoring_absent::<Sys>(path);
        }
        if restored == current {
            return Ok(());
        }
        Sys::write(path, restored.as_bytes())
    }

    /// Roll `path`'s login-written `keys` back to what `prior` held, computed
    /// from the document as it stands now so entries a concurrent login saved
    /// survive (see [`config_yaml::rollback_field`]). A file the login created
    /// goes away entirely when nothing else remains.
    fn config_yaml<Sys: FsReadToString + FsWrite + FsRemove>(
        &self,
        path: &Path,
        prior: Option<&str>,
        keys: &[&'static str],
    ) -> io::Result<()> {
        let Some(current) = read_snapshot::<Sys>(path)? else {
            return Ok(());
        };
        let mut document = Some(current);
        let mut changed = false;
        for key in keys {
            let value = config_yaml::rollback_field(
                document.as_deref(),
                prior,
                key,
                self.registry,
                self.scope,
            )
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
            match edit_manifest_field(document.as_deref(), key, &value)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?
            {
                ManifestEdit::Write(text) => {
                    document = Some(text);
                    changed = true;
                }
                // Blank rather than delete, as the login itself does.
                ManifestEdit::Remove => {
                    document = Some(String::new());
                    changed = true;
                }
                ManifestEdit::Unchanged => {}
            }
        }
        if !changed {
            return Ok(());
        }
        let restored = document.unwrap_or_default();
        if restored.is_empty() && prior.is_none() {
            return remove_ignoring_absent::<Sys>(path);
        }
        Sys::write(path, restored.as_bytes())
    }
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

/// Remove `path`, treating an already-gone file as removed.
fn remove_ignoring_absent<Sys: FsRemove>(path: &Path) -> io::Result<()> {
    Sys::remove(path)
        .or_else(|error| if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) })
}

/// What a recorded login changed, for a later Cargo-write failure to roll
/// back: the top-level `config.yaml` keys the login wrote, and each file as
/// its edit read saw it. The rollback restores those contents: anything a
/// concurrent command wrote after the edit read stands in the document the
/// rollback re-reads and survives.
struct RecordedLogin {
    changed_keys: Vec<&'static str>,
    prior_auth_ini: Option<String>,
    prior_config_yaml: Option<String>,
}

/// Record the granted `token` in `auth.ini`, and bring the global
/// `config.yaml` in line with it (see [`config_yaml::login_fields`]).
///
/// Both files are read and edited before either is written, and `auth.ini` is
/// rolled back entry by entry when the `config.yaml` write fails, so a failed
/// login leaves no token behind. Returns what the login changed and what its
/// edits replaced, so a later failure can roll them back.
fn record_login<Sys: FsReadToString + FsWrite + FsRemove>(
    opts: &LoginOptions<'_>,
    registry: &str,
    token: &str,
) -> Result<RecordedLogin, LoginError> {
    let scope = normalize_scope(opts.scope);
    let token_key = auth_ini_token_key(registry, scope.as_deref());
    let auth_ini_path = opts.config_dir.join("auth.ini");
    let (original_auth_ini, auth_ini) =
        auth_ini_with_token::<Sys>(&auth_ini_path, &token_key, token)?;
    let config_path = opts.config_dir.join(GLOBAL_CONFIG_YAML_FILENAME);
    let (original_config_yaml, changed) =
        config_yaml_after_login::<Sys>(&config_path, registry, scope.as_deref())?;

    Sys::write(&auth_ini_path, auth_ini.as_bytes())
        .map_err(|error| LoginError::WriteAuthIni { path: auth_ini_path.clone(), error })?;
    let Some((config_text, changed_keys)) = changed else {
        return Ok(RecordedLogin {
            changed_keys: Vec::new(),
            prior_auth_ini: original_auth_ini,
            prior_config_yaml: original_config_yaml,
        });
    };
    if let Err(error) = Sys::write(&config_path, config_text.as_bytes()) {
        let rollback =
            LoginRollback { token, token_key: &token_key, registry, scope: scope.as_deref() };
        return Err(rollback_auth_ini_failure::<Sys>(
            &rollback,
            &auth_ini_path,
            original_auth_ini.as_deref(),
            LoginError::WriteConfigYaml { path: config_path, error },
        ));
    }
    Ok(RecordedLogin {
        changed_keys,
        prior_auth_ini: original_auth_ini,
        prior_config_yaml: original_config_yaml,
    })
}

/// Rolls the `auth.ini` write back after the `config.yaml` write failed,
/// keeping the `config.yaml` error as the one the user sees.
fn rollback_auth_ini_failure<Sys: FsReadToString + FsWrite + FsRemove>(
    rollback: &LoginRollback<'_>,
    auth_ini_path: &Path,
    prior_auth_ini: Option<&str>,
    write_error: LoginError,
) -> LoginError {
    match rollback.auth_ini::<Sys>(auth_ini_path, prior_auth_ini) {
        Ok(()) => write_error,
        Err(rollback_error) => LoginError::LoginRollbackFailed {
            write_error: Box::new(write_error),
            rollback: rollback_error.to_string(),
        },
    }
}

/// The `auth.ini` key holding the token for `registry` at `scope`:
/// `//host/:_authToken`, or `//host/:<scope>:_authToken` for a scoped login.
fn auth_ini_token_key(registry: &str, scope: Option<&str>) -> String {
    let registry_key = nerf_dart(registry);
    match scope {
        Some(scope) => format!("{registry_key}:{scope}:_authToken"),
        None => format!("{registry_key}:_authToken"),
    }
}

/// `auth.ini` as read (`None` when the file does not exist), and with the
/// token key for the registry set to `token`.
fn auth_ini_with_token<Sys: FsReadToString>(
    path: &Path,
    token_key: &str,
    token: &str,
) -> Result<(Option<String>, String), LoginError> {
    let original = match Sys::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(LoginError::ReadAuthIni { path: path.to_path_buf(), error }),
    };
    let mut settings = IniSettings::parse(original.as_deref().unwrap_or(""));
    settings.set(token_key, token);
    let updated = settings.serialize();
    Ok((original, updated))
}

/// The edited global `config.yaml` document, paired with the top-level keys
/// the login changed.
type ConfigYamlEdit = (String, Vec<&'static str>);

/// The global `config.yaml` as the login's edit read saw it, paired with the
/// top-level keys the login changed and the document it wrote, or `None`
/// when the login leaves it as it is.
fn config_yaml_after_login<Sys: FsReadToString>(
    path: &Path,
    registry: &str,
    scope: Option<&str>,
) -> Result<(Option<String>, Option<ConfigYamlEdit>), LoginError> {
    let original = read_config_yaml::<Sys>(path)?;
    let fields = config_yaml::login_fields(original.as_deref(), registry, scope)
        .map_err(LoginError::ParseConfigYaml)?;

    let mut document = original.clone();
    let mut changed_keys = Vec::new();
    for (key, value) in fields {
        match edit_manifest_field(document.as_deref(), key, &value)
            .map_err(LoginError::EditConfigYaml)?
        {
            ManifestEdit::Write(text) => {
                document = Some(text);
                changed_keys.push(key);
            }
            ManifestEdit::Unchanged => {}
            // Blank rather than delete, as `pnpm logout` does.
            ManifestEdit::Remove => {
                document = Some(String::new());
                changed_keys.push(key);
            }
        }
    }
    let written = document.filter(|text| Some(text) != original.as_ref());
    let changed = written.map(|text| (text, changed_keys));
    Ok((original, changed))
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
