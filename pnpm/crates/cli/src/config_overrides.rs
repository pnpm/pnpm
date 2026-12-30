pub(crate) use apply::{
    apply_state_dir_override,
    apply_store_dir_override,
};
pub(crate) use global_conflicts::GlobalConflict;
pub(crate) use tokens::{
    bare_boolean_setting_claims,
    bare_setting_flag_width,
    parse_bool,
};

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
        HashSet,
    },
    ffi::OsString,
};
use tokens::{
    ConfigToken,
    claims_as_value,
    classify,
    is_forwarded,
    scoped_registry_key,
    setting_value,
};

/// CLI overrides parsed from pnpm's `--config.<key>=<value>` dotted-key
/// syntax. Upstream pnpm uses [`npm-conf`](https://github.com/npm/npm-conf)
/// to translate each `--config.<key>=<value>` token into a runtime config
/// assignment that wins over `.npmrc` and `pnpm-workspace.yaml`; pacquet
/// mirrors that by stripping the same tokens out of argv before clap sees
/// them and re-applying them onto [`Config`](pnpm_config::Config) after the file-based layers
/// have run.
///
/// Unknown keys are accepted silently: pnpm exposes a long tail of config
/// keys, and erroring on an unrecognized one would break the moment pnpm
/// adds a new key that pacquet hasn't ported yet. Dropping one is only
/// harmless when pnpm parsed the token first and delegated, leaving the
/// pacquet leg to fall back to the yaml value. When the binary runs
/// standalone there is no other leg, so a setting that changes what gets
/// installed has to be ported here.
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
    /// Every kebab-case key [`Self::set`] received, whether or not its
    /// value parsed, for [`Config::cli_settings`](pnpm_config::Config::cli_settings).
    pub(super) settings: BTreeSet<String>,

    /// Every `--config.<key>=<value>` token and install flag as given, in
    /// argv order, for [`CliLayer::npmrc_tokens`].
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
    fn record_raw_config(&mut self, key: String, value: String) {
        self.npmrc_tokens.push((key, value));
    }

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

    /// Pull `--config.<key>=<value>` tokens and [`BARE_SETTING_FLAGS`](tokens::BARE_SETTING_FLAGS)
    /// spellings out of `argv` and collect them. Returns the parsed
    /// overrides together with the remaining argv tokens (in their
    /// original order) for clap to parse.
    pub fn extract<Argv>(argv: Argv) -> (Self, Vec<OsString>)
    where
        Argv: IntoIterator<Item = OsString>,
    {
        let argv = argv.into_iter().collect::<Vec<_>>();
        let passthrough_from = crate::parse_boundary::passthrough_from(&argv);
        let claimed_by_command = crate::parse_boundary::subcommand_option_names(&argv);
        let mut overrides = Self::default();
        let mut remaining = Vec::new();
        let mut argv = argv.into_iter().enumerate().peekable();
        while let Some((index, arg)) = argv.next() {
            if is_forwarded(passthrough_from, index) {
                remaining.push(arg);
                continue;
            }
            overrides.handle_arg(
                arg,
                passthrough_from,
                &claimed_by_command,
                &mut argv,
                &mut remaining,
            );
        }
        (overrides, remaining)
    }

    fn handle_arg<Argv>(
        &mut self,
        arg: OsString,
        passthrough_from: Option<usize>,
        claimed_by_command: &HashSet<&str>,
        argv: &mut std::iter::Peekable<Argv>,
        remaining: &mut Vec<OsString>,
    ) where
        Argv: Iterator<Item = (usize, OsString)>,
    {
        // The token after a `--<setting> <value>` pair's flag, when the
        // setting claims it; see [`claims_as_value`]. `None` when the
        // flag ends argv, the token is already the child's, or it is
        // not a value the setting takes, all of which leave the
        // valueless flag for clap to report.
        let mut following = |key: &str| {
            let value = argv
                .peek()
                .filter(|&&(index, _)| !is_forwarded(passthrough_from, index))
                .and_then(|(_, token)| token.to_str())
                .filter(|token| claims_as_value(key, token))
                .map(str::to_owned)?;
            argv.next();
            Some(value)
        };
        match classify(&arg, claimed_by_command) {
            ConfigToken::WellFormed { key, value }
                if matches!(to_kebab_case(key).as_str(), "state-dir" | "store-dir") =>
            {
                let kebab = to_kebab_case(key);
                self.record_raw_config(key.to_owned(), value.to_owned());
                remaining.push(OsString::from(format!("--{kebab}={value}")));
            }
            ConfigToken::WellFormed { key, value } => {
                self.record_raw_config(key.to_owned(), value.to_owned());
                self.set(key, value);
            }
            ConfigToken::BooleanFollows(key) => {
                let value = following(key);
                let value = value.as_deref().unwrap_or("true");
                self.record_raw_config(key.to_owned(), value.to_owned());
                self.set(key, value);
            }
            // A flag whose value is missing (because it ends argv, or
            // because the token after it is one the setting does not
            // take) goes back in place for clap to report; see
            // [`classify`].
            ConfigToken::ValueFollows(key) => match following(key) {
                Some(value) => {
                    self.set(key, &value);
                    self.record_raw_config(key.to_owned(), value);
                }
                None => remaining.push(arg),
            },
            ConfigToken::Malformed => {}
            ConfigToken::NotOurs => remaining.push(arg),
        }
    }

    fn set(&mut self, key: &str, value: &str) {
        // The tables name each setting in kebab-case, so a camelCase spelling
        // gets the same handling and the same precedence.
        let name = to_kebab_case(key);
        if IGNORED_SETTING_FLAGS.contains(&name.as_str()) {
            return;
        }
        self.settings.insert(key.to_owned());
        // Every table runs: one key can be claimed by more than one, so
        // short-circuiting would hide it from the later ones.
        let claimed = self.set_boolean_install_option(&name, value)
            | self.set_boolean_lockfile_option(&name, value)
            | self.set_boolean_execution_option(&name, value)
            | self.set_network_option(&name, value)
            | self.set_dependency_policy_option(&name, value)
            | self.set_layout_option(&name, value)
            | self.set_install_execution_option(&name, value);
        if !claimed {
            self.unported.insert(name, value.to_owned());
        }
        if let Some(scope) = scoped_registry_key(key) {
            self.registries.insert(scope.to_owned(), normalize_registry_url(value).into_owned());
        }
    }
}

/// Setting flags pnpm accepts and ignores, so a command line that still
/// passes one keeps working. Vercel runs every install as
/// `pnpm install --unsafe-perm`
/// ([pnpm/pnpm#14346](https://github.com/pnpm/pnpm/issues/14346)).
const IGNORED_SETTING_FLAGS: &[&str] = &["unsafe-perm"];

#[cfg(test)]
mod tests;

mod apply;

mod global_conflicts;

mod tables;

mod tokens;

/// Whether `--<name>` spells a pnpm setting: a `--config.<key>` or one of
/// the [`BARE_SETTING_FLAGS`](tokens::BARE_SETTING_FLAGS). [`ConfigOverrides::extract`]
/// leaves one with a value it does not take for clap to reject.
pub(crate) fn names_setting(name: &str) -> bool {
    name.starts_with("config.") || tokens::names_bare_setting_flag(name)
}
