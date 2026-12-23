use super::{
    Config,
    EnvVar,
    EnvVarOs,
    GetCurrentDir,
    GetHomeDir,
    Host,
    LinkProbe,
    LoadWorkspaceYamlError,
    TrustedSettings,
    WorkspaceSettings,
    api::FsReadFile,
    config_env::{
        EmptyEnvValue,
        read_config_env,
        read_pnpm_config_env,
    },
    read_npmrc_file,
};
use crate::npmrc_auth::NpmrcAuth;
use pipe_trait::Pipe;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
};

/// The merged `.npmrc` view, and the same merge restricted to sources
/// outside the repository.
pub(super) struct AuthSources {
    pub(super) npmrc_auth: NpmrcAuth,
    pub(super) trusted_auth: NpmrcAuth,
}

impl AuthSources {
    /// No source read, for a load that needs no registry.
    pub(super) fn none() -> Self {
        Self { npmrc_auth: NpmrcAuth::default(), trusted_auth: NpmrcAuth::default() }
    }
}

fn auth_ini_source<Sys: EnvVar>(global_config_dir: Option<&Path>) -> Option<NpmrcAuth> {
    global_config_dir.and_then(|dir| {
        let path = dir.join("auth.ini");
        npmrc_source::<Host>(&path, |text| parse_trusted_source::<Sys>(text, dir, &path))
    })
}

fn user_auth_source<Sys>(user_npmrc_path: Option<&Path>) -> Option<NpmrcAuth>
where
    Sys: EnvVar + GetHomeDir,
{
    match user_npmrc_path {
        Some(path) => npmrc_source::<Host>(path, |text| {
            // Relative `cafile`/`certfile` entries resolve against
            // the file's directory; for a bare filename (no parent)
            // that's the empty path (i.e. the process cwd) never
            // the file itself.
            let dir = path
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default();
            parse_trusted_source::<Sys>(text, &dir, path)
        }),
        None => Sys::home_dir()
            .and_then(|dir| {
                let path = dir.join(".npmrc");
                npmrc_source::<Host>(&path, |text| parse_trusted_source::<Sys>(text, &dir, &path))
            }),
    }
}

/// Parse the INI config file at `path`: a `.npmrc`, `auth.ini`, or the
/// `npmrcAuthFile` override. A file that exists but cannot be read becomes
/// a source carrying only its warning, so the failure reaches the user
/// instead of the file's settings silently going missing.
pub(super) fn npmrc_source<Sys: FsReadFile>(
    path: &Path,
    parse: impl FnOnce(&str) -> NpmrcAuth,
) -> Option<NpmrcAuth> {
    match read_npmrc_file::<Sys>(path) {
        Ok(text) => text.as_deref().map(parse),
        Err(warning) => Some(NpmrcAuth { warnings: vec![warning], ..NpmrcAuth::default() }),
    }
}

fn parse_trusted_source<Sys: EnvVar>(text: &str, dir: &Path, path: &Path) -> NpmrcAuth {
    let mut auth = NpmrcAuth::from_ini::<Sys>(text, dir);
    auth.routes.trusted_http_registries = auth.routes.default
        .iter()
        .chain(auth.routes.scoped.values())
        .filter(|url| is_http_registry(url))
        .cloned()
        .collect();
    auth.rescope_unscoped(&path.display().to_string());
    auth
}

/// URL-scoped credentials from `npm_config_//...` / `pnpm_config_//...`
/// environment variables. These are trusted (they come from the
/// environment, not the repository) and host-scoped by construction, so
/// they sit at the top of the precedence chain (above the project
/// `.npmrc`) following the env-over-workspace ordering.
fn env_scoped_auth_source<Sys: EnvVar>() -> Option<NpmrcAuth> {
    let auth = NpmrcAuth::from_url_scoped_env::<Sys>();
    (!auth.creds_by_scope_by_uri.is_empty()).then_some(auth)
}

/// The command line's settings ([`CliLayer::npmrc_tokens`](crate::CliLayer::npmrc_tokens)):
/// trusted, and above every other source.
fn cli_auth_source(cli: &crate::CliLayer) -> Option<NpmrcAuth> {
    (!cli.npmrc_tokens.is_empty()).then(|| NpmrcAuth::from_cli_config(cli))
}

/// Structured `_auth` registry auth from its two trusted sources:
/// the `pnpm_config__auth` env var and the global `config.yaml`'s
/// `_auth` key (env wins on conflict). See `from_json_sources`.
fn env_json_auth_source<Sys: EnvVar>(
    global_settings: Option<&WorkspaceSettings>,
) -> Result<Option<NpmrcAuth>, LoadWorkspaceYamlError> {
    let json_auth = global_settings
        .and_then(|settings| settings.auth.as_ref())
        .pipe(NpmrcAuth::from_json_sources::<Sys>)
        .map_err(|source| LoadWorkspaceYamlError::InvalidJsonAuth { source })?;
    let json_auth_has_content = !json_auth.creds_by_scope_by_uri.is_empty()
        || !json_auth.routes.json_env.is_empty();
    Ok(json_auth_has_content.then_some(json_auth))
}

/// Fold high-priority-first: the first present source is the base, each
/// lower source fills the gaps it left ([`NpmrcAuth::merge_under`]).
fn merge_auth_sources(sources: impl IntoIterator<Item = Option<NpmrcAuth>>) -> NpmrcAuth {
    let mut sources = sources.into_iter().flatten();
    let mut merged = sources.next().unwrap_or_default();
    for lower in sources {
        merged.merge_under(lower);
    }
    merged
}

/// Record what `settings` declares about registry routing, before
/// [`WorkspaceSettings::apply_to`] consumes it.
pub(super) fn note_declared_registries(
    declared: &mut crate::npmrc_auth::DeclaredRegistries,
    settings: &WorkspaceSettings,
) {
    declared.registry |= settings.registry.is_some();
    let Some(entries) = settings.registries.as_ref() else {
        return;
    };
    for scope in crate::workspace_yaml::registries::routed_scopes(entries) {
        if scope == crate::workspace_yaml::registries::DEFAULT_REGISTRY_SCOPE {
            declared.registry = true;
        } else {
            declared.scopes.insert(scope);
        }
    }
}

fn npm_registry_urls(settings: &WorkspaceSettings) -> impl Iterator<Item = &String> {
    use crate::workspace_yaml::registries::{
        Ecosystem,
        RegistryEntry,
    };

    let declared = settings.registries
        .iter()
        .flatten()
        .filter_map(|(key, entry)| match entry {
            RegistryEntry::ScopeRoute(url) => Some(url),
            RegistryEntry::Declaration(declaration)
                if declaration.ecosystem() == Ecosystem::Npm =>
            {
                Some(key)
            }
            RegistryEntry::Declaration(_) => None,
        });
    settings.registry.iter().chain(declared)
}

fn is_http_registry(url: &str) -> bool {
    url.split_once("://")
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("http"))
}

fn extend_trusted_http_registries<'a>(
    urls: &mut Vec<String>,
    settings: impl Iterator<Item = &'a WorkspaceSettings> + Clone,
) {
    if settings.clone().any(|layer| layer.named_registries.is_some()) {
        let prefixes = WorkspaceSettings::trusted_registry_prefixes(settings.clone());
        urls.extend(prefixes.into_values().filter(|url| is_http_registry(url)));
    }
    urls.extend(
        settings
            .flat_map(npm_registry_urls)
            .filter(|url| is_http_registry(url))
            .cloned(),
    );
    urls.sort_unstable();
    urls.dedup();
}

fn is_trusted_auth_file<Sys: GetCurrentDir>(
    project_npmrc_path: &Path,
    user_npmrc_path: Option<&Path>,
) -> bool {
    user_npmrc_path.is_some_and(|user| {
        if user.is_absolute() {
            user == project_npmrc_path
        } else {
            Sys::current_dir().is_ok_and(|cwd| cwd.join(user) == project_npmrc_path)
        }
    })
}

fn is_dlx_stripped_npmrc_key(key: &str) -> bool {
    matches!(
        key,
        "https-proxy"
            | "http-proxy"
            | "proxy"
            | "no-proxy"
            | "noproxy"
            | "strict-ssl"
            | "local-address"
            | "ca"
            | "cafile"
            | "cert"
            | "key",
    ) || [":ca", ":cafile", ":cert", ":certfile", ":key", ":keyfile"]
        .iter()
        .any(|suffix| key.ends_with(suffix))
}

/// [`NpmrcAuth::raw_ini_config`] keeps only the last value of each key, so
/// `ca` comes from the inline CA list, which keeps every entry and merges
/// across sources the same way.
fn raw_auth_config(auth: &mut NpmrcAuth) -> BTreeMap<String, Value> {
    let mut raw: BTreeMap<String, Value> = std::mem::take(&mut auth.raw_ini_config)
        .into_iter()
        .map(|(key, value)| (key, Value::String(value)))
        .collect();
    if auth.tls.ca.len() > 1 {
        let entries = auth.tls.ca
            .iter()
            .cloned()
            .map(Value::String)
            .collect();
        raw.insert("ca".to_string(), Value::Array(entries));
    }
    raw
}

fn clear_dlx_untrusted_project_npmrc(auth: &mut NpmrcAuth) {
    auth.proxy = crate::npmrc_auth::NpmrcProxy::default();
    auth.tls = crate::npmrc_auth::NpmrcTls::default();
    auth.raw_ini_config.retain(|key, _| !is_dlx_stripped_npmrc_key(key));
}

impl Config {
    /// The project `.npmrc`, parsed as untrusted unless the user-level auth
    /// file explicitly points at it. A registry URL it may not expand fails the
    /// load, unless [`Config::settings_read`] leaves out what this pnpm refuses.
    fn project_auth_source<Sys>(
        &self,
        project_npmrc_dir: &Path,
        user_npmrc_path: Option<&Path>,
    ) -> Result<Option<NpmrcAuth>, LoadWorkspaceYamlError>
    where
        Sys: EnvVar + GetCurrentDir,
    {
        let project_npmrc_path = project_npmrc_dir.join(".npmrc");
        let project_is_trusted = is_trusted_auth_file::<Sys>(&project_npmrc_path, user_npmrc_path);
        let is_dlx = self.cli.command_target == crate::CommandTarget::Dlx;
        let mut source = npmrc_source::<Host>(&project_npmrc_path, |text| {
            let mut auth = if project_is_trusted {
                NpmrcAuth::from_ini::<Sys>(text, project_npmrc_dir)
            } else {
                NpmrcAuth::from_project_ini::<Sys>(text, project_npmrc_dir)
            };
            auth.rescope_unscoped(&project_npmrc_path.display().to_string());
            if is_dlx && !project_is_trusted {
                clear_dlx_untrusted_project_npmrc(&mut auth);
            }
            auth
        });
        if let Some(key) =
            source.as_mut().and_then(|auth| auth.unexpanded_registry.take())
            && !self.settings_read.skips_unreadable()
        {
            return Err(LoadWorkspaceYamlError::RegistryEnvNotExpanded {
                setting: key,
                file: project_npmrc_path.display().to_string(),
            });
        }
        Ok(source)
    }

    /// [`Self::collect_auth_sources`], or none for a load that reads only
    /// the [`crate::PIN_DECISION_SETTINGS`].
    pub(super) fn read_auth_sources<Sys>(
        &mut self,
        start_dir: &std::path::Path,
        workspace_yaml: Option<&(PathBuf, Option<WorkspaceSettings>)>,
        global_settings: Option<&TrustedSettings>,
        global_config_dir: Option<&Path>,
    ) -> Result<AuthSources, LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        if self.settings_read == crate::SettingsRead::PinDecision {
            return Ok(AuthSources::none());
        }
        let auth_settings = global_settings.map(|global| self.global_auth_settings(global));
        let mut sources = self.collect_auth_sources::<Sys>(
            start_dir,
            workspace_yaml,
            auth_settings.as_deref(),
            global_config_dir,
        )?;
        let settings = global_settings
            .into_iter()
            .flat_map(|global| {
                let section = global.machine.global_packages_config
                    .as_deref()
                    .filter(|_| self.cli.command_target == crate::CommandTarget::GlobalPackages);
                std::iter::once(&global.settings).chain(section)
            });
        let registries = &mut sources.trusted_auth.routes.trusted_http_registries;
        extend_trusted_http_registries(registries, settings);
        sources.npmrc_auth.routes.trusted_http_registries.clone_from(registries);
        Ok(sources)
    }

    /// The global `config.yaml` settings that name credential sources. A
    /// command that acts on the global packages takes `_auth` and
    /// `npmrcAuthFile` from `globalPackagesConfig` over the top level.
    fn global_auth_settings<'global>(
        &self,
        global: &'global TrustedSettings,
    ) -> Cow<'global, WorkspaceSettings> {
        let section = global.machine.global_packages_config
            .as_deref()
            .filter(|_| self.cli.command_target == crate::CommandTarget::GlobalPackages)
            .filter(|section| section.auth.is_some() || section.npmrc_auth_file.is_some());
        let Some(section) = section else {
            return Cow::Borrowed(&global.settings);
        };
        let mut settings = global.settings.clone();
        if section.auth.is_some() {
            settings.auth.clone_from(&section.auth);
        }
        if section.npmrc_auth_file.is_some() {
            settings.npmrc_auth_file.clone_from(&section.npmrc_auth_file);
        }
        Cow::Owned(settings)
    }

    /// The `.npmrc` layers that contribute credentials, folded into the merged
    /// view plus the trusted-only view the bootstrap and the `tokenHelper`
    /// check need.
    pub(super) fn collect_auth_sources<Sys>(
        &mut self,
        start_dir: &std::path::Path,
        workspace_yaml: Option<&(PathBuf, Option<WorkspaceSettings>)>,
        global_settings: Option<&WorkspaceSettings>,
        global_config_dir: Option<&Path>,
    ) -> Result<AuthSources, LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        let user_npmrc_path = self.user_npmrc_path::<Sys>(global_settings);

        // Build the merge sources in priority order (high → low):
        // project `.npmrc` > `auth.ini` > user-level `.npmrc`. Each is
        // parsed and rescoped independently before being folded together.
        // The rescope warning names the file it read, so each source
        // labels itself with the path it was actually loaded from.
        let project_npmrc_dir =
            workspace_yaml.as_ref().map_or(start_dir, |(base_dir, _)| base_dir.as_path());
        let mut project_source =
            self.project_auth_source::<Sys>(project_npmrc_dir, user_npmrc_path.as_deref())?;
        let mut auth_ini_source = auth_ini_source::<Sys>(global_config_dir);
        let mut user_source = user_auth_source::<Sys>(user_npmrc_path.as_deref());
        let mut env_scoped_source = env_scoped_auth_source::<Sys>();
        let mut cli_source = cli_auth_source(&self.cli);
        let env_json_source = self.keep_warnings_on_error(
            env_json_auth_source::<Sys>(global_settings),
            [
                &mut user_source,
                &mut auth_ini_source,
                &mut project_source,
                &mut env_scoped_source,
                &mut cli_source,
            ],
        );
        let env_json_source = self.skip_if_unreadable(env_json_source, || None)?;

        // Capture the trusted sources (everything but `project_source`) for
        // [`PackageManagerBootstrap`] before the fold below consumes them.
        let trusted_sources = [
            cli_source.clone(),
            env_json_source.clone(),
            env_scoped_source.clone(),
            auth_ini_source.clone(),
            user_source.clone(),
        ];

        // `env_json_source` is listed before `env_scoped_source` so the JSON
        // env var wins on the rare occasion both define the same
        // `//host/:_authToken` key.
        let mut npmrc_auth = merge_auth_sources([
            cli_source,
            env_json_source,
            env_scoped_source,
            project_source,
            auth_ini_source,
            user_source,
        ]);

        // Retain the merged raw `.npmrc` / `auth.ini` config keys for
        // `pnpm config get` / `pnpm config list` before the structured fields
        // are consumed below.
        self.raw_auth_config = raw_auth_config(&mut npmrc_auth);

        npmrc_auth.move_warnings_to(self);
        let trusted_auth = merge_auth_sources(trusted_sources);

        self.trust_token_helper(npmrc_auth, trusted_auth)
    }

    /// A `tokenHelper` names an executable, so it is honored only from a
    /// trusted, non-repo source. Leaving out the unreadable leaves out the
    /// project `.npmrc` that names one, keeping the trusted sources.
    fn trust_token_helper(
        &self,
        mut npmrc_auth: NpmrcAuth,
        trusted_auth: NpmrcAuth,
    ) -> Result<AuthSources, LoadWorkspaceYamlError> {
        let trusted = crate::npmrc_auth::enforce_token_helper_trust(&npmrc_auth, &trusted_auth);
        if trusted.is_err() && self.settings_read.skips_unreadable() {
            npmrc_auth = trusted_auth.clone();
        } else {
            trusted?;
        }

        Ok(AuthSources { npmrc_auth, trusted_auth })
    }

    /// Move the warnings `sources` raised onto [`Config::npmrc_warnings`]
    /// when `result` failed, since the error ends the load before the
    /// sources are merged. `sources` go lowest priority first, the order
    /// [`NpmrcAuth::merge_under`] keeps their warnings in.
    fn keep_warnings_on_error(
        &mut self,
        result: Result<Option<NpmrcAuth>, LoadWorkspaceYamlError>,
        sources: [&mut Option<NpmrcAuth>; 5],
    ) -> Result<Option<NpmrcAuth>, LoadWorkspaceYamlError> {
        if result.is_err() {
            for source in sources.into_iter().flatten() {
                source.move_warnings_to(self);
            }
        }
        result
    }

    /// Resolve the user-level `.npmrc` path. Precedence: the
    /// `npmrc_auth_file` field (CLI `--npmrc-auth-file` / `--userconfig`),
    /// then `PNPM_CONFIG_NPMRC_AUTH_FILE`, `PNPM_CONFIG_USERCONFIG`, the
    /// global `config.yaml`'s `npmrcAuthFile` and `npm_config_userconfig`.
    /// Each env var is empty-filtered individually (a `value !== ''` check).
    pub(super) fn user_npmrc_path<Sys: EnvVar>(
        &self,
        global_settings: Option<&WorkspaceSettings>,
    ) -> Option<PathBuf> {
        self.npmrc_auth_file
            .clone()
            .or_else(|| {
                read_pnpm_config_env::<Sys>("npmrc_auth_file", EmptyEnvValue::Unset)
                    .or_else(|| read_pnpm_config_env::<Sys>("userconfig", EmptyEnvValue::Unset))
                    .map(|var| var.value)
                    .map(PathBuf::from)
                    .or_else(|| {
                        global_settings
                            .and_then(|settings| settings.npmrc_auth_file.clone())
                            .map(PathBuf::from)
                    })
                    // `actions/setup-node` points `npm_config_userconfig` at its `.npmrc`.
                    .or_else(|| {
                        read_config_env::<Sys>("npm_config_", "userconfig", EmptyEnvValue::Unset)
                            .map(|var| PathBuf::from(var.value))
                    })
            })
    }
}
