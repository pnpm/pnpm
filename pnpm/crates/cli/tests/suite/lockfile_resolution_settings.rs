//! `lockfile.includeResolutionSettings` and `lockfile.format: v13` record the
//! settings that shape a resolution in the lockfile's `settings`, and hold
//! later installs to them.

use crate::auto_dedupe::{
    pnpm_at,
    write_project,
    write_settings,
};
use command_extra::CommandExtra;
use pnpm_lockfile::{
    Lockfile,
    ResolutionSettings,
};
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use serde_json::Value;
use std::{
    fs,
    path::Path,
};

const RECORDING: &str = "lockfile:\n  includeResolutionSettings: true\n";
const V13: &str = "lockfile:\n  format: v13\n";
const NOT_RECORDED: &str = "The lockfile does not record that it was resolved with autoDedupe";

fn recorded(workspace: &Path) -> ResolutionSettings {
    Lockfile::load_wanted_from_dir(workspace)
        .unwrap()
        .expect("the lockfile exists")
        .settings
        .expect("the lockfile has settings")
        .resolution
}

fn install(workspace: &Path, args: &[&str]) -> std::process::Output {
    let output = pnpm_at(workspace)
        .with_env("PNPM_CONFIG_CI", "false")
        .with_args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

/// `a` injects the leaf workspace project `b`, which `dedupeInjectedDeps`
/// records as `link:` and otherwise as an injected `file:` entry.
fn write_injected_workspace(workspace: &Path, settings: &str) {
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#).unwrap();
    write_settings(workspace, format!("packages:\n  - packages/*\n{settings}")).unwrap();
    for (dir, manifest) in [
        (
            "a",
            serde_json::json!({
                "name": "a",
                "version": "1.0.0",
                "dependencies": { "b": "workspace:*" },
                "dependenciesMeta": { "b": { "injected": true } },
            }),
        ),
        ("b", serde_json::json!({ "name": "b", "version": "1.0.0" })),
    ] {
        fs::create_dir_all(workspace.join("packages").join(dir)).unwrap();
        fs::write(
            workspace
                .join("packages")
                .join(dir)
                .join("package.json"),
            manifest.to_string(),
        )
        .unwrap();
    }
}

#[test]
fn the_lockfile_records_resolution_settings_by_default() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let defaults = ResolutionSettings {
        auto_dedupe: Some(true),
        dedupe_injected_deps: Some(true),
        link_workspace_packages: Some(Value::Bool(false)),
        ..ResolutionSettings::default()
    };
    for settings in ["", V13, RECORDING] {
        write_injected_workspace(&workspace, settings);
        install(&workspace, &["install"]);
        assert_eq!(recorded(&workspace), defaults, "{settings}");
    }
    drop((root, mock_instance));
}

#[test]
fn a_changed_recorded_setting_re_resolves_the_lockfile() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_injected_workspace(&workspace, RECORDING);
    install(&workspace, &["install"]);
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let initial = crate::_utils::read_lockfile(&lockfile_path);
    let initial_b = &initial.importers
        .iter()
        .find(|(id, _)| *id == "packages/a")
        .unwrap()
        .1
        .dependencies
        .as_ref()
        .unwrap()[&"b".parse().unwrap()]
        .version;
    assert_eq!(initial_b.to_string(), "link:../b");

    write_injected_workspace(&workspace, &format!("{RECORDING}dedupeInjectedDeps: false\n"));
    install(&workspace, &["install"]);
    let lockfile = fs::read_to_string(&lockfile_path).unwrap();
    assert!(lockfile.contains("file:packages/b"), "{lockfile}");
    assert_eq!(recorded(&workspace).dedupe_injected_deps, Some(false));
    drop((root, mock_instance));
}

#[test]
fn a_frozen_install_rejects_a_changed_recorded_setting() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_injected_workspace(&workspace, RECORDING);
    install(&workspace, &["install"]);

    write_injected_workspace(&workspace, &format!("{RECORDING}dedupeInjectedDeps: false\n"));
    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stdout}{stderr}");
    assert!(combined.contains("ERR_PNPM_LOCKFILE_CONFIG_MISMATCH"), "{combined}");
    assert!(combined.contains("settings.dedupeInjectedDeps"), "{combined}");
    drop((root, mock_instance));
}

fn record_dedupe_peer_dependents(workspace: &Path, value: bool) {
    let mut lockfile = Lockfile::load_wanted_from_dir(workspace).unwrap().unwrap();
    lockfile.settings.as_mut().unwrap().resolution.dedupe_peer_dependents = Some(value);
    lockfile
        .save_to_path(&workspace.join("pnpm-lock.yaml"), pnpm_lockfile::SymlinkedLockfile::Refuse)
        .unwrap();
}

/// pnpm no longer reads `dedupePeerDependents` and resolves as it did with
/// the setting off, so only a lockfile resolved with it on is outdated.
#[test]
fn only_a_lockfile_resolved_with_dedupe_peer_dependents_is_outdated() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_injected_workspace(&workspace, RECORDING);
    install(&workspace, &["install"]);

    record_dedupe_peer_dependents(&workspace, false);
    install(&workspace, &["install", "--frozen-lockfile"]);

    record_dedupe_peer_dependents(&workspace, true);
    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(combined.contains("ERR_PNPM_LOCKFILE_CONFIG_MISMATCH"), "{combined}");
    assert!(combined.contains("settings.dedupePeerDependents"), "{combined}");

    install(&workspace, &["install", "--no-frozen-lockfile"]);
    assert_eq!(recorded(&workspace).dedupe_peer_dependents, None);
    drop((root, mock_instance));
}

/// The verify-deps gate script, run through `node -e` for portability.
fn write_project_with_script(workspace: &Path, version: &str) {
    write_project(workspace, "low", version);
    let path = workspace.join("low/package.json");
    let mut manifest: serde_json::Map<String, Value> =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    manifest.insert(
        "scripts".to_string(),
        serde_json::json!({ "hello": r#"node -e "console.log('script-output')""# }),
    );
    fs::write(path, Value::Object(manifest).to_string()).unwrap();
}

/// A deploy server runs `pnpm install --frozen-lockfile` on a lockfile that
/// records `autoDedupe`. Neither a later script nor a later install
/// re-resolves it ([pnpm/pnpm#16583](https://github.com/pnpm/pnpm/issues/16583)).
#[test]
fn a_frozen_install_of_a_recorded_dedupe_needs_no_further_resolution() {
    a_frozen_install_of_a_recorded_dedupe_needs_no_further_resolution_with(RECORDING);
}

#[test]
fn a_frozen_install_of_a_v13_lockfile_with_dedupe_needs_no_further_resolution() {
    a_frozen_install_of_a_recorded_dedupe_needs_no_further_resolution_with(V13);
}

fn a_frozen_install_of_a_recorded_dedupe_needs_no_further_resolution_with(recording: &str) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#).unwrap();
    write_settings(
        &workspace,
        format!("packages:\n  - low\n  - high\nautoDedupe: true\n{recording}"),
    )
    .unwrap();
    write_project_with_script(&workspace, "100.0.0");
    write_project(&workspace, "high", "100.1.0");
    install(&workspace, &["install"]);
    write_project_with_script(&workspace, "100.1.0");
    install(&workspace, &["install", "--lockfile-only"]);
    // A deploy server has no local record of the deduplicating resolution.
    fs::remove_dir_all(root.path().join("pacquet-cache/auto-dedupe-baselines")).unwrap();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read(&lockfile_path).unwrap();
    install(&workspace, &["install", "--frozen-lockfile"]);

    let output = pnpm_at(&workspace.join("low"))
        .with_env("PNPM_CONFIG_CI", "false")
        .with_args(["run", "hello"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim(),
        r#"$ node -e "console.log('script-output')""#,
    );
    let skipped = |args: &[&str]| {
        let output = install(&workspace, args);
        String::from_utf8_lossy(&output.stdout)
            .contains("Lockfile is up to date, resolution step is skipped")
    };
    assert!(skipped(&["install", "--config.optimistic-repeat-install=false"]));
    // Without the pnpmfile checksum comparison the record cannot be trusted.
    assert!(!skipped(&[
        "install",
        "--config.optimistic-repeat-install=false",
        "--config.ignore-pnpmfile=true",
    ]));
    assert_eq!(fs::read(&lockfile_path).unwrap(), lockfile);
    drop((root, mock_instance));
}

#[test]
fn a_resolving_install_records_auto_dedupe_by_default() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_settings(&workspace, "packages:\n  - low\nautoDedupe: true\n").unwrap();
    write_project(&workspace, "low", "100.0.0");
    let output = install(&workspace, &["install"]);
    assert!(!String::from_utf8_lossy(&output.stdout).contains(NOT_RECORDED), "{output:?}");
    assert_eq!(recorded(&workspace).auto_dedupe, Some(true));
    drop((root, mock_instance));
}

#[test]
fn upgrading_a_v9_lockfile_records_the_settings_on_the_next_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_injected_workspace(&workspace, "");
    install(&workspace, &["install"]);
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut legacy = Lockfile::load_wanted_from_dir(&workspace).unwrap().unwrap();
    legacy.settings.as_mut().unwrap().resolution = ResolutionSettings::default();
    legacy
        .save_to_path_as(
            pnpm_lockfile::LockfileFormat::V9,
            &lockfile_path,
            pnpm_lockfile::SymlinkedLockfile::Refuse,
        )
        .unwrap();
    assert_eq!(recorded(&workspace), ResolutionSettings::default());

    install(&workspace, &["install"]);
    let lockfile = fs::read_to_string(&lockfile_path).unwrap();
    assert!(lockfile.contains("13.0"), "{lockfile}");
    assert_eq!(recorded(&workspace).dedupe_injected_deps, Some(true));
    drop((root, mock_instance));
}

/// A `v13` lockfile written before the format recorded the resolution
/// settings fails a frozen install until a regular install records them.
#[test]
fn a_v13_lockfile_without_the_settings_needs_a_regular_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_injected_workspace(&workspace, V13);
    install(&workspace, &["install"]);
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).unwrap();
    let keys = ["autoDedupe", "dedupeInjectedDeps", "linkWorkspacePackages"];
    let mut stripped = lockfile
        .lines()
        .filter(|line| {
            !keys
                .iter()
                .any(|key| {
                    line.trim_start()
                        .starts_with(&format!(r#""{key}""#))
                })
        })
        .collect::<Vec<_>>()
        .join("\n");
    stripped.push('\n');
    assert_ne!(stripped, lockfile);
    fs::write(&lockfile_path, stripped).unwrap();
    assert_eq!(recorded(&workspace), ResolutionSettings::default());

    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(combined.contains("ERR_PNPM_LOCKFILE_CONFIG_MISMATCH"), "{combined}");

    install(&workspace, &["install"]);
    assert_eq!(recorded(&workspace).dedupe_injected_deps, Some(true));
    drop((root, mock_instance));
}
