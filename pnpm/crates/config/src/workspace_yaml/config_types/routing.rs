use crate::{
    MachineSettings,
    WorkspaceSettings,
    naming_cases::to_kebab_case,
    workspace_yaml::serialized_field_keys,
};
use std::{
    collections::HashSet,
    sync::OnceLock,
};

/// The npm auth settings recognized by [`is_ini_config_key`].
pub(super) const NPM_AUTH_SETTINGS: &[&str] = &[
    "ca",
    "cafile",
    "cert",
    "key",
    "registry",
    "_auth",
    "_authToken",
    "tokenHelper",
    "_password",
    "email",
    "username",
];

fn config_file_keys() -> &'static HashSet<String> {
    static SET: OnceLock<HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| {
        let workspace_only = WorkspaceSettings::workspace_only_keys();
        serialized_field_keys(&WorkspaceSettings::default())
            .into_iter()
            .filter(|key| key != "_auth")
            .filter(|key| !workspace_only.contains(key.as_str()))
            .chain(MachineSettings::keys().iter().cloned())
            .map(|key| to_kebab_case(&key))
            .collect()
    })
}

/// Whether `key` would be read from an INI config file (auth / scoped /
/// per-registry).
#[must_use]
pub fn is_ini_config_key(key: &str) -> bool {
    key.starts_with('@') || key.starts_with("//") || NPM_AUTH_SETTINGS.contains(&key)
}

/// Whether `kebab_key` is valid in a global config file: a [`MachineSettings`]
/// field or a non-workspace-only [`WorkspaceSettings`] field (other than
/// `_auth`).
#[must_use]
pub fn is_config_file_key(kebab_key: &str) -> bool {
    !is_never_a_file_setting(kebab_key) && config_file_keys().contains(kebab_key)
}

/// Settings that carry a per-invocation value, so no config file may set
/// them.
///
/// A one-time password is valid for about thirty seconds. `--otp` and
/// `PNPM_CONFIG_OTP` are its channels.
const NEVER_A_FILE_SETTING: &[&str] = &["otp"];

/// Whether `kebab_key` is a setting no config file may carry, because its
/// value describes one invocation rather than a project or a machine.
#[must_use]
pub fn is_never_a_file_setting(kebab_key: &str) -> bool {
    NEVER_A_FILE_SETTING.contains(&kebab_key)
}
