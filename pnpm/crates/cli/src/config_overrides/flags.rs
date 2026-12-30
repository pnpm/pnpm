use super::{
    ConfigOverrides,
    tokens::{
        parse_bool,
        parse_enum,
    },
};
use crate::parse_boundary::{
    global_arity,
    option_width,
    passthrough_from,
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
use std::ffi::{
    OsStr,
    OsString,
};

macro_rules! setting_flags {
    (
        enums { $($option:ident: $choice:ident => $key:literal),* $(,)? }
        lists { $($list:ident => $list_name:literal),* $(,)? }
        $($(#[$attr:meta])* $field:ident: $ty:ident $(<$inner:ident>)? => $name:literal),* $(,)?) => {
        #[derive(Debug, Default, clap::Args)]
        #[group(skip)]
        pub(crate) struct SettingFlags {
            // Build hosts append this flag to install commands (pnpm/pnpm#14346).
            #[arg(long = "unsafe-perm", alias = "no-unsafe-perm", global = true, hide = true)]
            #[arg(overrides_with = "unsafe_perm")]
            #[arg(num_args = 0..=1, require_equals = true, default_missing_value = "true")]
            pub(crate) unsafe_perm: Option<bool>,
            $(
                #[arg(long = $key, global = true, hide = true, value_parser = parse_choice::<$choice>)]
                #[arg(overrides_with = stringify!($option))]
                pub(crate) $option: Option<$choice>,
            )*
            $(
                #[arg(long = $list_name, global = true, hide = true)]
                pub(crate) $list: Vec<String>,
            )*
            $(
                #[arg(long = $name, global = true, hide = true, overrides_with = stringify!($field))]
                $(#[$attr])*
                pub(crate) $field: $ty $(<$inner>)?,
            )*
        }

        fn setting_name(token: &OsStr) -> Option<&str> {
            let long = token.to_str()?.strip_prefix("--")?;
            let name = long.split_once('=').map_or(long, |(name, _)| name);
            matches!(name, $($key)|* | $($list_name)|* | $($name)|*).then(|| name.strip_prefix("no-").unwrap_or(name))
        }

        impl SettingFlags {
            pub(crate) fn record(&self, overrides: &mut ConfigOverrides) {
                $(
                    if let Some(value) = self.$option {
                        overrides.$option = Some(value);
                        let serde_json::Value::String(text) = super::setting_value(value) else {
                            unreachable!("enum settings serialize as strings");
                        };
                        overrides.record_token($key, text);
                    }
                )*
                $(
                    for value in &self.$list {
                        overrides.set_flag($list_name, value);
                    }
                )*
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

setting_flags! {
    enums {
        package_import_method: PackageImportMethod => "package-import-method",
        pm_on_fail: PmOnFail => "pm-on-fail",
        runtime_on_fail: RuntimeOnFail => "runtime-on-fail",
    }
    lists {
        hoist_pattern => "hoist-pattern",
        minimum_release_age_exclude => "minimum-release-age-exclude",
        public_hoist_pattern => "public-hoist-pattern",
        trust_policy_exclude => "trust-policy-exclude",
    }
    cache_dir: Option<String> => "cache-dir",
    #[arg(allow_negative_numbers = true)]
    child_concurrency: Option<i32> => "child-concurrency",
    engine_strict: bool => "engine-strict",
    #[arg(overrides_with = "no_frozen_store")]
    frozen_store: bool => "frozen-store",
    global_dir: Option<String> => "global-dir",
    ignore_pnpmfile: bool => "ignore-pnpmfile",
    #[arg(overrides_with = "no_ignore_scripts")]
    ignore_scripts: bool => "ignore-scripts",
    #[arg(overrides_with = "no_link_workspace_packages")]
    #[arg(num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    #[arg(value_parser = |value: &str| validate("link-workspace-packages", value))]
    link_workspace_packages: Option<String> => "link-workspace-packages",
    minimum_release_age: Option<u64> => "minimum-release-age",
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
    #[arg(overrides_with = "no_prefer_offline")]
    prefer_offline: bool => "prefer-offline",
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

fn parse_choice<Value: serde::de::DeserializeOwned>(value: &str) -> Result<Value, String> {
    serde::Deserialize::deserialize(
        serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value),
    )
    .map_err(|error| error.to_string())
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

// clap propagates only one command level's matches for a global argument.
// Parse repeated settings at one level so lists append and opposing flags
// override in argv order. Leave the original argv intact for dispatch.
pub(crate) fn grouped_settings<'a>(
    argv: &'a [OsString],
    command: &clap::Command,
    matches: &clap::ArgMatches,
) -> Option<Vec<&'a OsString>> {
    let mut candidates = argv.iter().filter_map(|arg| setting_name(arg));
    candidates.next()?;
    candidates.next()?;
    let limit = passthrough_from(argv)
        .unwrap_or(argv.len())
        .min(
            argv.len()
                .saturating_sub(trailing_values(command, matches)),
        );
    let repeated = split_settings(&argv[..limit], command, matches);
    if repeated.is_empty() {
        return None;
    }
    let mut settings = vec![argv.first()?];
    let mut rest = Vec::new();
    let mut index = 1;
    while index < limit {
        if setting_name(&argv[index]).is_some_and(|name| repeated.contains(name)) {
            let width = option_width(argv[index].to_str()?, global_arity())?;
            settings.extend(argv.get(index..index + width)?);
            index += width;
        } else {
            rest.push(&argv[index]);
            index += 1;
        }
    }
    settings.extend(rest);
    settings.extend(&argv[limit..]);
    Some(settings)
}

fn trailing_values(command: &clap::Command, matches: &clap::ArgMatches) -> usize {
    if let Some((name, child)) = matches.subcommand()
        && let Some(subcommand) = command.find_subcommand(name)
    {
        return trailing_values(subcommand, child);
    }
    command
        .get_positionals()
        .find(|arg| arg.is_trailing_var_arg_set() || arg.is_allow_hyphen_values_set())
        .and_then(|arg| matches.get_raw(arg.get_id().as_str()))
        .map_or(0, Iterator::count)
}

fn split_settings<'a>(
    argv: &'a [OsString],
    command: &clap::Command,
    mut matches: &clap::ArgMatches,
) -> std::collections::HashSet<&'a str> {
    let mut seen = std::collections::HashMap::new();
    let mut repeated = std::collections::HashSet::new();
    let mut boundary = crate::parse_boundary::command_index(argv);
    let mut level = 0;
    let mut grammar = command;
    for (index, arg) in argv.iter().enumerate().skip(1) {
        if boundary == Some(index)
            && let Some((name, child)) = matches.subcommand()
            && let Some(subcommand) = grammar.find_subcommand(name)
        {
            level += 1;
            matches = child;
            grammar = subcommand;
            boundary = child
                .subcommand_name()
                .and_then(|_| {
                    let arity = crate::option_arity::ArgTable::for_subcommand(command, subcommand);
                    crate::parse_boundary::next_positional(argv, index + 1, &arity)
                });
        } else if let Some(name) = setting_name(arg)
            && seen
                .insert(name, level)
                .is_some_and(|earlier| earlier != level)
        {
            repeated.insert(name);
        }
    }
    repeated
}

pub(super) fn dotted_setting(arg: &OsStr) -> Option<&str> {
    arg.to_str()?.strip_prefix("--config.")
}

fn dotted_keys(argv: &[OsString]) -> std::collections::HashSet<String> {
    argv.iter()
        .filter_map(|arg| {
            let (key, _) = dotted_setting(arg)?.split_once('=')?;
            Some(pnpm_config::naming_cases::to_kebab_case(key))
        })
        .collect()
}

#[derive(Default)]
pub(super) struct MixedSettings {
    dotted: std::collections::HashSet<String>,
    install: bool,
}

impl MixedSettings {
    pub(super) fn split(argv: &mut Vec<OsString>) -> (Self, Vec<OsString>) {
        let mut limit = passthrough_from(argv).unwrap_or(argv.len());
        if argv[..limit]
            .iter()
            .find_map(|arg| dotted_setting(arg))
            .is_none()
        {
            return (Self::default(), argv.split_off(limit));
        }
        if let Some(split) = crate::parse_boundary::CommandLineSplit::of(&argv[..limit]) {
            limit -= split.trailing_len();
        }
        let tail = argv.split_off(limit);
        let dotted = dotted_keys(argv);
        let install =
            crate::install_as_add::install_command(crate::cli_args::grammar(), argv).is_some();
        (Self { dotted, install }, tail)
    }

    // When both spellings set one key, read them together in argv order.
    pub(super) fn parse(
        &self,
        arg: &OsStr,
        next: Option<&OsString>,
    ) -> Option<(SettingFlags, usize)> {
        use clap::{
            Args,
            FromArgMatches,
        };
        if self.dotted.is_empty() || !self.dotted.contains(setting_name(arg)?) {
            return None;
        }
        let width = option_width(arg.to_str()?, global_arity())?;
        // Keep the flag beside its invalid value for install_as_add::has_package.
        if self.install && width == 1 && crate::option_arity::separate_setting_value(arg, next) {
            return None;
        }
        let tokens = std::iter::once(arg)
            .chain(next.map(OsString::as_os_str))
            .take(width);
        let matches = SettingFlags::augment_args(clap::Command::new("pnpm").no_binary_name(true))
            .try_get_matches_from(tokens)
            .ok()?;
        Some((SettingFlags::from_arg_matches(&matches).ok()?, width))
    }
}
