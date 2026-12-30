use super::{
    deployed_package_version,
    flatten_miette_report,
    pnpm_cmd,
    write_project,
    write_root_project_depending_on_lib,
};
use crate::_utils::{
    append_workspace_yaml_key,
    assert_failure,
    assert_success,
    importer_has_group_dependency,
    importer_specifier,
    ndjson_records,
    read_lockfile,
    read_manifest,
    set_dependency,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    fs,
    path::Path,
    process::{
        Command,
        Output,
    },
};

#[derive(Debug, Clone, Copy)]
enum DeployMode {
    Shared,
    Legacy,
    DedicatedLockfiles,
}

const DEPLOY_MODES: [DeployMode; 3] =
    [DeployMode::Shared, DeployMode::Legacy, DeployMode::DedicatedLockfiles];

/// `app` depends on `@pnpm.e2e/foo` and on the workspace project `lib`,
/// which depends on `@pnpm.e2e/bar`.
fn write_unlocked_workspace(workspace: &Path, mode: DeployMode) {
    append_workspace_yaml_key(workspace, "packages", "\n  - packages/*");
    if matches!(mode, DeployMode::DedicatedLockfiles) {
        append_workspace_yaml_key(workspace, "sharedWorkspaceLockfile", false);
    }
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "version": "1.0.0", "private": true }).to_string(),
    )
    .unwrap();
    write_app(workspace, "100.0.0");
    write_lib(workspace, "100.0.0");
}

fn write_locked_workspace(workspace: &Path, mode: DeployMode) {
    write_unlocked_workspace(workspace, mode);
    install(workspace);
}

fn install(workspace: &Path) {
    pnpm_cmd(workspace)
        .with_arg("install")
        .assert()
        .success();
}

fn write_app(workspace: &Path, foo_version: &str) {
    write_project(
        workspace,
        "app",
        &serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "@pnpm.e2e/foo": foo_version, "lib": "workspace:*" },
        }),
    );
}

fn write_lib(workspace: &Path, bar_version: &str) {
    write_project(
        workspace,
        "lib",
        &serde_json::json!({
            "name": "lib",
            "version": "1.0.0",
            "dependencies": { "@pnpm.e2e/bar": bar_version },
        }),
    );
}

fn deploy_app_command(workspace: &Path, mode: DeployMode, args: &[&str]) -> Command {
    let deploy = pnpm_cmd(workspace)
        .with_args(["--filter=app", "deploy"])
        .with_args(args);
    if matches!(mode, DeployMode::Legacy) { deploy.with_arg("--legacy") } else { deploy }
}

fn deploy_app(workspace: &Path, mode: DeployMode, args: &[&str]) -> Output {
    deploy_app_command(workspace, mode, args).output().expect("run pnpm deploy")
}

fn assert_rejected(output: &Output, error: &str, deploy_dir: &Path, context: &str) {
    let combined = flatten_miette_report(&format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    ));
    assert!(!output.status.success(), "{context}: the deploy must fail: {combined}");
    assert!(combined.contains(error), "{context}: {combined}");
    assert!(!deploy_dir.exists(), "{context}: the failed deploy must not create its target");
}

fn assert_outdated_lockfile(output: &Output, deploy_dir: &Path, context: &str) {
    assert_rejected(output, "ERR_PNPM_OUTDATED_LOCKFILE", deploy_dir, context);
}

fn lockfile_contents(workspace: &Path) -> Vec<Option<String>> {
    [".", "packages/app", "packages/lib"]
        .map(|dir| fs::read_to_string(workspace.join(dir).join("pnpm-lock.yaml")).ok())
        .to_vec()
}

fn write_app_and_child(workspace: &Path) {
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages: ['packages/*']\n").unwrap();
    append_workspace_yaml_key(workspace, "autoDedupe", false);
    write_project(workspace, "app", &serde_json::json!({"name": "app", "version": "1.0.0"}));
    write_project(workspace, "child", &serde_json::json!({"name": "child", "version": "2.0.0"}));
}

fn write_divergent_lockfiles(workspace: &Path) {
    write_app_and_child(workspace);
    install(workspace);

    fs::create_dir(workspace.join(".git")).unwrap();
    fs::write(workspace.join(".git/HEAD"), "ref: refs/heads/feature/work\n").unwrap();
    append_workspace_yaml_key(workspace, "gitBranchLockfile", true);
    set_dependency(&workspace.join("packages/app"), "dependencies", "child", "workspace:*");
    pnpm_cmd(workspace)
        .with_args(["install", "--no-frozen-lockfile"])
        .assert()
        .success();
}

#[test]
fn shared_deploy_uses_the_branch_lockfile_with_or_without_a_shared_base() {
    let fixture = CommandTempCwd::init();
    let workspace = &fixture.workspace;
    write_divergent_lockfiles(workspace);

    let assert_deployed = |flag: &str, target: &str| {
        let output =
            deploy_app(workspace, DeployMode::Shared, &["--prod", "--offline", flag, target]);
        assert_success(&output);
        for stream in [&output.stdout, &output.stderr] {
            let stream = String::from_utf8_lossy(stream);
            assert!(!stream.contains("Shared lockfile not found"), "{stream}");
        }
        let deployed = workspace.join(target);
        let lockfile = read_lockfile(&deployed.join("pnpm-lock.yaml"));
        assert_eq!(
            read_manifest(&deployed)["dependencies"]["child"],
            importer_specifier(&lockfile, ".", "child"),
        );
        assert_eq!(deployed_package_version(&deployed, "child"), "2.0.0");
    };
    assert_deployed("--frozen-lockfile", "frozen");
    assert_deployed("--no-frozen-lockfile", "unfrozen");
    fs::rename(
        workspace.join("pnpm-lock.yaml"),
        workspace.join("packages/app/pnpm-lock.feature!work.yaml"),
    )
    .unwrap();
    assert_deployed("--frozen-lockfile", "branch-only");
    assert_deployed("--no-frozen-lockfile", "branch-only-unfrozen");
}

#[test]
fn invalid_branch_lockfile_leaves_a_forced_deploy_target_intact() {
    let fixture = CommandTempCwd::init();
    let workspace = &fixture.workspace;
    write_divergent_lockfiles(workspace);
    let branch = workspace.join("pnpm-lock.feature!work.yaml");
    let mut lockfile = read_lockfile(&branch);
    lockfile.importers.remove("packages/app");
    lockfile.save_to_path(&branch, pnpm_lockfile::SymlinkedLockfile::Refuse).unwrap();
    let target = workspace.join("out");
    fs::create_dir(&target).unwrap();
    let marker = target.join("previous");
    fs::write(&marker, "keep").unwrap();

    let assert_preserved = |error: &str| {
        let output =
            deploy_app(workspace, DeployMode::Shared, &["--force", "--no-frozen-lockfile", "out"]);
        assert_failure(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(error), "{stderr}");
        assert_eq!(fs::read_to_string(&marker).unwrap(), "keep");
        assert!(!target.join("package.json").exists());
    };
    assert_preserved("ERR_PNPM_CANNOT_DEPLOY");
    fs::write(&branch, "[broken").unwrap();
    assert_preserved("ERR_PNPM_BROKEN_LOCKFILE");
}

fn write_pre_resolution_workspace(workspace: &Path) {
    write_app_and_child(workspace);
    fs::write(
        workspace.join(".pnpmfile.mjs"),
        r"export const hooks = {
  preResolution ({ wantedLockfile: lock }, logger) {
    logger.warn('checking source graph')
    if (lock.importers?.['.']?.dependencies?.child) throw new Error('applied twice')
    const app = lock.importers?.['packages/app']
    if (app) app.dependencies = { child: { specifier: 'workspace:*', version: 'link:../child' } }
  }
}",
    )
    .unwrap();
    install(workspace);
    set_dependency(&workspace.join("packages/app"), "dependencies", "child", "workspace:*");
}

#[test]
fn frozen_deploy_uses_the_pre_resolution_result_once() {
    let fixture = CommandTempCwd::init();
    let workspace = &fixture.workspace;
    write_pre_resolution_workspace(workspace);
    let output = deploy_app(
        workspace,
        DeployMode::Shared,
        &["--reporter=ndjson", "--frozen-lockfile", "out"],
    );
    assert_success(&output);
    assert_eq!(deployed_package_version(&workspace.join("out"), "child"), "2.0.0");
    let logs = ndjson_records(&output);
    assert_eq!(
        logs.iter()
            .filter(|event| event["name"] == "pnpm:hook")
            .filter(|event| event["message"] == "checking source graph")
            .count(),
        1,
        "{logs:?}",
    );
}

#[test]
fn frozen_deploy_checks_importers_added_by_pre_resolution() {
    let fixture = CommandTempCwd::init();
    let workspace = &fixture.workspace;
    write_pre_resolution_workspace(workspace);
    set_dependency(&workspace.join("packages/child"), "dependencies", "missing", "1.0.0");
    let output = deploy_app(workspace, DeployMode::Shared, &["--frozen-lockfile", "out"]);
    assert_outdated_lockfile(&output, &workspace.join("out"), "child added by preResolution");
}

/// A lockfile written before the workspace had a pnpmfile, then a pnpmfile
/// whose `preResolution` hook runs `statement` on the wanted lockfile.
fn write_workspace_locked_before_pre_resolution(
    workspace: &Path,
    mode: DeployMode,
    statement: &str,
) {
    write_locked_workspace(workspace, mode);
    fs::write(
        workspace.join("hook.mjs"),
        format!(
            "export const hooks = {{
  preResolution ({{ wantedLockfile }}) {{ {statement} }}
}}
",
        ),
    )
    .unwrap();
    append_workspace_yaml_key(workspace, "globalPnpmfile", "./hook.mjs");
}

/// The checksum of no local pnpmfile, as a global one is not hashed.
const RECORD_PNPMFILE_CHECKSUM: &str =
    "wantedLockfile.pnpmfileChecksum ??= 'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU='";

#[test]
fn frozen_deploy_checks_the_settings_pre_resolution_leaves_in_the_lockfile() {
    for mode in DEPLOY_MODES {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_workspace_locked_before_pre_resolution(workspace, mode, RECORD_PNPMFILE_CHECKSUM);
        let locked = lockfile_contents(workspace);

        let output = deploy_app(workspace, mode, &["--frozen-lockfile", "out"]);
        assert_success(&output);
        assert_eq!(
            deployed_package_version(&workspace.join("out"), "@pnpm.e2e/foo"),
            "100.0.0",
            "{mode:?}",
        );
        assert_eq!(lockfile_contents(workspace), locked, "{mode:?}");
    }
}

#[test]
fn frozen_deploy_rejects_settings_drift_pre_resolution_does_not_repair() {
    for mode in DEPLOY_MODES {
        // `--ignore-manifest-check` skips the hook that would repair the drift.
        for (statement, args) in [
            ("", &["--frozen-lockfile", "out"][..]),
            (RECORD_PNPMFILE_CHECKSUM, &["--frozen-lockfile", "--ignore-manifest-check", "out"]),
        ] {
            let fixture = CommandTempCwd::init().add_mocked_registry();
            let workspace = &fixture.workspace;
            write_workspace_locked_before_pre_resolution(workspace, mode, statement);
            let output = deploy_app(workspace, mode, args);
            assert_rejected(
                &output,
                "ERR_PNPM_LOCKFILE_CONFIG_MISMATCH",
                &workspace.join("out"),
                &format!("{mode:?} {args:?}"),
            );
        }
    }
}

#[test]
fn shared_deploy_reconciles_merged_branch_dependencies_with_the_manifest() {
    let fixture = CommandTempCwd::init();
    let workspace = &fixture.workspace;
    write_divergent_lockfiles(workspace);
    fs::write(workspace.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    append_workspace_yaml_key(workspace, "mergeGitBranchLockfilesBranchPattern", "[main]");
    deploy_app(workspace, DeployMode::Shared, &["--frozen-lockfile", "added"]).assert().success();
    assert_eq!(deployed_package_version(&workspace.join("added"), "child"), "2.0.0");

    write_project(workspace, "app", &serde_json::json!({"name": "app", "version": "1.0.0"}));
    for (flag, target) in [("--frozen-lockfile", "removed"), ("--no-frozen-lockfile", "unfrozen")] {
        deploy_app(workspace, DeployMode::Shared, &[flag, target]).assert().success();
        let deployed = workspace.join(target);
        assert!(read_manifest(&deployed)["dependencies"].get("child").is_none());
        let lockfile = read_lockfile(&deployed.join("pnpm-lock.yaml"));
        assert!(!importer_has_group_dependency(&lockfile, ".", "dependencies", "child"));
        assert!(!deployed.join("node_modules/child").exists());
    }
}

#[test]
fn merged_deploy_keeps_dependencies_added_by_read_package() {
    let fixture = CommandTempCwd::init();
    let workspace = &fixture.workspace;
    write_app_and_child(workspace);
    write_app_hook(
        workspace,
        "pkg.dependencies = { child: 'workspace:*', ...pkg.dependencies }; ctx.log('added child')",
    );
    install(workspace);
    let base = workspace.join("pnpm-lock.yaml");
    fs::copy(&base, workspace.join("pnpm-lock.feature.yaml")).unwrap();
    let mut lockfile = read_lockfile(&base);
    lockfile.importers.remove("packages/app");
    lockfile.save_to_path(&base, pnpm_lockfile::SymlinkedLockfile::Refuse).unwrap();
    append_workspace_yaml_key(workspace, "mergeGitBranchLockfiles", true);
    for (flag, target) in [("--frozen-lockfile", "frozen"), ("--no-frozen-lockfile", "unfrozen")] {
        let output =
            deploy_app(workspace, DeployMode::Shared, &["--reporter=ndjson", flag, target]);
        assert_success(&output);
        assert_eq!(deployed_package_version(&workspace.join(target), "child"), "2.0.0");
        let logs = ndjson_records(&output);
        assert_eq!(
            logs.iter()
                .filter(|event| event["name"] == "pnpm:hook")
                .filter(|event| event["message"] == "added child")
                .count(),
            1,
            "{flag}: {logs:?}",
        );
    }
}

#[test]
fn frozen_deploy_rejects_a_stale_branch_lockfile_even_with_a_current_shared_base() {
    let fixture = CommandTempCwd::init();
    let workspace = &fixture.workspace;
    write_divergent_lockfiles(workspace);
    let base = workspace.join("pnpm-lock.yaml");
    let branch = workspace.join("pnpm-lock.feature!work.yaml");
    let stale = fs::read(&base).unwrap();
    fs::copy(&branch, base).unwrap();
    fs::write(branch, stale).unwrap();

    let output = deploy_app(workspace, DeployMode::Shared, &["--frozen-lockfile", "out"]);
    assert_outdated_lockfile(&output, &workspace.join("out"), "stale branch lockfile");
}

#[test]
fn frozen_deploy_rejects_a_project_manifest_the_lockfile_does_not_satisfy() {
    for mode in DEPLOY_MODES {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_locked_workspace(workspace, mode);

        deploy_app(workspace, mode, &["--frozen-lockfile", "fresh"]).assert().success();
        assert_eq!(deployed_package_version(&workspace.join("fresh"), "@pnpm.e2e/foo"), "100.0.0");

        write_app(workspace, "100.1.0");
        let lockfiles = lockfile_contents(workspace);
        let output = deploy_app(workspace, mode, &["--frozen-lockfile", "stale"]);
        assert_outdated_lockfile(&output, &workspace.join("stale"), &format!("{mode:?}"));
        assert_eq!(lockfile_contents(workspace), lockfiles, "{mode:?}");
    }
}

#[test]
fn frozen_deploy_rejects_a_workspace_dependency_manifest_the_lockfile_does_not_satisfy() {
    for mode in [DeployMode::Shared, DeployMode::Legacy] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_locked_workspace(workspace, mode);

        write_lib(workspace, "100.1.0");
        let output = deploy_app(workspace, mode, &["--frozen-lockfile", "stale"]);
        assert_outdated_lockfile(&output, &workspace.join("stale"), &format!("{mode:?}"));

        let from_project_dir = pnpm_cmd(&workspace.join("packages/app"))
            .with_args(["--filter=.", "deploy", "--frozen-lockfile", "../../stale"])
            .with_args(matches!(mode, DeployMode::Legacy).then_some("--legacy"))
            .output()
            .expect("run pnpm deploy");
        assert_outdated_lockfile(
            &from_project_dir,
            &workspace.join("stale"),
            &format!("{mode:?} from the project directory"),
        );
    }
}

/// The root and `unused` are not deployed with `app`. `lib-tool` is a
/// devDependency of the workspace dependency `lib`, and `app-tool` one of
/// `app` itself.
#[test]
fn frozen_deploy_checks_only_the_workspace_projects_it_installs() {
    for mode in [DeployMode::Shared, DeployMode::Legacy] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_unlocked_workspace(workspace, mode);
        let write_root = |bar_version: &str| {
            fs::write(
                workspace.join("package.json"),
                serde_json::json!({
                    "name": "root",
                    "version": "1.0.0",
                    "private": true,
                    "dependencies": { "@pnpm.e2e/bar": bar_version },
                })
                .to_string(),
            )
            .unwrap();
        };
        let write_bar_dependent = |name: &str, bar_version: &str| {
            write_project(
                workspace,
                name,
                &serde_json::json!({
                    "name": name,
                    "version": "1.0.0",
                    "dependencies": { "@pnpm.e2e/bar": bar_version },
                }),
            );
        };
        write_project(
            workspace,
            "app",
            &serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "dependencies": { "lib": "workspace:*" },
                "devDependencies": { "app-tool": "workspace:*" },
            }),
        );
        write_project(
            workspace,
            "lib",
            &serde_json::json!({
                "name": "lib",
                "version": "1.0.0",
                "devDependencies": { "lib-tool": "workspace:*" },
            }),
        );
        write_root("100.0.0");
        for name in ["app-tool", "lib-tool", "unused"] {
            write_bar_dependent(name, "100.0.0");
        }
        install(workspace);

        write_root("100.1.0");
        write_bar_dependent("lib-tool", "100.1.0");
        write_bar_dependent("unused", "100.1.0");
        deploy_app(workspace, mode, &["--frozen-lockfile", "all"]).assert().success();

        write_bar_dependent("app-tool", "100.1.0");
        deploy_app(workspace, mode, &["--frozen-lockfile", "--prod", "prod"]).assert().success();
        let output = deploy_app(workspace, mode, &["--frozen-lockfile", "stale"]);
        assert_outdated_lockfile(&output, &workspace.join("stale"), &format!("{mode:?}"));
    }
}

#[test]
fn frozen_deploy_of_the_workspace_root_checks_its_workspace_dependencies() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    write_unlocked_workspace(workspace, DeployMode::Shared);
    write_root_project_depending_on_lib(workspace);
    install(workspace);

    let deploy_root = |target: &str| {
        pnpm_cmd(workspace)
            .with_args(["--workspace-root", "deploy", "--frozen-lockfile", target])
            .output()
            .expect("run pnpm deploy")
    };
    // `app` is not a dependency of the root, so its manifest is not checked.
    write_app(workspace, "100.1.0");
    deploy_root("fresh").assert().success();

    write_lib(workspace, "100.1.0");
    assert_outdated_lockfile(&deploy_root("stale"), &workspace.join("stale"), "--workspace-root");
}

#[test]
fn frozen_deploy_requires_a_source_lockfile() {
    for mode in DEPLOY_MODES {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_unlocked_workspace(workspace, mode);

        let output = deploy_app(workspace, mode, &["--frozen-lockfile", "out"]);
        assert_rejected(
            &output,
            "ERR_PNPM_NO_LOCKFILE",
            &workspace.join("out"),
            &format!("{mode:?}"),
        );
    }
}

#[test]
fn frozen_lockfile_setting_applies_to_deploy_until_the_flag_overrides_it() {
    for mode in DEPLOY_MODES {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_locked_workspace(workspace, mode);
        append_workspace_yaml_key(workspace, "frozenLockfile", true);

        write_app(workspace, "100.1.0");
        let output = deploy_app(workspace, mode, &["stale"]);
        assert_outdated_lockfile(&output, &workspace.join("stale"), &format!("{mode:?}"));

        deploy_app(workspace, mode, &["--no-frozen-lockfile", "unfrozen"]).assert().success();
    }
}

#[test]
fn frozen_deploy_skips_the_manifest_check_on_request() {
    for mode in DEPLOY_MODES {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_locked_workspace(workspace, mode);

        write_app(workspace, "100.1.0");
        deploy_app(workspace, mode, &["--frozen-lockfile", "--ignore-manifest-check", "out"])
            .assert()
            .success();
    }
}

#[test]
fn deploy_does_not_freeze_the_lockfile_by_default_in_ci() {
    for mode in DEPLOY_MODES {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_locked_workspace(workspace, mode);

        write_app(workspace, "100.1.0");
        deploy_app_command(workspace, mode, &["out"])
            .with_env("PNPM_CONFIG_CI", "true")
            .assert()
            .success();
    }
}

/// The lockfile records what the hook rewrites, so a check that read the
/// manifest as written would reject it.
#[test]
fn frozen_deploy_accepts_a_lockfile_that_records_the_source_pnpmfile_rewrites() {
    // With one lockfile per project the deploy install does not load the
    // workspace pnpmfile, so that mode deploys the manifest as written.
    for mode in [DeployMode::Shared, DeployMode::Legacy] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_unlocked_workspace(workspace, mode);
        write_app_hook(workspace, "pkg.dependencies['@pnpm.e2e/foo'] = '100.1.0'");
        install(workspace);

        deploy_app(workspace, mode, &["--frozen-lockfile", "out"]).assert().success();
        assert_eq!(
            deployed_package_version(&workspace.join("out"), "@pnpm.e2e/foo"),
            "100.1.0",
            "{mode:?}",
        );
    }
}

#[test]
fn frozen_deploy_checks_a_workspace_project_the_source_pnpmfile_adds() {
    for mode in [DeployMode::Shared, DeployMode::Legacy] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_unlocked_workspace(workspace, mode);
        let write_hooked = |bar_version: &str| {
            write_project(
                workspace,
                "hooked",
                &serde_json::json!({
                    "name": "hooked",
                    "version": "1.0.0",
                    "dependencies": { "@pnpm.e2e/bar": bar_version },
                }),
            );
        };
        write_hooked("100.0.0");
        write_app_hook(workspace, "pkg.dependencies.hooked = 'workspace:*'");
        install(workspace);

        write_hooked("100.1.0");
        let output = deploy_app(workspace, mode, &["--frozen-lockfile", "stale"]);
        assert_outdated_lockfile(&output, &workspace.join("stale"), &format!("{mode:?}"));
    }
}

/// A workspace pnpmfile whose `readPackage` hook runs `statement` on the
/// manifest of `app`.
fn write_app_hook(workspace: &Path, statement: &str) {
    fs::write(
        workspace.join(".pnpmfile.mjs"),
        format!(
            "export const hooks = {{
  readPackage (pkg, ctx) {{
    if (pkg.name === 'app') {{ {statement} }}
    return pkg
  }},
}}
",
        ),
    )
    .unwrap();
}
