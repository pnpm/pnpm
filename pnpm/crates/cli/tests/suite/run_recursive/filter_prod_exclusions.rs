use super::sorted_lines;
use crate::_utils::append_line_script;
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
};

fn setup_filter_prod_workspace(workspace: &Path) {
    let root_manifest = check_records_package("ws-root", "ran.log");
    let mut app = check_records_package("app", "../../ran.log");
    app["dependencies"] = json!({ "lib-a": "workspace:*" });
    app["devDependencies"] = json!({ "lib-dev": "workspace:*" });
    let packages = [
        ("app", app),
        ("lib-a", check_records_package("lib-a", "../../ran.log")),
        ("lib-dev", check_records_package("lib-dev", "../../ran.log")),
        ("unrelated", check_records_package("unrelated", "../../ran.log")),
    ];
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), root_manifest.to_string())
        .expect("write root package.json");
    for (name, manifest) in packages {
        let dir = workspace.join("packages").join(name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
}

fn check_records_package(name: &str, relative_log_path: &str) -> Value {
    json!({
        "name": name,
        "version": "1.0.0",
        "scripts": {
            "check": append_line_script(name, relative_log_path),
        },
    })
}

#[test]
fn recursive_run_filter_prod_with_regular_exclusion_excludes_target_and_unrelated() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    setup_filter_prod_workspace(&workspace);

    pacquet
        .with_args(["--filter-prod", "app...", "--filter", "!lib-a", "run", "check"])
        .assert()
        .success();

    assert_eq!(
        sorted_lines(&fs::read(workspace.join("ran.log")).expect("read ran.log")),
        vec!["app"],
    );
    drop(root);
}

#[test]
fn recursive_run_regular_inclusion_with_filter_prod_exclusion_subtracts_prod_closure() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    setup_filter_prod_workspace(&workspace);

    pacquet
        .with_args(["--filter", "app...", "--filter-prod", "!lib-a", "run", "check"])
        .assert()
        .success();

    assert_eq!(
        sorted_lines(&fs::read(workspace.join("ran.log")).expect("read ran.log")),
        vec!["app", "lib-dev"],
    );
    drop(root);
}

#[test]
fn recursive_run_leading_exclusion_reincluded_by_filter_prod_preserves_cli_order() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    setup_filter_prod_workspace(&workspace);

    pacquet
        .with_args(["--filter", "!{packages/*}", "--filter-prod", "app...", "run", "check"])
        .assert()
        .success();

    assert_eq!(
        sorted_lines(&fs::read(workspace.join("ran.log")).expect("read ran.log")),
        vec!["app", "lib-a", "ws-root"],
    );
    drop(root);
}

#[test]
fn recursive_run_selectors_split_across_subcommand_preserve_cli_order() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    setup_filter_prod_workspace(&workspace);

    pacquet
        .with_args(["--filter-prod", "app...", "run", "--filter", "!lib-a", "check"])
        .assert()
        .success();

    assert_eq!(
        sorted_lines(&fs::read(workspace.join("ran.log")).expect("read ran.log")),
        vec!["app"],
    );
    drop(root);
}
