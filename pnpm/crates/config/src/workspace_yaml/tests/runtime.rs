use super::super::WorkspaceSettings;
use crate::{
    Config,
    GlobalShims,
    GlobalShimsSetting,
    ShimPolicy,
};
use pretty_assertions::assert_eq;
use std::path::Path;

#[test]
fn global_shims_defaults_enable_the_managed_runtimes() {
    let shims = Config::default().global_shims;
    for name in ["node", "deno", "bun"] {
        assert!(shims.is_enabled(name), "{name} should be enabled by default");
    }
    assert!(!shims.is_enabled("typescript"));
    assert!(!shims.dispatches_nothing());
}

#[test]
fn global_shims_record_merges_over_the_defaults() {
    let settings: crate::MachineSettings =
        serde_saphyr::from_str("globalShims: {bun: false, typescript: true}\n").unwrap();
    assert!(matches!(settings.global_shims, Some(GlobalShimsSetting::Entries(_))));
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.global_shims.is_enabled("node"), "untouched defaults must survive");
    assert!(!config.global_shims.is_enabled("bun"), "one default can be switched off");
    assert!(config.global_shims.is_enabled("typescript"));
}

#[test]
fn global_shims_scalar_shorthands_reset_the_record() {
    let settings: crate::MachineSettings = serde_saphyr::from_str("globalShims: false\n").unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.global_shims.dispatches_nothing());

    let settings: crate::MachineSettings = serde_saphyr::from_str("globalShims: true\n").unwrap();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.global_shims, GlobalShims::default());
}

#[test]
fn global_shims_named_policies_parse() {
    let settings: crate::MachineSettings =
        serde_saphyr::from_str("globalShims: {node: prompt, deno: always, bun: auto}\n").unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    let shims = config.global_shims;
    assert_eq!(shims.policy("node"), ShimPolicy::Prompt);
    assert_eq!(shims.policy("deno"), ShimPolicy::Always);
    assert_eq!(shims.policy("bun"), ShimPolicy::Auto, "explicit auto equals the true shorthand");
    assert_eq!(shims.policy("typescript"), ShimPolicy::Off);
    assert!(shims.is_enabled("node"), "prompt still counts as enabled");
}

#[test]
fn global_shims_later_layers_win_per_key() {
    let mut shims = GlobalShims::default();
    shims.apply(&serde_saphyr::from_str::<GlobalShimsSetting>("{node: false}").unwrap());
    shims.apply(
        &serde_saphyr::from_str::<GlobalShimsSetting>("{node: true, deno: false}").unwrap(),
    );
    assert!(shims.is_enabled("node"));
    assert!(!shims.is_enabled("deno"));
    assert!(shims.is_enabled("bun"));
}

#[test]
fn parses_script_shell_and_node_options_from_yaml_and_applies() {
    let yaml = r"
scriptShell: /usr/bin/bash
nodeOptions: --max-old-space-size=4096
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.script_shell, Some(Some("/usr/bin/bash".to_string())));
    assert_eq!(settings.node_options, Some(Some("--max-old-space-size=4096".to_string())));

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.script_shell.as_deref(), Some("/usr/bin/bash"));
    assert_eq!(config.node_options.as_deref(), Some("--max-old-space-size=4096"));
}
