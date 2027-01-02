use super::super::settings::WorkspaceSettings;
use crate::{
    Config,
    VerifyDepsBeforeRun,
};
use pretty_assertions::assert_eq;
use std::path::Path;

const SECTION: &str = "
scripts:
  concurrency: 7
  required: [build]
  prePost: false
  shell: bash
  shellEmulator: true
  nodeOptions: --nested
  verifyDeps: error
";

const FLAT: &str = "
workspaceConcurrency: 2
requiredScripts: [test]
enablePrePostScripts: true
scriptShell: zsh
shellEmulator: false
nodeOptions: --flat
verifyDepsBeforeRun: false
";

fn parse(yaml: &str) -> WorkspaceSettings {
    serde_saphyr::from_str(yaml).unwrap()
}

fn apply_onto(mut config: Config, yaml: &str) -> Config {
    parse(yaml).apply_to(&mut config, Path::new("/workspace"));
    config
}

fn assert_section_applied(config: &Config) {
    assert_eq!(config.workspace_concurrency, 7);
    assert_eq!(config.required_scripts, ["build"]);
    assert!(!config.enable_pre_post_scripts);
    assert_eq!(config.script_shell.as_deref(), Some("bash"));
    assert!(config.shell_emulator);
    assert_eq!(config.node_options.as_deref(), Some("--nested"));
    assert_eq!(config.verify_deps_before_run, VerifyDepsBeforeRun::Error);
}

#[test]
fn scripts_section_applies_every_field() {
    assert_section_applied(&apply_onto(Config::new(), SECTION));
}

#[test]
fn scripts_fields_win_over_flat_settings() {
    assert_section_applied(&apply_onto(Config::new(), &format!("{SECTION}{FLAT}")));
    assert_section_applied(&apply_onto(Config::new(), &format!("{FLAT}{SECTION}")));
}

#[test]
fn unset_scripts_fields_keep_flat_settings() {
    let config = apply_onto(Config::new(), &format!("scripts: {{prePost: false}}{FLAT}"));
    assert!(!config.enable_pre_post_scripts);
    assert_eq!(config.workspace_concurrency, 2);
    assert_eq!(config.script_shell.as_deref(), Some("zsh"));
    assert_eq!(config.node_options.as_deref(), Some("--flat"));
}

#[test]
fn a_null_shell_or_node_options_clears_an_inherited_value() {
    let inherited = || apply_onto(Config::new(), FLAT);
    let cleared = apply_onto(inherited(), "scripts: {shell: null, nodeOptions: null}");
    assert_eq!(cleared.script_shell, None);
    assert_eq!(cleared.node_options, None);
    let cleared = apply_onto(Config::new(), &format!("scripts: {{shell: null}}{FLAT}"));
    assert_eq!(cleared.script_shell, None);
    let kept = apply_onto(inherited(), "scripts: {prePost: null, concurrency: null}");
    assert_eq!(kept.script_shell.as_deref(), Some("zsh"));
    assert_eq!(kept.workspace_concurrency, 2);
}

#[test]
fn a_path_like_scripts_shell_resolves_against_the_workspace_root() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("pnpm-workspace.yaml"), "scripts:\n  shell: ./tools/sh\n")
        .unwrap();
    let config = Config::default().current::<crate::Host>(dir.path()).unwrap();
    let expected = dir.path().join("tools/sh");
    assert_eq!(config.script_shell.as_deref().map(Path::new), Some(expected.as_path()));
}

#[test]
fn global_config_keeps_only_the_allowed_scripts_fields() {
    let mut settings = parse(SECTION);
    settings.clear_workspace_only_fields();
    assert_eq!(settings.scripts, None);
    assert_eq!(settings.workspace_concurrency, None);
    assert_eq!(settings.required_scripts, None);
    assert_eq!(settings.enable_pre_post_scripts, None);
    assert_eq!(settings.script_shell, Some(Some("bash".to_string())));
    assert_eq!(settings.shell_emulator, Some(true));
    assert_eq!(settings.node_options, Some(Some("--nested".to_string())));
    assert_eq!(settings.verify_deps_before_run, Some(VerifyDepsBeforeRun::Error));
}

#[test]
fn scripts_section_rejects_invalid_values() {
    for value in [
        "true",
        "{concurrency: many}",
        "{required: {build: true}}",
        "{prePost: 1}",
        "{verifyDeps: never}",
        "{ignoreScripts: true}",
    ] {
        assert!(
            serde_saphyr::from_str::<WorkspaceSettings>(&format!("scripts: {value}")).is_err(),
            "{value}",
        );
    }
}

#[test]
fn scripts_hook_delta_expands_into_flat_settings() {
    let mut delta = serde_json::json!({
        "scripts": {"concurrency": 3, "shell": null, "verifyDeps": false},
        "scriptShell": "zsh",
        "workspaceConcurrency": 9,
        "nodeOptions": "--flat"
    });
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    assert_eq!(
        delta,
        serde_json::json!({
            "workspaceConcurrency": 3,
            "scriptShell": null,
            "verifyDepsBeforeRun": false,
            "nodeOptions": "--flat"
        }),
    );
}
