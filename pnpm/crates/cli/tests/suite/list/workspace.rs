use super::{
    DEP,
    HELLO,
    LEGEND,
    PKG,
    canonical,
    pnpm_in,
    recursive_project_names,
    run_ok,
    setup_registry,
    write_workspace,
};
use assert_cmd::cargo::CommandCargoExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process::Command,
};

#[test]
fn recursive_json_combines_projects_with_separate_lockfiles() {
    let (_root, workspace, _registry) = setup_registry();
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let registry_config = fs::read_to_string(&workspace_yaml).unwrap();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "dependencies": { PKG: "100.0.0" } })),
            ("project-2", json!({ "name": "project-2", "dependencies": { HELLO: "1.0.0" } })),
        ],
    );
    let mut yaml = fs::read_to_string(&workspace_yaml).unwrap();
    yaml.push_str(&registry_config);
    yaml.push_str("sharedWorkspaceLockfile: false\n");
    fs::write(workspace_yaml, yaml).unwrap();
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["-r", "--filter", "project-*", "list", "--json"]);
    let projects: Vec<Value> =
        serde_json::from_str(&output).expect("one JSON array for all projects");
    assert_eq!(projects.len(), 2);
    assert_eq!(projects[0]["name"], "project-1");
    assert_eq!(projects[0]["path"], canonical(&workspace.join("packages/project-1")));
    assert_eq!(projects[0]["dependencies"][PKG]["version"], "100.0.0");
    assert_eq!(projects[1]["name"], "project-2");
    assert_eq!(projects[1]["path"], canonical(&workspace.join("packages/project-2")));
    assert_eq!(projects[1]["dependencies"][HELLO]["version"], "1.0.0");

    let output =
        run_ok(&workspace, &["-r", "--filter", "project-?", "list", "--json", "--depth", "-1"]);
    let projects: Vec<Value> = serde_json::from_str(&output).unwrap();
    assert_eq!(projects.len(), 2, "? must match one character in package-name filters");
    assert_eq!(projects[0]["name"], "project-1");
    assert_eq!(projects[1]["name"], "project-2");

    let output =
        run_ok(&workspace, &["-r", "--filter", "project-*", "list", "--json", "--depth", "-1"]);
    let projects: Vec<Value> = serde_json::from_str(&output).unwrap();
    dbg!(&projects);
    assert_eq!(
        projects,
        vec![
            json!({ "name": "project-1", "path": canonical(&workspace.join("packages/project-1")), "private": false }),
            json!({ "name": "project-2", "path": canonical(&workspace.join("packages/project-2")), "private": false }),
        ],
    );

    let output = run_ok(&workspace, &["-r", "--filter", "project-2", "list", "--json", "--long"]);
    let projects: Vec<Value> = serde_json::from_str(&output).unwrap();
    dbg!(&projects);
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["name"], "project-2");
    assert_eq!(projects[0]["dependencies"][HELLO]["version"], "1.0.0");
    assert_eq!(
        canonical(Path::new(projects[0]["dependencies"][HELLO]["path"].as_str().unwrap())),
        canonical(&workspace.join("packages/project-2/node_modules").join(HELLO)),
    );
    assert_eq!(
        projects[0]["dependencies"][HELLO]["description"],
        "A package with a hello world js bin",
    );

    let output = run_ok(&workspace, &["-r", "--filter", "project-*", "list", PKG, "--json"]);
    let projects: Vec<Value> = serde_json::from_str(&output).unwrap();
    assert_eq!(projects.len(), 2);
    assert_eq!(projects[0]["dependencies"][PKG]["version"], "100.0.0");
    assert_eq!(projects[1].get("dependencies"), None);

    let parseable = run_ok(&workspace, &["-r", "--filter", "project-*", "list", "--parseable"]);
    let both_formats =
        run_ok(&workspace, &["-r", "--filter", "project-*", "list", "--parseable", "--json"]);
    assert_eq!(both_formats, parseable);
}

#[test]
fn recursive_list_uses_each_projects_modules_directory() {
    let (_root, workspace, _registry) = setup_registry();
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let registry_config = fs::read_to_string(&workspace_yaml).unwrap();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "dependencies": { HELLO: "1.0.0" } })),
            ("project-2", json!({ "name": "project-2", "dependencies": { HELLO: "1.0.0" } })),
        ],
    );
    let mut yaml = fs::read_to_string(&workspace_yaml).unwrap();
    yaml.push_str(&registry_config);
    yaml.push_str("sharedWorkspaceLockfile: false\npackageConfigs:\n  project-1:\n    modulesDir: custom_modules\n");
    fs::write(workspace_yaml, yaml).unwrap();
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["-r", "--filter", "project-*", "list", "--json", "--long"]);
    let projects: Vec<Value> = serde_json::from_str(&output).unwrap();
    dbg!(&projects);
    assert_eq!(projects.len(), 2);
    for (project, modules_path) in projects
        .iter()
        .zip(["packages/project-1/custom_modules", "packages/project-2/node_modules"])
    {
        assert_eq!(
            canonical(Path::new(project["dependencies"][HELLO]["path"].as_str().unwrap())),
            canonical(&workspace.join(modules_path).join(HELLO)),
        );
        assert_eq!(
            project["dependencies"][HELLO]["description"],
            "A package with a hello world js bin",
        );
    }

    let output = run_ok(&workspace, &["-r", "--filter", "project-*", "list", "--long"]);
    eprintln!("long output: {output}");
    assert_eq!(output.matches("A package with a hello world js bin").count(), 2);

    let output = run_ok(&workspace, &["-r", "--filter", "project-*", "list", "--parseable"]);
    eprintln!("parseable output: {output}");
    let paths: Vec<_> = output
        .lines()
        .filter(|line| !line.is_empty())
        .map(Path::new)
        .map(canonical)
        .collect();
    dbg!(&paths);
    assert_eq!(
        paths,
        vec![
            canonical(&workspace.join("packages/project-1")),
            canonical(&workspace.join("packages/project-1/custom_modules").join(HELLO)),
            canonical(&workspace.join("packages/project-2")),
            canonical(&workspace.join("packages/project-2/node_modules").join(HELLO)),
        ],
    );
}

#[test]
fn recursive_list_depth_minus_one_json_lists_workspace_projects() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            (
                "project-1",
                json!({
                    "name": "project-1",
                    "version": "1.0.0",
                    "scripts": { ".test": "jest" },
                }),
            ),
            (
                "project-2",
                json!({
                    "name": "project-2",
                    "version": "1.0.0",
                    "scripts": { ".test": "jest" },
                }),
            ),
        ],
    );

    let names = recursive_project_names(pacquet, &[]);
    assert_eq!(
        names,
        BTreeSet::from(["project-1".to_string(), "project-2".to_string(), "root".to_string()]),
    );

    drop(root);
}

/// `--fail-if-no-match` is a universal flag, not an `sbom` one: any
/// filtered command ends with exit code 1 when its selectors select no
/// workspace project.
#[test]
fn fail_if_no_match_exits_non_zero_when_the_filter_matches_nothing() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", json!({ "name": "project-1", "version": "1.0.0" }))],
    );

    let output = pacquet
        .with_arg("list")
        .with_arg("--filter=not-exists")
        .with_arg("--fail-if-no-match")
        .output()
        .expect("spawn pacquet list");

    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("No projects matched the filters in"), "stdout:\n{stdout}");

    drop(root);
}

/// `failIfNoMatch` in `pnpm-workspace.yaml` is the setting half of
/// `--fail-if-no-match`, and `--no-fail-if-no-match` turns it back off.
#[test]
fn fail_if_no_match_setting_is_read_from_the_workspace_manifest() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[("project-1", json!({ "name": "project-1", "version": "1.0.0" }))],
    );
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nfailIfNoMatch: true\n",
    )
    .expect("write pnpm-workspace.yaml");
    let list_unmatched = |extra_args: &[&str]| {
        pnpm_in(&workspace, ["list", "--filter=not-exists"].iter().chain(extra_args))
            .output()
            .expect("spawn pacquet list")
    };

    let output = list_unmatched(&[]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );

    let output = list_unmatched(&["--no-fail-if-no-match"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );

    drop(root);
}

#[test]
fn list_is_recursive_by_default_inside_workspace() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0" })),
            ("project-2", json!({ "name": "project-2", "version": "1.0.0" })),
        ],
    );

    let output = pacquet
        .with_arg("list")
        .with_arg("--depth")
        .with_arg("-1")
        .with_arg("--json")
        .output()
        .expect("spawn pacquet list");

    assert!(
        output.status.success(),
        "list should succeed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let packages: Vec<Value> = serde_json::from_slice(&output.stdout).expect("parse list JSON");
    let names: BTreeSet<String> = packages
        .iter()
        .map(|pkg| {
            pkg["name"]
                .as_str()
                .expect("package name")
                .to_string()
        })
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(["project-1".to_string(), "project-2".to_string(), "root".to_string()]),
    );

    drop(root);
}

#[test]
fn list_inside_workspace_package_scopes_to_current_project() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0" })),
            ("project-2", json!({ "name": "project-2", "version": "1.0.0" })),
        ],
    );

    let output =
        run_ok(&workspace.join("packages/project-1"), &["list", "--depth", "-1", "--json"]);
    let packages: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0]["name"], "project-1");

    let recursive_output =
        run_ok(&workspace.join("packages/project-1"), &["list", "-r", "--depth", "-1", "--json"]);
    let recursive_packages: Vec<Value> =
        serde_json::from_str(&recursive_output).expect("parse recursive list JSON");
    assert_eq!(recursive_packages.len(), 3);

    drop(root);
}

#[test]
fn recursive_list_depth_minus_one_json_keeps_project_only_output_with_package_params() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            ("project-1", json!({ "name": "project-1", "version": "1.0.0" })),
            ("project-2", json!({ "name": "project-2", "version": "1.0.0" })),
        ],
    );

    let names = recursive_project_names(pacquet, &["does-not-exist"]);
    assert_eq!(
        names,
        BTreeSet::from(["project-1".to_string(), "project-2".to_string(), "root".to_string()]),
    );

    drop(root);
}

/// Files matching the `changedFilesIgnorePattern` workspace setting
/// don't count as changes for a `[<since>]` filter, and an empty
/// `--changed-files-ignore-pattern=` CLI override disables the yaml patterns.
#[test]
fn changed_files_ignore_pattern_is_respected() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let projects = [
        "project-1-no-changes",
        "project-2-change-is-never-ignored",
        "project-3-ignored-by-pattern",
        "project-4-ignored-by-pattern",
        "project-5-ignored-by-pattern",
    ];
    for name in projects {
        let dir = workspace.join(name);
        fs::create_dir_all(&dir).expect("create project dir");
        fs::write(
            dir.join("package.json"),
            json!({ "name": name, "version": "1.0.0" }).to_string(),
        )
        .expect("write package.json");
    }
    let unicode_projects = [("中文", "project-chinese"), ("한글", "project-korean")];
    for (dir_name, name) in unicode_projects {
        let dir = workspace.join(dir_name);
        fs::create_dir_all(&dir).expect("create Unicode project dir");
        fs::write(
            dir.join("package.json"),
            json!({ "name": name, "version": "1.0.0" }).to_string(),
        )
        .expect("write package.json");
        fs::write(dir.join("index.js"), "original").expect("write tracked file");
    }
    let write_workspace_yaml = |extra: &str| {
        fs::write(workspace.join("pnpm-workspace.yaml"), format!("packages:\n  - '*'\n{extra}"))
            .expect("write pnpm-workspace.yaml");
    };
    write_workspace_yaml("");

    let git = |args: &[&str]| {
        let output = Command::new("git")
            .with_args(args)
            .with_current_dir(&workspace)
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr),
        );
    };
    let remote = root.path().join("remote");
    fs::create_dir_all(&remote).expect("create remote dir");
    git(&["init", "--initial-branch=main"]);
    git(&["config", "user.email", "x@y.z"]);
    git(&["config", "user.name", "xyz"]);
    git(&["config", "--local", "core.quotePath", "true"]);
    git(&["init", "--bare", &remote.to_string_lossy()]);
    git(&["add", "."]);
    git(&["commit", "-m", "init", "--no-gpg-sign"]);
    git(&["remote", "add", "origin", &remote.to_string_lossy()]);
    git(&["push", "-u", "origin", "main"]);

    fs::write(workspace.join("project-2-change-is-never-ignored").join("index.js"), "")
        .expect("write changed file");
    fs::write(workspace.join("project-3-ignored-by-pattern").join("index.spec.js"), "")
        .expect("write changed file");
    fs::write(workspace.join("project-3-ignored-by-pattern").join("README.md"), "")
        .expect("write changed file");
    fs::write(workspace.join("project-3-ignored-by-pattern").join("检查.js"), "")
        .expect("write ignored Unicode file");
    let buildscript_dir = workspace.join("project-4-ignored-by-pattern").join("a/b/c");
    fs::create_dir_all(&buildscript_dir).expect("create nested dirs");
    fs::write(buildscript_dir.join("buildscript.js"), "").expect("write changed file");
    let cache_dir = workspace.join("project-5-ignored-by-pattern").join("cache/a/b");
    fs::create_dir_all(&cache_dir).expect("create nested dirs");
    fs::write(cache_dir.join("index.js"), "").expect("write changed file");
    git(&["add", "."]);
    git(&["commit", "-m", "changes", "--no-gpg-sign"]);
    for (dir_name, _) in unicode_projects {
        fs::write(workspace.join(dir_name).join("index.js"), "changed")
            .expect("change tracked Unicode project file");
    }

    // Left uncommitted: `git diff <since>` also sees working-tree changes
    // to tracked files.
    write_workspace_yaml(
        "changedFilesIgnorePattern:\n  - '**/{*.spec.js,*.md}'\n  - '**/buildscript.js'\n  - '**/cache/**'\n  - '**/检查.js'\n",
    );

    let changed_project_names = |extra_args: &[&str]| {
        let pacquet =
            Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(&workspace);
        recursive_project_names(pacquet, &[&["--filter", "[origin/main]"], extra_args].concat())
    };

    assert_eq!(
        changed_project_names(&[]),
        BTreeSet::from([
            "project-2-change-is-never-ignored".to_string(),
            "project-chinese".to_string(),
            "project-korean".to_string(),
        ]),
    );

    // The empty CLI value overrides the yaml patterns with "no patterns".
    assert_eq!(
        changed_project_names(&["--changed-files-ignore-pattern="]),
        BTreeSet::from([
            "project-2-change-is-never-ignored".to_string(),
            "project-3-ignored-by-pattern".to_string(),
            "project-4-ignored-by-pattern".to_string(),
            "project-5-ignored-by-pattern".to_string(),
            "project-chinese".to_string(),
            "project-korean".to_string(),
        ]),
    );

    drop(root);
}

/// With a shared workspace lockfile the projects render in one pass: one
/// legend, one combined summary.
#[test]
fn recursive_list_renders_workspace_projects_in_one_pass() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("packages:\n  - project-*\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");

    let manifests = [
        (
            "project-1",
            json!({ "name": "project-1", "version": "1.0.0", "dependencies": { PKG: "100.0.0" } }),
        ),
        (
            "project-2",
            json!({ "name": "project-2", "version": "1.0.0", "dependencies": { HELLO: "1.0.0" } }),
        ),
        ("project-3", json!({ "name": "project-3", "version": "1.0.0" })),
    ];
    for (name, manifest) in &manifests {
        let dir = workspace.join(name);
        fs::create_dir_all(&dir).expect("create project dir");
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["-r", "list", "--depth", "2"]);
    let project_1 = canonical(&workspace.join("project-1"));
    let project_2 = canonical(&workspace.join("project-2"));
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\n\
             project-1@1.0.0 {project_1}\n\
             │\n\
             │   dependencies:\n\
             └─┬ {PKG}@100.0.0\n\
             \x20\x20└── {DEP}@100.1.0\n\
             \n\
             project-2@1.0.0 {project_2}\n\
             │\n\
             │   dependencies:\n\
             └── {HELLO}@1.0.0\n\
             \n\
             3 packages in 4 projects\n"
        ),
    );
}

#[test]
fn recursive_parseable_lists_a_shared_path_once_with_separate_lockfiles() {
    let CommandTempCwd { root: _root, workspace, .. } = CommandTempCwd::init();
    let app = |name: &str| json!({ "name": name, "dependencies": { "lib": "workspace:*" } });
    write_workspace(
        &workspace,
        &[
            ("app-a", app("app-a")),
            ("app-b", app("app-b")),
            ("lib", json!({ "name": "lib", "version": "1.0.0" })),
        ],
    );
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n",
    )
    .expect("write dedicated-lockfile workspace settings");
    run_ok(&workspace, &["install", "--lockfile-only"]);

    let output = run_ok(&workspace, &["-r", "--filter", "app-*", "list", "lib", "--parseable"]);
    let first = canonical(&workspace.join("packages/app-a"));
    let second = canonical(&workspace.join("packages/app-b"));
    let lib = canonical(&workspace.join("packages/lib"));
    eprintln!("{output}");
    assert_eq!(output, format!("{first}\n{lib}\n{second}\n"));
}

#[test]
fn recursive_parseable_search_prints_a_matching_project_in_either_order() {
    let CommandTempCwd { root: _root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            (
                "app",
                json!({ "name": "app", "version": "1.0.0", "dependencies": { "lib": "workspace:*" } }),
            ),
            ("lib", json!({ "name": "lib", "version": "1.0.0" })),
        ],
    );
    run_ok(&workspace, &["install", "--lockfile-only"]);
    let app = canonical(&workspace.join("packages/app"));
    let lib = canonical(&workspace.join("packages/lib"));

    for order in [&[][..], &["--reverse"]] {
        let args = [&["-r", "list", "lib", "--parseable"], order].concat();
        let output = run_ok(&workspace, &args);
        eprintln!("{args:?} output:\n{output}");
        assert_eq!(output, format!("{app}\n{lib}\n"));

        let args = [&args[..], &["--long"]].concat();
        let output = run_ok(&workspace, &args);
        eprintln!("{args:?} output:\n{output}");
        assert_eq!(output, format!("{app}:app@1.0.0\n{lib}:lib@link:../lib\n"));
    }
}

/// Regression test for pnpm/pnpm#9672.
#[test]
fn ls_filter_not_exist_json_prints_an_empty_array() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("packages:\n  - packages/*\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");
    let foo = workspace.join("packages/foo");
    fs::create_dir_all(&foo).expect("create packages/foo");
    fs::write(
        foo.join("package.json"),
        json!({ "name": "foo", "version": "0.0.0", "private": true }).to_string(),
    )
    .expect("write foo package.json");
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["ls", "--filter=project-that-does-not-exist", "--json"]);
    assert_eq!(output.trim_end(), "[]");
}

/// Dependencies that are not workspace projects are pruned from the tree.
#[test]
fn list_only_projects_shows_only_projects() {
    let (_root, workspace, _registry) = setup_registry();
    write_nested_projects_workspace(&workspace, "");
    run_ok(&workspace, &["install"]);

    let output =
        run_ok(&workspace, &["--filter", ".", "list", "--depth", "999", "--only-projects"]);
    assert_eq!(output, nested_projects_tree(&workspace));
}

#[test]
fn list_only_projects_prints_a_selected_project_without_project_dependencies() {
    let (_root, workspace, _registry) = setup_registry();
    write_nested_projects_workspace(&workspace, "");
    run_ok(&workspace, &["install"]);
    let project_path = |name: &str| canonical(&workspace.join("packages").join(name));

    let output =
        run_ok(&workspace, &["--filter", "@scope/c", "list", "--parseable", "--only-projects"]);
    assert_eq!(output, format!("{}\n", project_path("c")));

    let output =
        run_ok(&workspace, &["--filter", "@scope/b", "list", "--parseable", "--only-projects"]);
    assert_eq!(output, format!("{}\n{}\n", project_path("b"), project_path("c")));

    let output = run_ok(
        &workspace,
        &["--filter", "@scope/c", "list", "@scope/b", "--parseable", "--only-projects"],
    );
    assert_eq!(output, "");
}

/// With a dedicated lockfile per project, the projects linked from the
/// listed one are walked through their own lockfiles.
#[test]
fn list_only_projects_follows_projects_with_dedicated_lockfiles() {
    let (_root, workspace, _registry) = setup_registry();
    write_nested_projects_workspace(&workspace, "sharedWorkspaceLockfile: false\n");
    // A linked directory with a lockfile of its own that is not a workspace
    // project stays out of the tree, and the second `@scope/b` is not walked
    // again.
    let external = workspace
        .parent()
        .expect("workspace parent")
        .join("external");
    fs::create_dir_all(&external).expect("create external dir");
    fs::write(external.join("package.json"), json!({ "name": "external" }).to_string())
        .expect("write external package.json");
    fs::write(external.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n\nimporters:\n\n  .: {}\n")
        .expect("write external lockfile");
    let mut manifest: Value =
        serde_json::from_str(&fs::read_to_string(workspace.join("package.json")).unwrap()).unwrap();
    manifest["dependencies"]["external"] = json!("link:../external");
    manifest["dependencies"]["@scope/b"] = json!("workspace:*");
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
    run_ok(&workspace, &["install"]);
    // A workspace project without a lockfile is listed without dependencies.
    let project_c = workspace.join("packages/c");
    fs::remove_file(project_c.join("pnpm-lock.yaml")).expect("remove the lockfile of @scope/c");
    fs::remove_dir_all(project_c.join("node_modules")).expect("remove the modules of @scope/c");

    let output =
        run_ok(&workspace, &["--filter", ".", "list", "--depth", "Infinity", "--only-projects"]);
    assert_eq!(output, dedicated_lockfiles_tree(&workspace));

    let output = run_ok(&workspace, &["--filter", ".", "list", "--depth", "1", "--only-projects"]);
    let dir = canonical(&workspace);
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\n\
             root@1.0.0 {dir}\n\
             │\n\
             │   dependencies:\n\
             ├─┬ @scope/a@link:packages/a\n\
             │ └── @scope/b@link:packages/b\n\
             └─┬ @scope/b@link:packages/b\n\
             \x20\x20└── @scope/c@link:packages/c\n\
             \n\
             4 packages\n"
        ),
    );

    let output = run_ok(
        &workspace,
        &["--filter", ".", "list", "@scope/c", "--depth", "Infinity", "--only-projects"],
    );
    assert_eq!(output, dedicated_lockfiles_tree(&workspace));
}

#[test]
fn list_only_projects_stops_at_a_cycle_between_projects_with_dedicated_lockfiles() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0", "dependencies": { "@scope/a": "workspace:*" } })
            .to_string(),
    )
    .expect("write root package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");
    for (dir_name, dependency) in [("a", "@scope/b"), ("b", "@scope/a")] {
        let dir = workspace.join("packages").join(dir_name);
        fs::create_dir_all(&dir).expect("create package dir");
        let manifest = json!({
            "name": format!("@scope/{dir_name}"),
            "version": "1.0.0",
            "dependencies": { dependency: "workspace:*" },
        });
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
    run_ok(&workspace, &["install"]);

    let output =
        run_ok(&workspace, &["--filter", ".", "list", "--depth", "Infinity", "--only-projects"]);
    let dir = canonical(&workspace);
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\n\
             root@1.0.0 {dir}\n\
             │\n\
             │   dependencies:\n\
             └─┬ @scope/a@link:packages/a\n\
             \x20\x20└─┬ @scope/b@link:packages/b\n\
             \x20\x20\x20\x20└── @scope/a@link:packages/a\n\
             \n\
             3 packages\n"
        ),
    );
}

#[test]
fn list_only_projects_matches_each_alias_of_a_project_with_a_dedicated_lockfile() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": {
                "alias-one": "workspace:@scope/c@*",
                "alias-two": "workspace:@scope/c@*",
            },
        })
        .to_string(),
    )
    .expect("write root package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");
    let dir = workspace.join("packages/c");
    fs::create_dir_all(&dir).expect("create package dir");
    fs::write(
        dir.join("package.json"),
        json!({ "name": "@scope/c", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install"]);

    let output = run_ok(
        &workspace,
        &["--filter", ".", "list", "alias-two", "--depth", "Infinity", "--only-projects"],
    );
    let dir = canonical(&workspace);
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\n\
             root@1.0.0 {dir}\n\
             │\n\
             │   dependencies:\n\
             └── alias-two@link:packages/c\n\
             \n\
             1 package\n"
        ),
    );
}

/// A project with `publishConfig.directory` is linked through that directory,
/// and `--only-projects` lists it at its own directory.
#[test]
fn list_only_projects_follows_a_project_linked_through_its_publish_directory() {
    for extra_settings in [
        "",
        "sharedWorkspaceLockfile: false\n",
        "sharedWorkspaceLockfile: false\ngitBranchLockfile: true\n",
    ] {
        let (_root, workspace, _registry) = setup_registry();
        fs::write(
            workspace.join("package.json"),
            json!({ "name": "root", "version": "1.0.0", "dependencies": { "@scope/a": "workspace:*" } })
                .to_string(),
        )
        .expect("write root package.json");
        let mut yaml =
            fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
        yaml.push_str("packages:\n  - packages/*\n");
        yaml.push_str(extra_settings);
        fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");
        let packages = [
            (
                "a",
                json!({ "name": "@scope/a", "version": "1.0.0", "dependencies": { "@scope/c": "workspace:*" } }),
            ),
            ("b", json!({ "name": "@scope/b", "version": "1.0.0" })),
            (
                "c",
                json!({
                    "name": "@scope/c",
                    "version": "1.0.0",
                    "dependencies": { "@scope/b": "workspace:*" },
                    "publishConfig": { "directory": "dist" },
                }),
            ),
        ];
        for (dir_name, manifest) in &packages {
            let dir = workspace.join("packages").join(dir_name);
            fs::create_dir_all(&dir).expect("create package dir");
            fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
        }
        pnpm_testing_utils_registry::git_repo::init_isolated_repo(&workspace);
        run_ok(&workspace, &["install"]);

        let mut args = vec!["--filter", ".", "list", "--depth", "Infinity", "--only-projects"];
        if extra_settings.contains("gitBranchLockfile") {
            args.push("--lockfile-only");
        }
        let output = run_ok(&workspace, &args);
        let dir = canonical(&workspace);
        assert_eq!(
            output,
            format!(
                "{LEGEND}\n\n\
                 root@1.0.0 {dir}\n\
                 │\n\
                 │   dependencies:\n\
                 └─┬ @scope/a@link:packages/a\n\
                 \x20\x20└─┬ @scope/c@link:packages/c/dist\n\
                 \x20\x20\x20\x20└── @scope/b@link:packages/b\n\
                 \n\
                 3 packages\n"
            ),
            "with {extra_settings:?}",
        );

        args.push("--parseable");
        let output = run_ok(&workspace, &args);
        let paths: Vec<_> = output
            .lines()
            .map(Path::new)
            .map(canonical)
            .collect();
        let expected: Vec<_> = ["", "packages/a", "packages/b", "packages/c"]
            .into_iter()
            .map(|project| canonical(&workspace.join(project)))
            .collect();
        assert_eq!(paths, expected, "with {extra_settings:?}");
    }
}

/// A project's own directory keeps listing that project even when another
/// project publishes into it.
#[test]
fn list_only_projects_prefers_a_project_directory_over_a_publish_directory_into_it() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0", "dependencies": { "@scope/b": "workspace:*" } })
            .to_string(),
    )
    .expect("write root package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");
    let packages = [
        ("a", json!({ "name": "@scope/a", "version": "1.0.0" })),
        ("b", json!({ "name": "@scope/b", "version": "1.0.0" })),
        (
            "c",
            json!({
                "name": "@scope/c",
                "version": "1.0.0",
                "dependencies": { "@scope/a": "workspace:*" },
                "publishConfig": { "directory": "../b" },
            }),
        ),
    ];
    for (dir_name, manifest) in &packages {
        let dir = workspace.join("packages").join(dir_name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
    run_ok(&workspace, &["install"]);

    let output =
        run_ok(&workspace, &["--filter", ".", "list", "--depth", "Infinity", "--only-projects"]);
    let dir = canonical(&workspace);
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\n\
             root@1.0.0 {dir}\n\
             │\n\
             │   dependencies:\n\
             └── @scope/b@link:packages/b\n\
             \n\
             1 package\n"
        ),
    );
}

fn write_nested_projects_workspace(workspace: &Path, extra_settings: &str) {
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "@scope/a": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write root package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("packages:\n  - packages/*\n");
    yaml.push_str(extra_settings);
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");

    let packages = [
        (
            "a",
            json!({ "name": "@scope/a", "version": "1.0.0", "dependencies": { "@scope/b": "workspace:*" } }),
        ),
        (
            "b",
            json!({ "name": "@scope/b", "version": "1.0.0", "dependencies": { "@scope/c": "workspace:*", HELLO: "1.0.0" } }),
        ),
        ("c", json!({ "name": "@scope/c", "version": "1.0.0" })),
    ];
    for (dir_name, manifest) in &packages {
        let dir = workspace.join("packages").join(dir_name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
}

fn nested_projects_tree(workspace: &Path) -> String {
    let dir = canonical(workspace);
    format!(
        "{LEGEND}\n\n\
         root@1.0.0 {dir}\n\
         │\n\
         │   dependencies:\n\
         └─┬ @scope/a@link:packages/a\n\
         \x20\x20└─┬ @scope/b@link:packages/b\n\
         \x20\x20\x20\x20└── @scope/c@link:packages/c\n\
         \n\
         3 packages\n",
    )
}

fn dedicated_lockfiles_tree(workspace: &Path) -> String {
    let dir = canonical(workspace);
    format!(
        "{LEGEND}\n\n\
         root@1.0.0 {dir}\n\
         │\n\
         │   dependencies:\n\
         ├─┬ @scope/a@link:packages/a\n\
         │ └─┬ @scope/b@link:packages/b\n\
         │   └── @scope/c@link:packages/c\n\
         └── @scope/b@link:packages/b [deduped]\n\
         \n\
         4 packages\n",
    )
}

#[test]
fn recursive_list_selects_changed_projects_by_directory_glob() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            ("ui-button", json!({ "name": "ui-button" })),
            ("forms/ui-input", json!({ "name": "ui-input" })),
            ("ui-card", json!({ "name": "ui-card" })),
            ("tools", json!({ "name": "tools" })),
        ],
    );
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/**\n")
        .expect("write pnpm-workspace.yaml");
    let commit_all = || {
        for args in [["add", "."].as_slice(), &["commit", "-m", "changes"]] {
            let status = Command::new("git")
                .with_args(args)
                .with_current_dir(&workspace)
                .status()
                .expect("spawn git");
            assert!(status.success(), "git {args:?} failed");
        }
    };
    pnpm_testing_utils_registry::git_repo::init_isolated_repo(&workspace);
    commit_all();
    for file in ["ui-button/index.js", "forms/ui-input/index.js", "tools/ui-helper.js"] {
        fs::write(workspace.join("packages").join(file), "").expect("write changed file");
    }
    commit_all();

    let names = recursive_project_names(pacquet, &["--filter", "{packages/**/ui-*}[HEAD~1]"]);
    dbg!(&names);
    assert_eq!(names, BTreeSet::from(["ui-button".to_string(), "ui-input".to_string()]));

    drop(root);
}
