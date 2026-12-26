use super::super::WorkspaceSettings;
use crate::Config;
use pretty_assertions::assert_eq;
use std::path::Path;

#[test]
fn keeps_bare_and_absolute_script_shell_values() {
    for script_shell in ["bash", "/usr/bin/bash"] {
        let mut settings: WorkspaceSettings =
            serde_saphyr::from_str(&format!("scriptShell: {script_shell}")).unwrap();
        settings.resolve_script_shell(Path::new("/workspace/root"));
        let mut config = Config::new();
        settings.apply_to(&mut config, Path::new("/workspace/root"));
        assert_eq!(config.script_shell.as_deref(), Some(script_shell));
    }
}

/// The tri-state distinguishes "absent" from "explicit null", matching
/// pnpm: an explicit `scriptShell: null` / `nodeOptions: null` clears a
/// value inherited from global `config.yaml`, while an absent key leaves
/// the inherited value untouched.
#[test]
fn script_shell_and_node_options_null_clears_inherited_value() {
    let absent: WorkspaceSettings = serde_saphyr::from_str("hoist: true").unwrap();
    assert_eq!(absent.script_shell, None);
    assert_eq!(absent.node_options, None);

    let mut config = Config::new();
    config.script_shell = Some("/inherited/sh".to_string());
    config.node_options = Some("--inherited".to_string());
    absent.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.script_shell.as_deref(), Some("/inherited/sh"), "absent must inherit");
    assert_eq!(config.node_options.as_deref(), Some("--inherited"), "absent must inherit");

    let cleared: WorkspaceSettings =
        serde_saphyr::from_str("scriptShell: null\nnodeOptions: null").unwrap();
    assert_eq!(cleared.script_shell, Some(None));
    assert_eq!(cleared.node_options, Some(None));

    let mut config = Config::new();
    config.script_shell = Some("/inherited/sh".to_string());
    config.node_options = Some("--inherited".to_string());
    cleared.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.script_shell, None, "explicit null must clear the inherited shell");
    assert_eq!(config.node_options, None, "explicit null must clear inherited NODE_OPTIONS");
}

/// `editor` names an executable, so a committed workspace file cannot set
/// it, while `null` stays accepted.
#[test]
fn committed_workspace_cannot_set_editor() {
    let path = Path::new("/repo/pnpm-workspace.yaml");
    let error = WorkspaceSettings::read_valid_with::<pnpm_env_replace::SystemEnv>(
        "editor: ./tools/editor.sh\n",
        path,
    )
    .unwrap_err();
    assert!(
        matches!(error, crate::workspace_yaml::LoadWorkspaceYamlError::WorkspaceEditor { .. }),
        "{error}",
    );
    WorkspaceSettings::read_valid_with::<pnpm_env_replace::SystemEnv>("editor: null\n", path)
        .unwrap();
}
