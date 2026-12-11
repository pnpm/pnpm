//! `pnpm login` / `pnpm adduser`: authenticate with an npm registry
//! and record the token in `auth.ini`. The command logic lives in
//! `pnpm-auth-commands`; this module is the thin CLI adapter that resolves
//! config into [`LoginOptions`].

use crate::cli_args::registry_client::build_registry_client;
use clap::Args;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_auth_commands::login::{
    CargoLogin,
    FetchKnobs,
    Host as AuthHost,
    LoginHost,
    LoginOptions,
    login,
};
use pnpm_config::Config;
use pnpm_reporter::Reporter;
use std::path::Path;

/// Log in to an npm registry.
#[derive(Debug, Args)]
pub struct LoginArgs {
    /// The registry to log in to.
    #[clap(long)]
    pub registry: Option<String>,

    /// Associate the login token with a package scope and record the
    /// scope-to-registry mapping.
    #[clap(long)]
    pub scope: Option<String>,

    /// Also record the token in Cargo's `credentials.toml` under the table
    /// this registry name maps to (`crates-io` uses `[registry]`, any other
    /// name `[registries.<name>]`).
    #[clap(long)]
    pub cargo_registry: Option<String>,
}

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum LoginCliError {
    /// pacquet-specific guard: pnpm always resolves a `configDir`, but
    /// pacquet leaves [`Config::config_dir`] `None` when no home directory
    /// can be located, and `login` has nowhere to record the token without it.
    #[display("Could not determine the pnpm config directory to locate auth.ini")]
    #[diagnostic(code(ERR_PNPM_NO_CONFIG_DIR))]
    NoConfigDir,

    /// pacquet-specific guard: `--cargo-registry` records the token in
    /// Cargo's `credentials.toml`, which needs `CARGO_HOME` or a home directory.
    #[display("Could not determine Cargo's home directory to locate credentials.toml")]
    #[diagnostic(code(ERR_PNPM_NO_CARGO_HOME))]
    NoCargoHome,
}

/// `CARGO_HOME`, or `<home>/.cargo` when it is unset, mirroring how the Cargo
/// adapter in `cargo_deps::registry_auth` locates credentials.
fn cargo_home() -> Option<std::path::PathBuf> {
    std::env::var_os("CARGO_HOME")
        .filter(|path| !path.as_os_str().is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| pnpm_config::home_dir().map(|home| home.join(".cargo")))
}

impl LoginArgs {
    pub async fn run<Reporter: self::Reporter>(self, config: &Config) -> miette::Result<()> {
        let cargo_home = if self.cargo_registry.is_some() {
            let cargo_home = cargo_home();
            if cargo_home.is_none() {
                return Err(LoginCliError::NoCargoHome.into());
            }
            cargo_home
        } else {
            None
        };
        let message = self.execute::<AuthHost, Reporter>(config, cargo_home.as_deref()).await?;
        pnpm_diagnostics::println!("{message}");
        Ok(())
    }

    /// The testable core of [`run`](Self::run). Generic over the capability host `Sys` so
    /// a test can drive it with a fake host over a mock registry and assert on
    /// the returned message; [`run`](Self::run) binds the production
    /// [`AuthHost`] and writes that message to stdout.
    async fn execute<Sys, Reporter>(
        &self,
        config: &Config,
        cargo_home: Option<&Path>,
    ) -> miette::Result<String>
    where
        Sys: LoginHost,
        Reporter: self::Reporter,
    {
        let Some(config_dir) = config.config_dir.as_deref() else {
            return Err(LoginCliError::NoConfigDir.into());
        };

        let http_client = build_registry_client(config)?;

        let message = login::<Sys, Reporter>(
            &http_client,
            self.login_options(config, config_dir, cargo_home),
        )
        .await?;
        Ok(message)
    }

    /// Resolve the `--registry` / `--scope` / `--cargo-registry` flags and
    /// `config` into [`LoginOptions`]. Split out from [`run`](Self::run) so the
    /// flag-vs-config resolution is unit-testable without a network client.
    fn login_options<'a>(
        &'a self,
        config: &'a Config,
        config_dir: &'a Path,
        cargo_home: Option<&'a Path>,
    ) -> LoginOptions<'a> {
        LoginOptions {
            // `--registry` wins; otherwise the resolved registry, which already
            // folds in `.npmrc` and the npmjs default.
            registry: self.registry
                .as_deref()
                .or(Some(config.registry.as_str())),
            scope: self.scope.as_deref().or(config.scope.as_deref()),
            config_dir,
            cargo: self.cargo_registry
                .as_deref()
                .zip(cargo_home)
                .map(|(registry, home)| CargoLogin { registry, home }),
            fetch: FetchKnobs {
                retries: config.fetch_retries,
                retry_factor: config.fetch_retry_factor,
                retry_mintimeout: config.fetch_retry_mintimeout,
                retry_maxtimeout: config.fetch_retry_maxtimeout,
                timeout: config.fetch_timeout,
            },
        }
    }
}

#[cfg(test)]
mod tests;
