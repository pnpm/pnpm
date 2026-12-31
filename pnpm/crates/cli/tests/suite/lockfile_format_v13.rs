//! Installing with `lockfile.format: v13`: the lockfile pnpm writes, a
//! frozen install from it, and 3-way `git merge-file` merges across
//! concurrent branch changes.

use crate::_utils::{
    pnpm_in,
    write_manifest_value,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_lockfile::Lockfile;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    fixtures::tarball_with_manifest,
};
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

mod peer_expansion;

#[test]
fn install_writes_the_v13_lockfile_and_a_frozen_install_reads_it() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    let manifest = json!({
        "name": "v13-project",
        "version": "0.0.0",
        "dependencies": {
            "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
        },
    });
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");

    pnpm_in(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read the lockfile");
    assert!(lockfile.starts_with("{\n\t\"lockfileVersion\": \"13.0\",\n"), "{lockfile}");
    assert!(lockfile.contains("\n\t\t\"@pnpm.e2e/pkg-with-1-dep@100.0.0\": {\n"), "{lockfile}");
    assert!(
        lockfile.contains("\n\t\t\t\t\"@pnpm.e2e/pkg-with-1-dep\": \"100.0.0\",\n"),
        "{lockfile}",
    );
    assert!(!lockfile.contains("snapshots"), "{lockfile}");

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();

    assert!(workspace.join("node_modules/@pnpm.e2e/pkg-with-1-dep/package.json").exists());
    assert_eq!(fs::read_to_string(&lockfile_path).expect("read the lockfile"), lockfile);

    drop(root);
}

#[test]
fn local_packages_with_an_ordinary_alias_of_a_peer_write_v13() {
    let consumer = json!({
        "name": "consumer",
        "version": "1.0.0",
        "peerDependencies": {"@pnpm.e2e/foo": "^100.0.0"},
        "dependencies": {"provider-copy": "npm:@pnpm.e2e/foo@100.0.0"},
    });
    for specifier in ["file:./consumer", "file:./consumer.tgz"] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
        let directory = workspace.join("consumer");
        fs::create_dir(&directory).expect("create consumer directory");
        write_manifest_value(&directory, &consumer);
        fs::write(workspace.join("consumer.tgz"), tarball_with_manifest(&consumer))
            .expect("write consumer tarball");
        write_manifest_value(
            &workspace,
            &json!({"dependencies": {"@pnpm.e2e/foo": "100.0.0", "consumer": specifier}}),
        );
        let config = workspace.join("pnpm-workspace.yaml");
        let peer_settings = "autoInstallPeers: false\n";
        fs::write(&config, peer_settings).expect("write peer settings");
        let fresh = install_and_read_lockfile(&workspace);
        let lockfile_path = workspace.join("pnpm-lock.yaml");
        let lockfile = fs::read_to_string(&lockfile_path).expect("read lockfile text");
        assert!(lockfile.contains(r#""lockfileVersion": "13.0""#), "{lockfile}");

        let mut v9 = fresh.clone();
        v9.settings.as_mut().unwrap().resolution = pnpm_lockfile::ResolutionSettings::default();
        v9.save_to_path_as(
            pnpm_lockfile::LockfileFormat::V9,
            &lockfile_path,
            pnpm_lockfile::SymlinkedLockfile::Refuse,
        )
        .expect("write v9 lockfile");

        let converted = install_and_read_lockfile(&workspace);
        let converted_text = fs::read_to_string(lockfile_path).expect("read lockfile text");
        assert!(converted_text.contains(r#""lockfileVersion": "13.0""#), "{converted_text}");
        assert_eq!(converted.importers, fresh.importers, "{specifier}");
        assert_eq!(converted.snapshots, fresh.snapshots, "{specifier}");
        drop(root);
    }
}

#[test]
fn rejects_unsupported_lockfile_settings() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    write_manifest_value(&workspace, &json!({ "name": "example" }));
    for setting in
        ["format: v9", "includeResolutionSettings: true", "includeResolutionSettings: false"]
    {
        fs::write(workspace.join("pnpm-workspace.yaml"), format!("lockfile:\n  {setting}\n"))
            .unwrap();
        let output = pnpm_in(&workspace)
            .with_args(["install", "--lockfile-only"])
            .output()
            .expect("run install with an unsupported lockfile setting");
        assert!(!output.status.success(), "{setting}: {output:?}");
    }
    drop(root);
}

#[test]
fn a_warm_install_converts_a_v9_lockfile() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    write_local_dependency(&workspace, "file:local");

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let v9_text = install_then_rewrite_as_v9(&workspace, &lockfile_path);
    assert!(!records_directory_inputs(&v9_text, &lockfile_path), "{v9_text}");
    assert!(v9_text.contains(r#""lockfileVersion": "9.0""#), "{v9_text}");

    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let text = fs::read_to_string(&lockfile_path).unwrap();
    assert!(records_directory_inputs(&text, &lockfile_path), "{text}");
    assert!(text.contains(r#""lockfileVersion": "13.0""#), "{text}");
    pnpm_in(&workspace)
        .with_args(["dedupe", "--check"])
        .assert()
        .success();
    drop(root);
}

#[test]
fn a_frozen_install_leaves_v9_conversion_to_the_next_install() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    write_manifest_value(&workspace, &json!({"scripts": {"check": "echo ok"}}));
    fs::write(workspace.join("pnpm-workspace.yaml"), "verifyDepsBeforeRun: error\n").unwrap();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let v9_text = install_then_rewrite_as_v9(&workspace, &lockfile_path);

    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&lockfile_path).unwrap(), v9_text);

    pnpm_in(&workspace)
        .with_args(["run", "check"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&lockfile_path).unwrap(), v9_text);

    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let converted = Lockfile::load_wanted_from_dir(&workspace).unwrap().unwrap();
    assert!(converted.is_next_format());
    drop(root);
}

#[test]
fn a_filtered_run_after_a_frozen_v9_install_keeps_sibling_records() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    let mut selected = json!({"name": "selected", "scripts": {"check": "echo ok"}});
    let mut sibling = json!({"name": "sibling"});
    write_state(
        &workspace,
        &BranchState {
            workspace_yaml: "packages:\n  - packages/*\nverifyDepsBeforeRun: error\n",
            projects: &[
                (".", json!({"dependencies": {"local": "link:local"}})),
                ("local", json!({"name": "local", "version": "1.0.0"})),
                ("packages/selected", selected.clone()),
                ("packages/sibling", sibling.clone()),
            ],
        },
    );
    install_then_rewrite_as_v9(&workspace, &workspace.join("pnpm-lock.yaml"));
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let records = || {
        let state = pnpm_workspace_state::load_workspace_state(&workspace).unwrap().unwrap();
        assert_eq!(state.settings.lockfile_format.as_deref(), Some("v9"));
        state.validation.unwrap().manifests
    };
    let before = records();
    selected["description"] = "edited".into();
    sibling["description"] = "edited".into();
    write_manifest_value(&workspace.join("packages/selected"), &selected);
    write_manifest_value(&workspace.join("packages/sibling"), &sibling);
    pnpm_in(&workspace)
        .with_args(["--filter", "selected", "run", "check"])
        .assert()
        .success();

    let after = records();
    assert_ne!(after["packages/selected"], before["packages/selected"]);
    assert_eq!(after["packages/sibling"], before["packages/sibling"]);
    drop(root);
}

#[test]
fn ci_reuses_a_frozen_v9_install_until_conversion_is_requested() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    write_local_dependency(&workspace, "link:local");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let v9_text = install_then_rewrite_as_v9(&workspace, &lockfile_path);

    let install = || pnpm_in(&workspace).with_env("PNPM_CONFIG_CI", "true").with_arg("install");
    install().assert().success();
    let repeat = install()
        .with_env("TRACE", "pnpm::install=debug")
        .assert()
        .success();
    let trace = crate::repeat_install_records::combined_output(repeat.get_output());
    assert!(trace.contains(crate::repeat_install_records::TAKEN_BEFORE_SETUP), "{trace}");
    assert_eq!(fs::read_to_string(&lockfile_path).unwrap(), v9_text);

    install()
        .with_arg("--no-frozen-lockfile")
        .assert()
        .success();
    let converted = Lockfile::load_wanted_from_dir(&workspace).unwrap().unwrap();
    assert!(converted.is_next_format());
    drop(root);
}

fn write_local_dependency(workspace: &Path, specifier: &str) {
    let local = workspace.join("local");
    fs::create_dir(&local).unwrap();
    write_manifest_value(&local, &json!({"name": "local", "version": "1.0.0"}));
    write_manifest_value(workspace, &json!({"dependencies": {"local": specifier}}));
    fs::write(workspace.join("pnpm-workspace.yaml"), "").unwrap();
}

fn install_then_rewrite_as_v9(workspace: &Path, lockfile_path: &Path) -> String {
    pnpm_in(workspace)
        .with_arg("install")
        .assert()
        .success();
    let parsed = Lockfile::load_wanted_from_dir(workspace).unwrap().unwrap();
    parsed
        .save_to_path_as(
            pnpm_lockfile::LockfileFormat::V9,
            lockfile_path,
            pnpm_lockfile::SymlinkedLockfile::Refuse,
        )
        .unwrap();
    fs::read_to_string(lockfile_path).unwrap()
}

fn install_and_read_lockfile(workspace: &Path) -> Lockfile {
    pnpm_in(workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    Lockfile::load_wanted_from_dir(workspace)
        .expect("parse the lockfile")
        .expect("install wrote a lockfile")
}

struct BranchState<'a> {
    workspace_yaml: &'a str,
    projects: &'a [(&'a str, Value)],
}

fn write_state(workspace: &Path, state: &BranchState<'_>) {
    let _ = fs::remove_file(workspace.join("pnpm-lock.yaml"));
    let _ = fs::remove_dir_all(workspace.join("node_modules"));
    let _ = fs::remove_dir_all(workspace.join("packages"));
    let workspace_yaml = format!("lockfile:\n  format: v13\n{}", state.workspace_yaml);
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml)
        .expect("write pnpm-workspace.yaml");
    for (dir, manifest) in state.projects {
        let project_dir = if *dir == "." { workspace.to_path_buf() } else { workspace.join(dir) };
        fs::create_dir_all(&project_dir).expect("create project directory");
        fs::write(project_dir.join("package.json"), manifest.to_string())
            .expect("write package.json");
    }
}

fn install_v13_state(workspace: &Path, state: &BranchState<'_>) -> String {
    write_state(workspace, state);
    pnpm_in(workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml")
}

fn git_merge_lockfiles(temp_dir: &Path, base: &str, branch_a: &str, branch_b: &str) -> String {
    let base_path = temp_dir.join("base.yaml");
    let a_path = temp_dir.join("a.yaml");
    let b_path = temp_dir.join("b.yaml");
    fs::write(&base_path, base).expect("write base lockfile");
    fs::write(&a_path, branch_a).expect("write branch A lockfile");
    fs::write(&b_path, branch_b).expect("write branch B lockfile");
    let output = Command::new("git")
        .with_args(["merge-file", "-p"])
        .with_arg(&a_path)
        .with_arg(&base_path)
        .with_arg(&b_path)
        .output()
        .expect("run git merge-file");
    let merged = String::from_utf8(output.stdout).expect("utf8 merged lockfile");
    assert!(output.status.success(), "expected clean 3-way git merge, got conflict:\n{merged}");
    merged
}

fn assert_clean_v13_git_merge(
    base: &BranchState<'_>,
    branch_a: &BranchState<'_>,
    branch_b: &BranchState<'_>,
    expected_merged: &BranchState<'_>,
) {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    let base_lockfile = install_v13_state(&workspace, base);
    let a_lockfile = install_v13_state(&workspace, branch_a);
    let b_lockfile = install_v13_state(&workspace, branch_b);
    let expected_lockfile = install_v13_state(&workspace, expected_merged);

    let merged_lockfile =
        git_merge_lockfiles(root.path(), &base_lockfile, &a_lockfile, &b_lockfile);
    eprintln!("merged_lockfile:\n{merged_lockfile}\nexpected_lockfile:\n{expected_lockfile}");
    assert_eq!(merged_lockfile, expected_lockfile);

    write_state(&workspace, expected_merged);
    fs::write(workspace.join("pnpm-lock.yaml"), &merged_lockfile).expect("write merged lockfile");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();

    drop(root);
}

#[test]
fn git_merge_bumping_adjacent_ranged_dependencies_merges_cleanly() {
    let project = |bar: &str, dep: &str| {
        json!({
            "name": "v13-merge",
            "version": "0.0.0",
            "dependencies": {
                "@pnpm.e2e/bar": bar,
                "@pnpm.e2e/dep-of-pkg-with-1-dep": dep,
            },
        })
    };
    assert_clean_v13_git_merge(
        &BranchState { workspace_yaml: "", projects: &[(".", project("~100.0.0", "~100.0.0"))] },
        &BranchState { workspace_yaml: "", projects: &[(".", project("^100.1.0", "~100.0.0"))] },
        &BranchState { workspace_yaml: "", projects: &[(".", project("~100.0.0", "^100.1.0"))] },
        &BranchState { workspace_yaml: "", projects: &[(".", project("^100.1.0", "^100.1.0"))] },
    );
}

#[test]
fn git_merge_bumping_ranged_dependency_and_adding_adjacent_dependency_merges_cleanly() {
    assert_clean_v13_git_merge(
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/bar": "~100.0.0",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/bar": "^100.1.0",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/bar": "~100.0.0",
                        "@pnpm.e2e/foo": "100.0.0",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/bar": "^100.1.0",
                        "@pnpm.e2e/foo": "100.0.0",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
    );
}

#[test]
fn git_merge_bumping_adjacent_catalog_entries_merges_cleanly() {
    let manifest = json!({
        "name": "v13-catalog-merge",
        "version": "0.0.0",
        "dependencies": {
            "@pnpm.e2e/bar": "catalog:",
            "@pnpm.e2e/foo": "catalog:",
        },
    });
    let catalog = |bar: &str, foo: &str| -> String {
        format!("catalog:\n  '@pnpm.e2e/bar': {bar}\n  '@pnpm.e2e/foo': {foo}\n")
    };
    let base_yaml = catalog("~100.0.0", "~100.0.0");
    let a_yaml = catalog("^100.1.0", "~100.0.0");
    let b_yaml = catalog("~100.0.0", "^100.1.0");
    let merged_yaml = catalog("^100.1.0", "^100.1.0");
    assert_clean_v13_git_merge(
        &BranchState { workspace_yaml: &base_yaml, projects: &[(".", manifest.clone())] },
        &BranchState { workspace_yaml: &a_yaml, projects: &[(".", manifest.clone())] },
        &BranchState { workspace_yaml: &b_yaml, projects: &[(".", manifest.clone())] },
        &BranchState { workspace_yaml: &merged_yaml, projects: &[(".", manifest)] },
    );
}

#[test]
fn git_merge_bumping_peer_and_binding_adjacent_optional_peer_merges_cleanly() {
    assert_clean_v13_git_merge(
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-peer-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/abc-optional-peers": "1.0.0",
                        "@pnpm.e2e/peer-a": "~1.0.0",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-peer-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/abc-optional-peers": "1.0.0",
                        "@pnpm.e2e/peer-a": "^1.0.1",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-peer-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/abc-optional-peers": "1.0.0",
                        "@pnpm.e2e/peer-a": "~1.0.0",
                        "@pnpm.e2e/peer-b": "1.0.0",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
        &BranchState {
            workspace_yaml: "",
            projects: &[(
                ".",
                json!({
                    "name": "v13-peer-merge",
                    "version": "0.0.0",
                    "dependencies": {
                        "@pnpm.e2e/abc-optional-peers": "1.0.0",
                        "@pnpm.e2e/peer-a": "^1.0.1",
                        "@pnpm.e2e/peer-b": "1.0.0",
                        "@pnpm.e2e/qar": "100.0.0",
                    },
                }),
            )],
        },
    );
}

#[test]
fn git_merge_peer_provider_bump_and_new_consumer_produces_valid_lockfile() {
    let ws = "packages:\n  - packages/*\n";
    let root = json!({ "name": "root", "private": true });
    let pkg_a = |peer_a: &str| {
        json!({
            "name": "pkg-a",
            "version": "0.0.0",
            "dependencies": {
                "@pnpm.e2e/abc-optional-peers": "1.0.0",
                "@pnpm.e2e/peer-a": peer_a,
            },
        })
    };
    let pkg_b_empty = json!({ "name": "pkg-b", "version": "0.0.0" });
    let pkg_b_consumer = json!({
        "name": "pkg-b",
        "version": "0.0.0",
        "dependencies": {
            "@pnpm.e2e/abc-optional-peers": "1.0.0",
        },
    });
    assert_clean_v13_git_merge(
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root.clone()),
                ("packages/a", pkg_a("1.0.0")),
                ("packages/b", pkg_b_empty.clone()),
            ],
        },
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root.clone()),
                ("packages/a", pkg_a("1.0.1")),
                ("packages/b", pkg_b_empty),
            ],
        },
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root.clone()),
                ("packages/a", pkg_a("1.0.0")),
                ("packages/b", pkg_b_consumer.clone()),
            ],
        },
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root),
                ("packages/a", pkg_a("1.0.1")),
                ("packages/b", pkg_b_consumer),
            ],
        },
    );
}

#[test]
fn git_merge_adding_workspace_project_and_bumping_adjacent_project_merges_cleanly() {
    let ws = "packages:\n  - packages/*\n";
    let root = json!({ "name": "root", "private": true });
    let pkg_a = json!({ "name": "pkg-a", "version": "0.0.0" });
    let pkg_b = json!({
        "name": "pkg-b",
        "version": "0.0.0",
        "dependencies": {
            "@pnpm.e2e/qar": "100.0.0",
        },
    });
    let pkg_c = |foo: &str| {
        json!({
            "name": "pkg-c",
            "version": "0.0.0",
            "dependencies": {
                "@pnpm.e2e/foo": foo,
            },
        })
    };
    assert_clean_v13_git_merge(
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root.clone()),
                ("packages/a", pkg_a.clone()),
                ("packages/c", pkg_c("100.0.0")),
            ],
        },
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root.clone()),
                ("packages/a", pkg_a.clone()),
                ("packages/b", pkg_b.clone()),
                ("packages/c", pkg_c("100.0.0")),
            ],
        },
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root.clone()),
                ("packages/a", pkg_a.clone()),
                ("packages/c", pkg_c("100.1.0")),
            ],
        },
        &BranchState {
            workspace_yaml: ws,
            projects: &[
                (".", root),
                ("packages/a", pkg_a),
                ("packages/b", pkg_b),
                ("packages/c", pkg_c("100.1.0")),
            ],
        },
    );
}

#[test]
fn directory_input_record_rejects_a_range_edit_that_keeps_the_locked_version() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    fs::create_dir(workspace.join("local")).expect("create directory dependency");
    fs::write(workspace.join("pnpm-workspace.yaml"), "lockfile:\n  format: v13\n")
        .expect("write config");
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "consumer", "dependencies": { "local": "file:./local" }
        })
        .to_string(),
    )
    .expect("write consumer");
    let local = workspace.join("local/package.json");
    fs::write(
        &local,
        json!({ "name": "local", "dependencies": {
            "@pnpm.e2e/foo": "100.0.0"
        }})
        .to_string(),
    )
    .expect("write directory manifest");
    pnpm_in(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let original = fs::read_to_string(&lockfile_path).expect("read lockfile");
    assert!(records_directory_inputs(&original, &lockfile_path), "{original}");
    fs::write(
        &local,
        json!({ "name": "local", "dependencies": {
            "@pnpm.e2e/foo": "^100.0.0"
        }})
        .to_string(),
    )
    .expect("change declared range");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove modules");
    let output = pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=append-only"])
        .output()
        .expect("run frozen install");
    assert!(!output.status.success(), "{output:?}");
    pnpm_in(&workspace)
        .with_args(["install", "--no-frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();
    let updated = fs::read_to_string(&lockfile_path).expect("read updated lockfile");
    assert_ne!(updated, original);
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove modules again");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();
    let mut legacy = pnpm_lockfile::Lockfile::parse(&updated, &lockfile_path)
        .expect("parse v13 lockfile")
        .expect("lockfile content");
    for metadata in legacy.packages
        .as_mut()
        .expect("packages")
        .values_mut()
    {
        metadata.specifiers = None;
    }
    let legacy_text = legacy.to_yaml_string().expect("write legacy directory entry");
    fs::write(&lockfile_path, &legacy_text).expect("save lockfile without input records");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove modules for fallback");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&lockfile_path).expect("read fallback lockfile"), legacy_text);
    fs::write(
        &local,
        json!({ "name": "local", "dependencies": {
            "@pnpm.e2e/foo": "100.1.0"
        }})
        .to_string(),
    )
    .expect("change a legacy entry's dependency");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=append-only"])
        .assert()
        .failure();
    drop(root);
}

#[test]
fn directory_input_matrix() {
    for hook in ["none", "extensions", "pnpmfile"] {
        for location in ["workspace", "workspace-path", "file", "publish"] {
            for (layout, selection) in [
                (LockfileLayout::Shared, Selection::Filtered),
                (LockfileLayout::Shared, Selection::All),
                (LockfileLayout::PerProject, Selection::Filtered),
                (LockfileLayout::PerProject, Selection::All),
            ] {
                directory_input_case(hook, location, layout, selection);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum LockfileLayout {
    Shared,
    PerProject,
}

#[derive(Debug, Clone, Copy)]
enum Selection {
    Filtered,
    All,
}

fn directory_input_case(hook: &str, location: &str, layout: LockfileLayout, selection: Selection) {
    eprintln!("hook={hook} location={location} layout={layout:?} selection={selection:?}");
    let shared = matches!(layout, LockfileLayout::Shared);
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    let directory = match location {
        "workspace" | "publish" => "packages/local",
        "workspace-path" => "external/local",
        "file" => "../external/local",
        _ => unreachable!(),
    };
    let spec = match location {
        "workspace" | "publish" => "workspace:*",
        "workspace-path" => "workspace:../../external/local",
        "file" => "file:../../../external/local",
        _ => unreachable!(),
    };
    let mut config = format!(
        "lockfile:\n  format: v13\npackages:\n  - 'packages/*'\nsharedWorkspaceLockfile: {shared}\ninjectWorkspacePackages: true\ndedupeInjectedDeps: false\n",
    );
    if hook == "extensions" {
        config.push_str("packageExtensions:\n  'local@*':\n    dependencies:\n      '@pnpm.e2e/bar': '100.0.0'\n");
    }
    fs::write(workspace.join("pnpm-workspace.yaml"), config).expect("write workspace config");
    if hook == "pnpmfile" {
        fs::write(workspace.join(".pnpmfile.cjs"),
            "module.exports = { hooks: { readPackage(pkg) { if (pkg.name === 'local') pkg.dependencies['@pnpm.e2e/bar'] = '100.0.0'; return pkg } } }\n")
            .expect("write package hook");
    }
    fs::write(workspace.join("package.json"), json!({ "name": "root" }).to_string())
        .expect("write root");
    let app = workspace.join("packages/app");
    fs::create_dir_all(&app).expect("create consumer");
    fs::write(
        app.join("package.json"),
        json!({
            "name": "app", "dependencies": { "local": spec }
        })
        .to_string(),
    )
    .expect("write consumer");
    let local = workspace.join(directory);
    fs::create_dir_all(&local).expect("create local package");
    let mut manifest = json!({
        "name": "local", "version": "1.0.0", "dependencies": { "@pnpm.e2e/foo": "100.0.0" }
    });
    if location == "publish" {
        manifest["publishConfig"] = json!({ "directory": "dist" });
        fs::create_dir(local.join("dist")).expect("create publish directory");
    }
    fs::write(local.join("package.json"), manifest.to_string()).expect("write local manifest");
    let selection = match selection {
        Selection::Filtered => vec!["--filter", "app"],
        Selection::All => Vec::new(),
    };
    pnpm_in(&workspace)
        .with_args(&selection)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    let lockfile_path = match layout {
        LockfileLayout::Shared => workspace.join("pnpm-lock.yaml"),
        LockfileLayout::PerProject => app.join("pnpm-lock.yaml"),
    };
    let original = fs::read_to_string(&lockfile_path).expect("read lockfile");
    assert!(records_directory_inputs(&original, &lockfile_path), "{original}");
    if hook != "none" {
        let lockfile = pnpm_lockfile::Lockfile::parse(&original, &lockfile_path)
            .expect("parse lockfile")
            .expect("lockfile content");
        let metadata = lockfile.packages
            .as_ref()
            .expect("packages")
            .values()
            .find(|metadata| {
                matches!(metadata.resolution, pnpm_lockfile::LockfileResolution::Directory(_))
            })
            .expect("directory package");
        assert_eq!(
            metadata.specifiers
                .as_ref()
                .expect("recorded inputs")
                .dependencies
                .as_ref()
                .expect("dependencies")
                .get("@pnpm.e2e/bar")
                .map(String::as_str),
            Some("100.0.0"),
        );
    }
    pnpm_in(&workspace)
        .with_args(&selection)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();
    manifest["dependencies"]["@pnpm.e2e/foo"] = json!("^100.0.0");
    fs::write(local.join("package.json"), manifest.to_string()).expect("edit local range");
    pnpm_in(&workspace)
        .with_args(&selection)
        .with_args(["install", "--frozen-lockfile", "--reporter=append-only"])
        .assert()
        .failure();
    pnpm_in(&workspace)
        .with_args(&selection)
        .with_args(["install", "--no-frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();
    assert_ne!(fs::read_to_string(&lockfile_path).expect("read changed lockfile"), original);
    pnpm_in(&workspace)
        .with_args(&selection)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();
    drop(root);
}

#[test]
fn recorded_directory_inputs_still_check_workspace_target_versions() {
    for spec in ["workspace:^1", "^1"] {
        recorded_directory_target_case(spec);
    }
}

fn recorded_directory_target_case(spec: &str) {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "lockfile:\n  format: v13\npackages:\n  - 'packages/*'\ninjectWorkspacePackages: true\ndedupeInjectedDeps: false\nlinkWorkspacePackages: deep\n",
    )
    .expect("write workspace config");
    for (directory, manifest) in [
        (".", json!({ "name": "root", "dependencies": { "local": "workspace:*" } })),
        (
            "packages/local",
            json!({ "name": "local", "version": "1.0.0", "dependencies": { "host": spec } }),
        ),
        ("packages/host", json!({ "name": "host", "version": "1.0.0" })),
    ] {
        let directory = workspace.join(directory);
        fs::create_dir_all(&directory).expect("create project");
        fs::write(directory.join("package.json"), manifest.to_string()).expect("write project");
    }
    pnpm_in(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    fs::write(
        workspace.join("packages/host/package.json"),
        json!({ "name": "host", "version": "2.0.0" }).to_string(),
    )
    .expect("change target version");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=append-only"])
        .assert()
        .failure();
    drop(root);
}

#[test]
fn recorded_inputs_cover_a_directory_beneath_a_registry_package() {
    let fixture = crate::_utils::WorkspaceFixture::new();
    fixture.append_workspace_yaml("lockfile:\n  format: v13\ninjectWorkspacePackages: true\ndedupeInjectedDeps: false\npackageExtensions:\n  '@pnpm.e2e/pkg-with-1-dep':\n    dependencies:\n      local: workspace:./local\n");
    fixture.write_root_manifest(
        "root",
        crate::_utils::ManifestDeps {
            prod: &[("@pnpm.e2e/pkg-with-1-dep", "100.0.0")],
            ..crate::_utils::ManifestDeps::default()
        },
    );
    let local = fixture.workspace.join("local");
    fs::create_dir(&local).expect("create nested directory");
    let manifest_path = local.join("package.json");
    fs::write(
        &manifest_path,
        json!({ "name": "local", "version": "1.0.0", "dependencies": {
            "@pnpm.e2e/foo": "100.0.0"
        }})
        .to_string(),
    )
    .expect("write directory manifest");
    pnpm_in(&fixture.workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    fs::write(
        &manifest_path,
        json!({ "name": "local", "version": "1.0.0", "dependencies": {
            "@pnpm.e2e/foo": "^100.0.0"
        }})
        .to_string(),
    )
    .expect("change nested directory range");
    pnpm_in(&fixture.workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=append-only"])
        .assert()
        .failure();
}

/// Whether every directory package of the lockfile `text` records the
/// dependencies its manifest declares.
fn records_directory_inputs(text: &str, path: &std::path::Path) -> bool {
    pnpm_lockfile::Lockfile::parse(text, path)
        .expect("parse lockfile")
        .expect("lockfile content")
        .packages
        .expect("packages")
        .values()
        .filter(|metadata| {
            matches!(metadata.resolution, pnpm_lockfile::LockfileResolution::Directory(_))
        })
        .all(|metadata| metadata.specifiers.is_some())
}
