use std::{
    io,
    path::PathBuf,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_network_web_auth::{
    WebAuthTimeoutError,
    WithOtpError,
};
use pnpm_workspace_manifest_writer::EditManifestFieldError;

use super::classic_login::ClassicLoginOpError;
use crate::config_yaml::ParseConfigYamlError;

/// Errors surfaced by [`super::login`]. The user-facing variants carry pnpm's
/// stable error codes and messages verbatim; the classic-login and web-auth
/// arms surface their inner diagnostics transparently.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum LoginError {
    #[display("The login command requires an interactive terminal")]
    #[diagnostic(code(ERR_PNPM_LOGIN_NON_INTERACTIVE))]
    NonInteractive,

    #[display("The registry returned an invalid response for web-based login")]
    #[diagnostic(code(ERR_PNPM_LOGIN_INVALID_RESPONSE))]
    InvalidResponse,

    #[display(
        "The registry returned an authentication URL containing control characters and was \
         rejected as a possible terminal-spoofing attempt"
    )]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_LOGIN_UNSAFE_URL))]
    UnsafeLoginUrl,

    #[display("Username, password, and email are all required")]
    #[diagnostic(code(ERR_PNPM_LOGIN_MISSING_CREDENTIALS))]
    MissingCredentials,

    #[display("Login canceled")]
    #[diagnostic(code(ERR_PNPM_LOGIN_CANCELED))]
    Canceled,

    #[display("Web-based login failed (HTTP {status}): {text}")]
    #[diagnostic(code(ERR_PNPM_WEB_LOGIN_FAILED))]
    WebLoginFailed { status: u16, text: String },

    #[diagnostic(transparent)]
    ClassicLogin(WithOtpError<ClassicLoginOpError>),

    #[diagnostic(transparent)]
    WebAuthTimeout(WebAuthTimeoutError),

    #[display("The login request failed: {reason}")]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_LOGIN_REQUEST_FAILED))]
    Request {
        #[error(not(source))]
        reason: String,
    },

    #[display("Failed to read the login prompt: {reason}")]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_LOGIN_PROMPT_FAILED))]
    Prompt {
        #[error(not(source))]
        reason: String,
    },

    #[display("Failed to read auth.ini at {}: {error}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_READ_AUTH_INI))]
    ReadAuthIni {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to write auth.ini at {}: {error}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_WRITE_AUTH_INI))]
    WriteAuthIni {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to read the global config file at {}: {error}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_READ_CONFIG_YAML))]
    ReadConfigYaml {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to write the global config file at {}: {error}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_WRITE_CONFIG_YAML))]
    WriteConfigYaml {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Cannot record a login for this registry: {reason}")]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_UNRECORDABLE_LOGIN))]
    UnrecordableLogin {
        #[error(not(source))]
        reason: String,
    },

    #[display("Could not determine Cargo's home directory to locate credentials.toml")]
    #[diagnostic(code(ERR_PNPM_NO_CARGO_HOME))]
    NoCargoHome,

    #[display("Invalid Cargo registry name {name:?}: use letters, digits, `-` and `_` only")]
    #[diagnostic(code(ERR_PNPM_INVALID_CARGO_REGISTRY_NAME))]
    InvalidCargoRegistryName {
        #[error(not(source))]
        name: String,
    },

    #[display("Failed to read Cargo credentials at {}: {error}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_READ_CARGO_CREDENTIALS))]
    ReadCargoCredentials {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to write Cargo credentials at {}: {error}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_WRITE_CARGO_CREDENTIALS))]
    WriteCargoCredentials {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to lock Cargo credentials at {}: {error}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_LOCK_CARGO_CREDENTIALS))]
    LockCargoCredentials {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Cargo credentials at {} are not valid TOML: {reason}", path.display())]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_INVALID_CARGO_CREDENTIALS))]
    InvalidCargoCredentials {
        path: PathBuf,
        #[error(not(source))]
        reason: String,
    },

    #[display(
        "The credential write failed ({write_error}), and rolling the previous credentials \
         back after it failed too: {rollback}"
    )]
    #[diagnostic(code(ERR_PNPM_AUTH_COMMANDS_LOGIN_ROLLBACK_FAILED))]
    LoginRollbackFailed {
        #[error(not(source))]
        write_error: Box<LoginError>,
        #[error(not(source))]
        rollback: String,
    },

    #[diagnostic(transparent)]
    ParseConfigYaml(ParseConfigYamlError),

    #[diagnostic(transparent)]
    EditConfigYaml(EditManifestFieldError),
}
