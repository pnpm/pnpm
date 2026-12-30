//! Which `pnpm-workspace.yaml` an install writes the
//! `minimumReleaseAgeExclude` entries it approves to.

use crate::_utils::{
    append_workspace_yaml_key,
    set_minimum_release_age,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_config::WorkspaceSettings;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::fs;

#[test]
fn members_with_their_own_lockfiles_write_excludes_to_the_workspace_manifest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "packages", "['packages/*']");
    append_workspace_yaml_key(&workspace, "sharedWorkspaceLockfile", false);
    append_workspace_yaml_key(&workspace, "minimumReleaseAgeStrict", false);
    set_minimum_release_age(&workspace, 60 * 24 * 365 * 100);
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#)
        .expect("write the root package.json");
    let members =
        [("member-a", "@pnpm.e2e/bravo-dep"), ("member-b", "@pnpm.e2e/hello-world-js-bin")];
    for (member, dependency) in members {
        let member_dir = workspace.join("packages").join(member);
        fs::create_dir_all(&member_dir).expect("create the member directory");
        let manifest = serde_json::json!({
            "name": member,
            "version": "1.0.0",
            "dependencies": { dependency: "1.0.0" },
        });
        fs::write(member_dir.join("package.json"), manifest.to_string())
            .expect("write the member package.json");
    }

    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();

    for (member, _) in members {
        let member_dir = workspace.join("packages").join(member);
        assert!(member_dir.join("pnpm-lock.yaml").exists(), "{member} has its own lockfile");
        assert!(
            !member_dir.join("pnpm-workspace.yaml").exists(),
            "{member} must not get a workspace manifest",
        );
    }
    let mut excludes = WorkspaceSettings::load_at(&workspace)
        .expect("read the workspace manifest")
        .expect("the workspace manifest exists")
        .minimum_release_age_exclude
        .expect("the install recorded exclusions");
    excludes.sort();
    assert_eq!(excludes, ["@pnpm.e2e/bravo-dep@1.0.0", "@pnpm.e2e/hello-world-js-bin@1.0.0"]);

    drop((root, npmrc_info));
}
