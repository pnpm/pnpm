pub(crate) use apply::{
    apply_state_dir_override,
    apply_store_dir_override,
};
pub(crate) use flags::{
    SettingFlags,
    grouped_settings,
};
pub(crate) use global_conflicts::GlobalConflict;
pub(crate) use tokens::parse_bool;

use pnpm_network::normalize_registry_url;

use pnpm_config::{
    CliLayer,
    ColorMode,
    LinkWorkspacePackages,
    NodeLinkerSetting,
    PackageImportMethod,
    PmOnFail,
    RuntimeOnFail,
    SaveWorkspaceProtocol,
    VerifyDepsBeforeRun,
    naming_cases::to_kebab_case,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    ffi::OsString,
};
use tokens::{
    scoped_registry_key,
    setting_value,
};

#[derive(Debug, Default)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror pnpm configuration keys supplied by command-line overrides."
    )
)]
pub struct ConfigOverrides {
    allow_unused_patches: Option<bool>,
    bail: Option<bool>,
    ci: Option<bool>,
    color: Option<ColorMode>,
    embed_readme: Option<bool>,
    ignore_workspace_root_check: Option<bool>,
    lockfile: Option<bool>,
    optional: Option<bool>,
    package_lock: Option<bool>,
    pending: Option<bool>,
    reverse: Option<bool>,
    shamefully_hoist: Option<bool>,
    shell_emulator: Option<bool>,
    side_effects_cache: Option<bool>,
    skip_manifest_obfuscation: Option<bool>,
    sort: Option<bool>,
    registry: Option<String>,
    scope: Option<String>,
    registries: BTreeMap<String, String>,
    child_concurrency: Option<i32>,
    dangerously_allow_all_builds: Option<bool>,
    deploy_all_files: Option<bool>,
    engine_strict: Option<bool>,
    force_ignores_platform: Option<bool>,
    force_legacy_deploy: Option<bool>,
    frozen_store: Option<bool>,
    global_dir: Option<String>,
    hoist: Option<bool>,
    hoist_pattern: Option<Vec<String>>,
    ignore_pnpmfile: Option<bool>,
    ignore_scripts: Option<bool>,
    inject_workspace_packages: Option<bool>,
    link_workspace_packages: Option<LinkWorkspacePackages>,
    lockfile_include_tarball_url: Option<bool>,
    /// `maxsockets`, npm's spelling of [`Self::max_sockets`]. Kept apart
    /// so the canonical spelling can win when one command line carries
    /// both.
    maxsockets: Option<usize>,
    max_sockets: Option<usize>,
    minimum_release_age: Option<u64>,
    minimum_release_age_exclude: Option<Vec<String>>,
    minimum_release_age_ignore_missing_time: Option<bool>,
    minimum_release_age_strict: Option<bool>,
    merge_git_branch_lockfiles: Option<bool>,
    offline: Option<bool>,
    prefer_frozen_lockfile: Option<bool>,
    prefer_offline: Option<bool>,
    /// The raw `modulesDir` / `virtualStoreDir` spellings, kept unresolved
    /// so [`Config::anchor_lockfile_paths`](pnpm_config::Config::anchor_lockfile_paths) can re-resolve them against
    /// whichever directory ends up anchoring the install.
    modules_dir: Option<String>,
    virtual_store_dir: Option<String>,
    node_linker: Option<NodeLinkerSetting>,
    optimistic_repeat_install: Option<bool>,
    package_import_method: Option<PackageImportMethod>,
    pm_on_fail: Option<PmOnFail>,
    progress: Option<bool>,
    prune_direct_dependencies: Option<bool>,
    public_hoist_pattern: Option<Vec<String>>,
    runtime_on_fail: Option<RuntimeOnFail>,
    save_workspace_protocol: Option<SaveWorkspaceProtocol>,
    shared_workspace_lockfile: Option<bool>,
    strict_peer_dependencies: Option<bool>,
    trust_lockfile: Option<bool>,
    trust_policy_exclude: Option<Vec<String>>,
    trust_policy_ignore_after: Option<u64>,
    verify_deps_before_run: Option<VerifyDepsBeforeRun>,
    verify_store_integrity: Option<bool>,
    virtual_store_only: Option<bool>,
    https_proxy: Option<String>,
    http_proxy: Option<String>,
    no_proxy: Option<String>,
    pub(super) settings: BTreeSet<String>,

    /// Dotted overrides followed by explicit setting flags for [`CliLayer::npmrc_tokens`].
    pub(super) npmrc_tokens: Vec<(String, String)>,

    /// The `--config.<key>=<value>` tokens no table above claims, by
    /// kebab-case setting name, for [`CliLayer::setting_values`].
    unported: BTreeMap<String, String>,
}

/// Copy each override that the command line set onto the config, recording
/// it as explicitly set.
/// `pnpm config get <setting>` answers from the explicitly-set settings,
/// and pnpm seeds those from the command line as well as from the config
/// files, so a command-line override has to leave its mark there too.
macro_rules! record_overrides {
    ($self:ident, $config:ident, $($field:ident => $key:literal),* $(,)?) => {
        $(
            if let Some(value) = $self.$field {
                $config.$field = value;
                $config.explicit_settings.insert($key.to_string(), value.into());
            }
        )*
    };
}

/// [`record_overrides!`] for a setting whose value is an enum, which
/// renders back to its config spelling through [`setting_value`].
macro_rules! record_enum_overrides {
    ($self:ident, $config:ident, $($field:ident => $key:literal),* $(,)?) => {
        $(
            if let Some(value) = $self.$field {
                $config.$field = value;
                $config.explicit_settings.insert($key.to_string(), setting_value(value));
            }
        )*
    };
}

/// [`record_overrides!`] for a setting the command line accumulates into a
/// list.
macro_rules! record_list_overrides {
    ($self:ident, $config:ident, $($field:ident => $key:literal),* $(,)?) => {
        $(
            if let Some(value) = &$self.$field {
                $config.$field = Some(value.clone());
                $config.explicit_settings.insert($key.to_string(), value.as_slice().into());
            }
        )*
    };
}

impl ConfigOverrides {
    pub(crate) fn shared_workspace_lockfile(&self) -> Option<bool> {
        self.shared_workspace_lockfile
    }

    pub(crate) fn unported_settings(&self) -> &BTreeMap<String, String> {
        &self.unported
    }

    /// The [`CliLayer`] [`Config::current`](pnpm_config::Config::current) reads, with `registry_flag`, the
    /// `--registry` flag, outranking a `--config.registry` token.
    pub(crate) fn cli_layer(&self, registry_flag: Option<&str>) -> CliLayer {
        let mut setting_values = self.unported_settings().clone();
        // Linker selection must reach directory derivation before command overrides run.
        if let Some(linker) = &self.node_linker {
            setting_values.insert("node-linker".to_string(), setting_value(linker).to_string());
        }
        if let Some(exclude) = &self.trust_policy_exclude {
            setting_values.insert(
                "trust-policy-exclude".to_owned(),
                setting_value(exclude).to_string(),
            );
        }
        if let Some(minutes) = self.trust_policy_ignore_after {
            setting_values.insert("trust-policy-ignore-after".to_owned(), minutes.to_string());
        }
        CliLayer {
            npmrc_tokens: self.npmrc_tokens.clone(),
            registry: registry_flag
                .map(normalize_registry_url)
                .map(std::borrow::Cow::into_owned)
                .or_else(|| self.registry.clone()),
            scoped_registries: self.registries.clone(),
            setting_values,
            ..CliLayer::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn extract(argv: impl IntoIterator<Item = OsString>) -> (Self, Vec<OsString>) {
        Self::try_extract(argv).expect("valid dotted settings")
    }

    #[cfg(test)]
    pub(crate) fn try_extract<Argv>(argv: Argv) -> Result<(Self, Vec<OsString>), clap::Error>
    where
        Argv: IntoIterator<Item = OsString>,
    {
        let (overrides, remaining, error) = Self::extract_for_dispatch(argv.into_iter().collect());
        match error {
            Some(error) => Err(error),
            None => Ok((overrides, remaining)),
        }
    }

    pub(crate) fn extract_for_dispatch(
        mut argv: Vec<OsString>,
    ) -> (Self, Vec<OsString>, Option<clap::Error>) {
        let mut rejection = None;
        let tail =
            argv.split_off(crate::parse_boundary::passthrough_from(&argv).unwrap_or(argv.len()));
        let keys = flags::dotted_keys(&argv);
        let mut overrides = Self::default();
        let mut remaining = Vec::new();
        let mut args = argv.into_iter().peekable();
        while let Some(arg) = args.next() {
            if !keys.is_empty()
                && let Some((flags, width)) = flags::mixed_flag(&arg, args.peek(), &keys)
            {
                flags.record(&mut overrides);
                if width == 2 {
                    args.next();
                }
                continue;
            }
            let Some(setting) = flags::dotted_setting(&arg) else {
                remaining.push(arg);
                continue;
            };
            match overrides.apply_dotted_setting(setting) {
                Ok(Some(flag)) => remaining.push(flag),
                Ok(None) => {}
                Err(error) => {
                    rejection.get_or_insert(error);
                }
            }
        }
        remaining.extend(tail);
        (overrides, remaining, rejection)
    }

    fn apply_dotted_setting(&mut self, setting: &str) -> Result<Option<OsString>, clap::Error> {
        use clap::error::ErrorKind;
        use pnpm_network::{
            redact_and_sanitize,
            redact_npm_auth_key,
        };

        let Some((key, value)) = setting
            .split_once('=')
            .filter(|(key, _)| !key.is_empty())
        else {
            return Err(clap::Error::raw(
                ErrorKind::InvalidValue,
                "Expected --config.<key>=<value>\n",
            ));
        };
        let name = to_kebab_case(key);
        if matches!(name.as_str(), "state-dir" | "store-dir") {
            self.npmrc_tokens.push((key.to_owned(), value.to_owned()));
            return Ok(Some(OsString::from(format!("--{name}={value}"))));
        }
        if (self.boolean_setting(&name).is_some() && parse_bool(value).is_none())
            || !flags::valid_value(&name, value)
        {
            return Err(clap::Error::raw(
                ErrorKind::InvalidValue,
                format!(
                    "Invalid value for --config.{}\n",
                    redact_and_sanitize(&redact_npm_auth_key(key)),
                ),
            ));
        }
        if !self.set(key, &name, value) {
            let setting = pnpm_config::known_settings::annotate_unknown_setting(
                &redact_and_sanitize(&redact_npm_auth_key(key)),
            );
            return Err(clap::Error::raw(
                ErrorKind::UnknownArgument,
                format!("Unknown setting: {setting}\n"),
            ));
        }
        Ok(None)
    }

    fn set_flag(&mut self, name: &str, value: &str) {
        assert!(self.set(name, name, value), "undeclared setting flag --{name}");
    }

    fn set(&mut self, key: &str, name: &str, value: &str) -> bool {
        let claimed = if let Some(setting) = self.boolean_setting(name) {
            *setting = parse_bool(value);
            true
        } else {
            self.set_mode(name, value)
                || self.set_network_option(name, value)
                || self.set_dependency_policy_option(name, value)
                || self.set_layout_option(name, value)
                || self.set_install_execution_option(name, value)
        };
        if let Some(scope) = scoped_registry_key(key) {
            self.registries.insert(scope.to_owned(), normalize_registry_url(value).into_owned());
        } else if !claimed && !pnpm_config::is_cli_auth_or_tls_key(key) {
            if !is_setting_key(name) {
                return false;
            }
            self.unported.insert(name.to_owned(), value.to_owned());
        }
        self.record_token(key, value.to_owned());
        true
    }

    fn record_token(&mut self, key: &str, value: String) {
        self.settings.insert(key.to_owned());
        self.npmrc_tokens.push((key.to_owned(), value));
    }
}

fn is_setting_key(key: &str) -> bool {
    // The workspace schema lists only top-level keys. The CLI overlay also reads these fields.
    matches!(
        key,
        "skills-dirs"
            | "skills-gitignore"
            | "node-package-map-type"
            | "node-package-map-mode"
            | "macos-backup-exclude-modules-dir"
            | "macos-backup-exclude-store-dir"
            | "audit-level",
    ) || pnpm_config::known_settings::is_known_setting_key(key)
}

#[cfg(test)]
mod tests;

mod apply;

mod flags;

mod global_conflicts;

mod tables;

mod tokens;
