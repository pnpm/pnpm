use super::{
    fs_remove_dir_all,
    pnpm_at,
    write_manifest,
    write_workspace_yaml,
};
use crate::_utils::is_summary_change_line;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::{
    fs,
    process::Command,
};

/// The reporter's summary block under `header_line`, or `None` when the
/// install printed none.
fn summary_of(stdout: &str, header_line: &str) -> Option<String> {
    let mut lines = stdout
        .lines()
        .skip_while(|line| *line != header_line);
    let header = lines.next()?;
    let entries = lines.take_while(|line| is_summary_change_line(line));
    Some(
        std::iter::once(header)
            .chain(entries)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn install_summary(command: Command) -> Option<String> {
    install_summary_of(command, "dependencies:")
}

fn install_summary_of(command: Command, header_line: &str) -> Option<String> {
    summary_of(&install_output(command), header_line)
}

fn install_output(command: Command) -> String {
    let assert = command
        .with_arg("install")
        .assert()
        .success();
    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

/// pnpm/pnpm#15161. The hoisted linker creates no `node_modules/<alias>`
/// symlink, which is what makes every other linker report a direct
/// dependency, so a hoisted install reported none of them.
#[test]
fn hoisted_install_reports_the_version_a_dependency_resolved_to() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");
    write_manifest(&workspace, serde_json::json!({}));
    install_summary(pacquet);
    write_manifest(&workspace, serde_json::json!({ "@pnpm.e2e/foo": "^100.0.0" }));

    assert_eq!(
        install_summary(pnpm_at(&workspace)).as_deref(),
        Some("dependencies:\n+ @pnpm.e2e/foo 100.1.0"),
    );

    // Nothing changed, so there is nothing to report.
    assert_eq!(install_summary(pnpm_at(&workspace)), None);

    // The lockfile the previous install left behind goes with
    // `node_modules`, so the next install finds no previous install and
    // reports only what the command requested: nothing.
    fs_remove_dir_all(&workspace.join("node_modules"));
    assert_eq!(install_summary(pnpm_at(&workspace)), None);

    drop((root, mock_instance));
}

#[test]
fn hoisted_install_reports_a_version_change_on_one_line() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");
    write_manifest(&workspace, serde_json::json!({ "@pnpm.e2e/foo": "100.0.0" }));
    install_summary(pacquet);

    write_manifest(&workspace, serde_json::json!({ "@pnpm.e2e/foo": "100.1.0" }));
    assert_eq!(
        install_summary(pnpm_at(&workspace)).as_deref(),
        Some("dependencies:\n↑ @pnpm.e2e/foo 100.0.0 → 100.1.0"),
    );

    write_manifest(&workspace, serde_json::json!({}));
    assert_eq!(
        install_summary(pnpm_at(&workspace)).as_deref(),
        Some("dependencies:\n- @pnpm.e2e/foo 100.1.0"),
    );

    drop((root, mock_instance));
}

/// The alias is the directory under `node_modules`; the package behind
/// it has its own name, and the summary names both.
#[test]
fn hoisted_install_reports_an_aliased_dependency_under_its_alias() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");
    write_manifest(&workspace, serde_json::json!({}));
    install_summary(pacquet);
    write_manifest(&workspace, serde_json::json!({ "aliased": "npm:@pnpm.e2e/foo@100.1.0" }));

    assert_eq!(
        install_summary(pnpm_at(&workspace)).as_deref(),
        Some("dependencies:\n+ aliased <- @pnpm.e2e/foo 100.1.0"),
    );

    drop((root, mock_instance));
}

/// The install resolves an unsupported optional dependency and leaves it
/// uninstalled, so the summary must not claim otherwise.
#[test]
fn hoisted_install_does_not_report_an_optional_dependency_it_skipped() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "optionalDependencies": { "@pnpm.e2e/not-compatible-with-any-os": "*" },
        })
        .to_string(),
    )
    .expect("write package.json");

    assert_eq!(install_summary(pacquet), None);
    assert!(!workspace.join("node_modules/@pnpm.e2e/not-compatible-with-any-os").exists());

    // The lockfile records what the last install resolved, so the entry is
    // still there for the next install that has work to do. Only the skip
    // that install recorded keeps it from reading as a package that has
    // gone away, which would put a removal on every install from here on.
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/foo": "100.0.0" },
            "optionalDependencies": { "@pnpm.e2e/not-compatible-with-any-os": "*" },
        })
        .to_string(),
    )
    .expect("write package.json");
    let output = install_output(pnpm_at(&workspace));
    assert_eq!(
        summary_of(&output, "dependencies:").as_deref(),
        Some("dependencies:\n+ @pnpm.e2e/foo 100.0.0"),
    );
    assert_eq!(summary_of(&output, "optionalDependencies:"), None);

    drop((root, mock_instance));
}

#[test]
fn hoisted_forced_install_keeps_skipping_an_incompatible_optional_dependency() {
    const PKG: &str = "@pnpm.e2e/not-compatible-with-any-os";
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "optionalDependencies": { PKG: "*" } }).to_string(),
    )
    .expect("write package.json");
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    pacquet
        .with_args(["install", "--force"])
        .assert()
        .success();
    let installed = workspace.join("node_modules").join(PKG);
    assert!(!installed.exists());

    drop((root, mock_instance));
}

#[test]
fn hoisted_install_reports_an_optional_dependency_it_stops_supporting() {
    const PKG: &str = "@pnpm.e2e/not-compatible-with-any-os";
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(
        &workspace,
        "nodeLinker: hoisted\nsupportedArchitectures:\n  os:\n    - this-os-does-not-exist\n",
    );
    write_manifest(&workspace, serde_json::json!({}));
    install_summary(pacquet);
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "optionalDependencies": { PKG: "*" } }).to_string(),
    )
    .expect("write package.json");

    assert_eq!(
        install_summary_of(pnpm_at(&workspace), "optionalDependencies:").as_deref(),
        Some(&*format!("optionalDependencies:\n+ {PKG} 1.0.0")),
    );

    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");
    assert_eq!(
        install_summary_of(pnpm_at(&workspace), "optionalDependencies:").as_deref(),
        Some(&*format!("optionalDependencies:\n- {PKG} 1.0.0")),
    );
    let installed = workspace.join("node_modules").join(PKG);
    assert!(!installed.exists(), "the unsupported package must be gone: {installed:?}");

    drop((root, mock_instance));
}
