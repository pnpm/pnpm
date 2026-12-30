use super::{
    ConfigOverrides,
    tokens::{
        parse_bool,
        parse_enum,
    },
};
use pnpm_config::{
    LinkWorkspacePackages,
    NodeLinkerSetting,
    PackageImportMethod,
    PmOnFail,
    RuntimeOnFail,
    SaveWorkspaceProtocol,
    TrustPolicy,
};

macro_rules! setting_flags {
    ($($(#[$attr:meta])* $field:ident: $ty:ident $(<$inner:ident>)? => $name:literal),* $(,)?) => {
        #[derive(Debug, Default, clap::Args)]
        #[group(skip)]
        pub(crate) struct SettingFlags {
            $(
                #[arg(long = $name, global = true, hide = true)]
                $(#[$attr])*
                pub(crate) $field: $ty $(<$inner>)?,
            )*
        }

        impl SettingFlags {
            pub(crate) fn record(&self, overrides: &mut ConfigOverrides) {
                $(self.$field.record($name, overrides);)*
            }
        }
    };
}

trait SettingValue {
    fn record(&self, name: &str, overrides: &mut ConfigOverrides);
}

impl SettingValue for bool {
    fn record(&self, name: &str, overrides: &mut ConfigOverrides) {
        if *self {
            if let Some(key) = name.strip_prefix("no-") {
                overrides.set_flag(key, "false");
            } else {
                overrides.set_flag(name, "true");
            }
        }
    }
}

impl<Value: ToString> SettingValue for Option<Value> {
    fn record(&self, name: &str, overrides: &mut ConfigOverrides) {
        if let Some(value) = self {
            overrides.set_flag(name, &value.to_string());
        }
    }
}

impl SettingValue for Vec<String> {
    fn record(&self, name: &str, overrides: &mut ConfigOverrides) {
        for value in self {
            overrides.set_flag(name, value);
        }
    }
}

setting_flags! {
    cache_dir: Option<String> => "cache-dir",
    #[arg(allow_negative_numbers = true)]
    child_concurrency: Option<i32> => "child-concurrency",
    engine_strict: bool => "engine-strict",
    #[arg(overrides_with = "no_frozen_store")]
    frozen_store: bool => "frozen-store",
    global_dir: Option<String> => "global-dir",
    hoist_pattern: Vec<String> => "hoist-pattern",
    ignore_pnpmfile: bool => "ignore-pnpmfile",
    #[arg(overrides_with = "no_ignore_scripts")]
    ignore_scripts: bool => "ignore-scripts",
    #[arg(overrides_with = "no_link_workspace_packages")]
    #[arg(num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    #[arg(value_parser = |value: &str| validate("link-workspace-packages", value))]
    link_workspace_packages: Option<String> => "link-workspace-packages",
    minimum_release_age: Option<u64> => "minimum-release-age",
    minimum_release_age_exclude: Vec<String> => "minimum-release-age-exclude",
    modules_dir: Option<String> => "modules-dir",
    #[arg(overrides_with = "frozen_store")]
    no_frozen_store: bool => "no-frozen-store",
    no_hoist: bool => "no-hoist",
    #[arg(overrides_with = "ignore_scripts")]
    no_ignore_scripts: bool => "no-ignore-scripts",
    #[arg(overrides_with = "link_workspace_packages")]
    no_link_workspace_packages: bool => "no-link-workspace-packages",
    no_lockfile: bool => "no-lockfile",
    #[arg(overrides_with = "offline")]
    no_offline: bool => "no-offline",
    #[arg(overrides_with = "prefer_offline")]
    no_prefer_offline: bool => "no-prefer-offline",
    #[arg(overrides_with = "shared_workspace_lockfile")]
    no_shared_workspace_lockfile: bool => "no-shared-workspace-lockfile",
    #[arg(overrides_with = "side_effects_cache")]
    no_side_effects_cache: bool => "no-side-effects-cache",
    #[arg(overrides_with = "no_offline")]
    offline: bool => "offline",
    optimistic_repeat_install: bool => "optimistic-repeat-install",
    #[arg(value_parser = |value: &str| validate("package-import-method", value))]
    package_import_method: Option<String> => "package-import-method",
    #[arg(value_parser = |value: &str| validate("pm-on-fail", value))]
    pm_on_fail: Option<String> => "pm-on-fail",
    #[arg(overrides_with = "no_prefer_offline")]
    prefer_offline: bool => "prefer-offline",
    public_hoist_pattern: Vec<String> => "public-hoist-pattern",
    #[arg(value_parser = |value: &str| validate("runtime-on-fail", value))]
    runtime_on_fail: Option<String> => "runtime-on-fail",
    #[arg(num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    #[arg(value_parser = |value: &str| validate("shamefully-hoist", value))]
    #[arg(overrides_with = "no_shamefully_hoist")]
    shamefully_hoist: Option<String> => "shamefully-hoist",
    #[arg(overrides_with = "no_shared_workspace_lockfile")]
    shared_workspace_lockfile: bool => "shared-workspace-lockfile",
    #[arg(overrides_with = "no_side_effects_cache")]
    side_effects_cache: bool => "side-effects-cache",
    strict_peer_dependencies: bool => "strict-peer-dependencies",
    #[arg(value_parser = |value: &str| validate("trust-policy", value))]
    trust_policy: Option<String> => "trust-policy",
    trust_policy_exclude: Vec<String> => "trust-policy-exclude",
    trust_policy_ignore_after: Option<u64> => "trust-policy-ignore-after",
    #[arg(overrides_with = "no_trust_lockfile")]
    trust_lockfile: bool => "trust-lockfile",
    #[arg(overrides_with = "trust_lockfile")]
    no_trust_lockfile: bool => "no-trust-lockfile",
    virtual_store_dir: Option<String> => "virtual-store-dir",
    #[arg(overrides_with = "shamefully_hoist")]
    no_shamefully_hoist: bool => "no-shamefully-hoist",
    #[arg(overrides_with = "virtual_store_only")]
    no_virtual_store_only: bool => "no-virtual-store-only",
    #[arg(overrides_with = "no_virtual_store_only")]
    virtual_store_only: bool => "virtual-store-only",
}

fn validate(key: &str, value: &str) -> Result<String, String> {
    if valid_value(key, value) {
        Ok(value.to_owned())
    } else {
        Err(format!("invalid value for --{key}"))
    }
}

pub(super) fn valid_value(name: &str, value: &str) -> bool {
    match name {
        "child-concurrency" => value.parse::<i32>().is_ok(),
        "minimum-release-age" | "trust-policy-ignore-after" => value.parse::<u64>().is_ok(),
        "node-linker" => {
            serde_json::from_str::<NodeLinkerSetting>(value).is_ok()
                || parse_enum::<NodeLinkerSetting>(value.to_owned()).is_some()
        }
        "pm-on-fail" => parse_enum::<PmOnFail>(value.to_owned()).is_some(),
        "runtime-on-fail" => parse_enum::<RuntimeOnFail>(value.to_owned()).is_some(),
        "package-import-method" => parse_enum::<PackageImportMethod>(value.to_owned()).is_some(),
        "link-workspace-packages" => {
            parse_bool(value).is_some()
                || parse_enum::<LinkWorkspacePackages>(value.to_owned()).is_some()
        }
        "save-workspace-protocol" => {
            parse_bool(value).is_some()
                || parse_enum::<SaveWorkspaceProtocol>(value.to_owned()).is_some()
        }
        "trust-policy" => {
            parse_enum::<TrustPolicy>(value.to_owned()).is_some()
                || (value.trim_start().starts_with('{')
                    && serde_json::from_str::<pnpm_config::TrustSettings>(value).is_ok())
        }
        "auto-dedupe"
        | "frozen-lockfile"
        | "lockfile-only"
        | "prefer-workspace-packages"
        | "strict-ssl"
        | "shamefully-hoist" => parse_bool(value).is_some(),
        _ => true,
    }
}
