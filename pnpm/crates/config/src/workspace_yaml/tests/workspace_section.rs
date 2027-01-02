use super::super::settings::WorkspaceSettings;
use crate::{
    Config,
    LinkWorkspacePackages,
};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::path::Path;

fn apply(yaml: &str) -> Config {
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/workspace"));
    config
}

#[test]
fn local_resolution_sets_both_flat_settings() {
    for (value, link, prefer) in [
        ("explicit", LinkWorkspacePackages::Off, false),
        ("prefer", LinkWorkspacePackages::DirectOnly, true),
        ("if-newest", LinkWorkspacePackages::DirectOnly, false),
        ("{mode: explicit, transitive: false}", LinkWorkspacePackages::Off, false),
        ("{mode: prefer}", LinkWorkspacePackages::DirectOnly, true),
        ("{mode: prefer, transitive: true}", LinkWorkspacePackages::Deep, true),
        ("{mode: if-newest, transitive: true}", LinkWorkspacePackages::Deep, false),
    ] {
        let config = apply(&format!(
            "workspace: {{localResolution: {value}}}\nlinkWorkspacePackages: deep\npreferWorkspacePackages: {}\n",
            !prefer,
        ));
        assert_eq!(config.link_workspace_packages, link, "{value}");
        assert_eq!(config.prefer_workspace_packages, prefer, "{value}");
    }
}

#[test]
fn cycles_sets_both_flat_settings() {
    for (value, ignore, disallow) in
        [("warn", false, false), ("ignore", true, false), ("error", false, true)]
    {
        let config = apply(&format!(
            "workspace: {{cycles: {value}}}\nignoreWorkspaceCycles: {}\ndisallowWorkspaceCycles: {}\n",
            !ignore, !disallow,
        ));
        assert_eq!(config.ignore_workspace_cycles, ignore, "{value}");
        assert_eq!(config.disallow_workspace_cycles, disallow, "{value}");
    }
}

#[test]
fn add_to_root_sets_the_root_check() {
    for (value, ignore, warn) in
        [("error", false, false), ("warn", false, true), ("allow", true, false)]
    {
        let config = apply(&format!(
            "workspace: {{addToRoot: {value}}}\nignoreWorkspaceRootCheck: {}\n",
            !ignore,
        ));
        assert_eq!(config.ignore_workspace_root_check, ignore, "{value}");
        assert_eq!(config.warn_on_add_to_workspace_root, warn, "{value}");
    }
}

#[test]
fn symlink_local_deps_sets_both_flat_settings_and_ignores_markers() {
    for (value, inject, dedupe) in
        [("always", false, true), ("when-possible", true, true), ("never", true, false)]
    {
        let config = apply(&format!(
            "workspace: {{symlinkLocalDeps: {value}}}\ninjectWorkspacePackages: {}\ndedupeInjectedDeps: {}\n",
            !inject, !dedupe,
        ));
        assert_eq!(config.inject_workspace_packages, inject, "{value}");
        assert_eq!(config.dedupe_injected_deps, dedupe, "{value}");
        assert!(config.ignore_injected_markers, "{value}");
    }
}

#[test]
fn unset_workspace_fields_keep_flat_settings() {
    let config = apply(
        "workspace: {syncLocalDepsAfterScripts: [build]}\nlinkWorkspacePackages: true\nignoreWorkspaceCycles: true\ninjectWorkspacePackages: true\nsyncInjectedDepsAfterScripts: [compile]\n",
    );
    assert_eq!(config.sync_injected_deps_after_scripts, ["build"]);
    assert_eq!(config.link_workspace_packages, LinkWorkspacePackages::DirectOnly);
    assert!(config.ignore_workspace_cycles);
    assert!(config.inject_workspace_packages);
    assert!(!config.ignore_injected_markers);
}

#[test]
fn a_loaded_manifest_keeps_the_fields_without_an_equal_flat_setting() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "workspace:\n  addToRoot: warn\n  symlinkLocalDeps: always\n",
    )
    .unwrap();
    let config = Config::default().current::<crate::Host>(dir.path()).unwrap();
    assert!(config.warn_on_add_to_workspace_root);
    assert!(config.ignore_injected_markers);
}

#[test]
fn workspace_section_is_cleared_from_the_global_config() {
    let mut settings: WorkspaceSettings =
        serde_saphyr::from_str("workspace: {symlinkLocalDeps: never, cycles: error}").unwrap();
    settings.clear_workspace_only_fields();
    assert_eq!(settings, WorkspaceSettings::default());
}

#[test]
fn workspace_section_rejects_invalid_values() {
    for value in [
        "true",
        "{localResolution: newest}",
        "{localResolution: true}",
        "{localResolution: {transitive: true}}",
        "{localResolution: {mode: prefer, deep: true}}",
        "{cycles: false}",
        "{addToRoot: ignore}",
        "{symlinkLocalDeps: sometimes}",
        "{syncLocalDepsAfterScripts: build}",
        "{concurrency: 4}",
    ] {
        assert!(
            serde_saphyr::from_str::<WorkspaceSettings>(&format!("workspace: {value}")).is_err(),
            "{value}",
        );
    }
    let error = serde_saphyr::from_str::<WorkspaceSettings>(
        "workspace: {localResolution: {mode: explicit, transitive: true}}",
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("transitive: true needs mode: prefer"), "{error}");
}

#[test]
fn workspace_hook_delta_expands_into_flat_settings() {
    let mut delta = json!({
        "workspace": {"localResolution": "prefer", "cycles": null, "symlinkLocalDeps": "always"},
        "linkWorkspacePackages": "deep",
        "ignoreWorkspaceCycles": true,
    });
    WorkspaceSettings::expand_grouped_settings_delta(&mut delta).unwrap();
    assert_eq!(
        delta,
        json!({
            "workspace": {"symlinkLocalDeps": "always"},
            "linkWorkspacePackages": true,
            "preferWorkspacePackages": true,
            "ignoreWorkspaceCycles": null,
            "disallowWorkspaceCycles": null,
            "injectWorkspacePackages": false,
            "dedupeInjectedDeps": true,
        }),
    );
}

#[test]
fn resetting_a_flat_setting_resets_what_the_section_added_to_it() {
    let defaults = Config::default();
    for key in ["workspace", "injectWorkspacePackages", "ignoreWorkspaceRootCheck"] {
        let mut config = apply("workspace: {symlinkLocalDeps: never, addToRoot: warn}");
        assert!(WorkspaceSettings::reset_setting_to_default::<crate::Host>(
            &mut config,
            &defaults,
            key,
            Path::new("/workspace"),
        ));
        assert_eq!(config.ignore_injected_markers, key == "ignoreWorkspaceRootCheck", "{key}");
        assert_eq!(config.warn_on_add_to_workspace_root, key == "injectWorkspacePackages", "{key}");
    }
}
