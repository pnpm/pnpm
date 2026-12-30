use crate::_utils::{
    with_colors,
    without_colors,
};
use assert_cmd::cargo::CommandCargoExt;
use command_extra::CommandExtra;
use console::strip_ansi_codes;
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

fn write_workspace(workspace: &Path, manifests: &[(&str, Value)]) {
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "root",
            "version": "1.0.0",
            "private": true,
        })
        .to_string(),
    )
    .expect("write root package.json");
    for (name, manifest) in manifests {
        let dir = workspace.join("packages").join(name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }
}

fn recursive_project_names(pacquet: Command, extra_args: &[&str]) -> BTreeSet<String> {
    let output = pacquet
        .with_arg("-r")
        .with_arg("list")
        .with_args(extra_args)
        .with_arg("--depth")
        .with_arg("-1")
        .with_arg("--json")
        .output()
        .expect("spawn pacquet list");

    assert!(
        output.status.success(),
        "recursive list should succeed:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    let packages: Vec<Value> = serde_json::from_slice(&output.stdout).expect("parse list JSON");
    packages
        .iter()
        .map(|pkg| {
            pkg["name"]
                .as_str()
                .expect("package name")
                .to_string()
        })
        .collect()
}

#[test]
fn recursive_list_sorts_projects_by_workspace_dependencies() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_workspace(
        &workspace,
        &[
            (
                "a",
                json!({ "name": "a", "version": "1.0.0", "dependencies": { "b": "workspace:*" } }),
            ),
            (
                "b",
                json!({ "name": "b", "version": "1.0.0", "dependencies": { "c": "workspace:*" } }),
            ),
            ("c", json!({ "name": "c", "version": "1.0.0" })),
        ],
    );

    for shared_lockfile in [true, false] {
        if !shared_lockfile {
            fs::write(
                workspace.join("pnpm-workspace.yaml"),
                "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n",
            )
            .expect("write dedicated-lockfile workspace settings");
        }

        for (flags, expected) in [
            (vec![], vec!["c", "b", "a"]),
            (vec!["--prod", "--only-projects"], vec!["c", "b", "a"]),
            (vec!["--no-sort"], vec!["a", "b", "c"]),
            (vec!["--no-sort", "--reverse"], vec!["c", "b", "a"]),
            (vec!["--reverse"], vec!["a", "b", "c"]),
        ] {
            let mut args =
                vec!["--filter", "./packages/*", "-r", "list", "--depth", "-1", "--json"];
            args.extend(flags);
            let output = run_ok(&workspace, &args);
            let projects: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
            let names: Vec<&str> = projects
                .iter()
                .map(|project| project["name"].as_str().expect("project name"))
                .collect();
            assert_eq!(names, expected, "shared lockfile: {shared_lockfile}, args: {args:?}");

            let text_args: Vec<&str> = args
                .iter()
                .copied()
                .filter(|arg| *arg != "--json")
                .collect();
            let text_output = run_ok(&workspace, &text_args);
            let positions: Vec<usize> = expected
                .iter()
                .map(|name| {
                    text_output
                        .find(&format!("{name}@1.0.0"))
                        .expect("project in text output")
                })
                .collect();
            assert!(
                positions
                    .windows(2)
                    .all(|pair| pair[0] < pair[1]),
                "shared lockfile: {shared_lockfile}, args: {text_args:?}, output: {text_output}",
            );
        }

        let project_b_manifest = workspace.join("packages/b/package.json");
        fs::write(
            &project_b_manifest,
            json!({ "name": "b", "version": "1.0.0", "devDependencies": { "c": "workspace:*" } })
                .to_string(),
        )
        .expect("write dev-only workspace edge");
        let output = run_ok(
            &workspace,
            &["--filter-prod", "a", "--filter-prod", "c", "-r", "list", "--depth", "-1", "--json"],
        );
        let projects: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
        let names: Vec<&str> = projects
            .iter()
            .map(|project| project["name"].as_str().expect("project name"))
            .collect();
        assert_eq!(names, ["a", "c"], "shared lockfile: {shared_lockfile}");
        fs::write(
            &project_b_manifest,
            json!({ "name": "b", "version": "1.0.0", "dependencies": { "c": "workspace:*" } })
                .to_string(),
        )
        .expect("restore project manifest");
    }

    drop(root);
}

#[test]
fn list_json_reads_unsaved_dependencies_from_each_project() {
    for modules_dir in ["node_modules", "vendor/modules"] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        write_workspace(&workspace, &[("app", json!({ "name": "app", "version": "1.0.0" }))]);
        let app = workspace.join("packages/app");
        fs::write(
            workspace.join("pnpm-workspace.yaml"),
            format!("packages:\n  - packages/*\nmodulesDir: {modules_dir}\n"),
        )
        .expect("write workspace settings");
        fs::write(
            workspace.join("pnpm-lock.yaml"),
            "lockfileVersion: '9.0'\nimporters:\n  .: {}\n  packages/app: {}\n",
        )
        .expect("write workspace lockfile");
        for (project, name) in [(&workspace, "root-extra"), (&app, "app-extra")] {
            let package = project.join(modules_dir).join(name);
            fs::create_dir_all(&package).expect("create unsaved package directory");
            fs::write(
                package.join("package.json"),
                json!({ "name": name, "version": "1.0.0" }).to_string(),
            )
            .expect("write unsaved package manifest");
        }

        for (cwd, args, expected_count) in [
            (workspace.as_path(), ["list", "--json", "--recursive"].as_slice(), 2),
            (app.as_path(), ["list", "--json"].as_slice(), 1),
        ] {
            let output = run_ok(cwd, args);
            let projects: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
            assert_eq!(projects.len(), expected_count, "{output}");
            for project in projects {
                let name = project["name"].as_str().expect("project name");
                let dependencies =
                    project["unsavedDependencies"].as_object().expect("unsaved dependencies");
                assert_eq!(
                    dependencies.keys().collect::<Vec<_>>(),
                    [&format!("{name}-extra")],
                    "{output}",
                );
            }
        }
        drop(root);
    }
}

/// Scaffold a project whose lockfile records exactly one dependency
/// (`saved-dep`), with both that dependency and an unrecorded
/// `extraneous` package materialized in `node_modules`.
fn write_project_with_extraneous_dep(workspace: &Path) {
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "with-extraneous",
            "version": "1.0.0",
            "dependencies": { "saved-dep": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");

    fs::write(
        workspace.join("pnpm-lock.yaml"),
        "\
lockfileVersion: '9.0'

settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false

importers:

  .:
    dependencies:
      saved-dep:
        specifier: 1.0.0
        version: 1.0.0

packages:

  saved-dep@1.0.0:
    resolution: {integrity: sha512-lOLfrmtpmkreuw+9G/zcKnfJGnOPqBvvZqYOaklGJHfyEcEmuItDJee2bDIA9hRK8j0MiYbU5yHEMh0GKG/Ig==}

snapshots:

  saved-dep@1.0.0: {}
",
    )
    .expect("write pnpm-lock.yaml");

    let modules = workspace.join("node_modules");
    for (name, version) in [("saved-dep", "1.0.0"), ("extraneous", "9.9.9")] {
        let pkg = modules.join(name);
        fs::create_dir_all(&pkg).expect("create package dir");
        fs::write(
            pkg.join("package.json"),
            json!({ "name": name, "version": version }).to_string(),
        )
        .expect("write package.json");
    }
}

/// A package present in `node_modules` but absent from the lockfile
/// (npm's "extraneous") is reported under `unsavedDependencies` by
/// `list --json`, while a saved dependency is not.
#[test]
fn list_json_reports_extraneous_packages_as_unsaved() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_project_with_extraneous_dep(&workspace);

    let output = pacquet
        .with_arg("list")
        .with_arg("--json")
        .output()
        .expect("spawn pacquet list");
    assert!(
        output.status.success(),
        "list should succeed:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );

    let roots: Vec<Value> = serde_json::from_slice(&output.stdout).expect("parse list JSON");
    let unsaved = &roots[0]["unsavedDependencies"];
    assert_eq!(unsaved["extraneous"]["from"], "extraneous");
    assert_eq!(unsaved["extraneous"]["version"], "9.9.9");
    assert!(
        unsaved.get("saved-dep").is_none(),
        "a saved dependency must not be reported as unsaved:\n{}",
        String::from_utf8_lossy(&output.stdout),
    );

    drop(root);
}

/// Extraneous packages are suppressed when a package-name argument
/// narrows the listing (the search path).
#[test]
fn list_json_with_package_arg_omits_unsaved_dependencies() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_project_with_extraneous_dep(&workspace);

    let output = pacquet
        .with_arg("list")
        .with_arg("saved-dep")
        .with_arg("--json")
        .output()
        .expect("spawn pacquet list");
    assert!(
        output.status.success(),
        "list should succeed:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );

    let roots: Vec<Value> = serde_json::from_slice(&output.stdout).expect("parse list JSON");
    assert!(
        roots[0].get("unsavedDependencies").is_none(),
        "a package-name filter must suppress extraneous deps:\n{}",
        String::from_utf8_lossy(&output.stdout),
    );

    drop(root);
}

#[test]
fn list_only_projects_omits_unsaved_dependencies() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_project_with_extraneous_dep(&workspace);

    let output = run_ok(&workspace, &["list", "--only-projects", "--parseable"]);
    assert_eq!(output, format!("{}\n", canonical(&workspace)));

    let output = run_ok(&workspace, &["list", "--only-projects", "--json"]);
    let roots: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
    assert_eq!(roots[0].get("unsavedDependencies"), None, "{output}");

    drop(root);
}

const DEP: &str = "@pnpm.e2e/dep-of-pkg-with-1-dep";
const HELLO: &str = "@pnpm.e2e/hello-world-js-bin";
const PKG: &str = "@pnpm.e2e/pkg-with-1-dep";

const LEGEND: &str = "Legend: production dependency, optional only, dev only";

fn setup_registry()
-> (tempfile::TempDir, std::path::PathBuf, pnpm_testing_utils_registry::bin::AddMockedRegistry) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    (root, workspace, npmrc_info)
}

fn pnpm_in(dir: &Path, args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>) -> Command {
    let mut command =
        Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(dir);
    command = command.with_args(args);
    command
}

fn run_ok(dir: &Path, args: &[&str]) -> String {
    let output = pnpm_in(dir, args).output().expect("run pnpm");
    assert!(
        output.status.success(),
        "`pnpm {}` should succeed:\n{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn canonical(dir: &Path) -> String {
    dunce::canonicalize(dir)
        .expect("canonicalize dir")
        .to_string_lossy()
        .into_owned()
}

#[test]
fn listing_packages_prints_tree_with_legend_and_summary() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { PKG: "100.0.0" },
            "devDependencies": { HELLO: "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install"]);
    let dir = canonical(&workspace);

    let prod_only = run_ok(&workspace, &["list", "--prod"]);
    assert_eq!(
        prod_only,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   dependencies:\n└── {PKG}@100.0.0\n\n1 package\n"
        ),
    );

    let dev_only = run_ok(&workspace, &["list", "--dev"]);
    assert_eq!(
        dev_only,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   devDependencies:\n└── {HELLO}@1.0.0\n\n1 package\n"
        ),
    );

    let both = run_ok(&workspace, &["list"]);
    assert_eq!(
        both,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   dependencies:\n├── {PKG}@100.0.0\n│\n│   devDependencies:\n└── {HELLO}@1.0.0\n\n2 packages\n"
        ),
    );
}

/// `--dev` shows `devDependencies` only. `optionalDependencies` belong
/// with `dependencies`, so they stay out, as in pnpm 11.
#[test]
fn listing_dev_only_leaves_out_optional_dependencies() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "devDependencies": { HELLO: "1.0.0" },
            "optionalDependencies": { DEP: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install"]);
    let dir = canonical(&workspace);

    let dev_only = run_ok(&workspace, &["list", "--dev"]);
    assert_eq!(
        dev_only,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   devDependencies:\n└── {HELLO}@1.0.0\n\n1 package\n"
        ),
    );

    let why_dev = run_ok(&workspace, &["why", DEP, "--dev"]);
    assert!(!why_dev.contains(DEP), "{why_dev}");
}

/// `--dev` leaves out the project's own `optionalDependencies` only. The
/// optional dependencies of a dev dependency are installed with it.
#[test]
fn listing_dev_only_keeps_optional_children_of_dev_dependencies() {
    const WITH_OPTIONAL: &str = "@pnpm.e2e/pkg-with-optional";
    const OPTIONAL_CHILD: &str = "@pnpm.e2e/dep-of-optional-pkg";
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "devDependencies": { WITH_OPTIONAL: "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install"]);

    let dev_only = run_ok(&workspace, &["list", "--dev", "--depth", "Infinity", "--parseable"]);
    assert!(
        dev_only
            .lines()
            .map(Path::new)
            .any(|path| path.ends_with(OPTIONAL_CHILD)),
        "{dev_only}",
    );

    let why_dev = run_ok(&workspace, &["why", OPTIONAL_CHILD, "--dev"]);
    assert!(why_dev.contains(WITH_OPTIONAL), "{why_dev}");
}

/// Going through the CLI from inside a workspace member makes the run
/// recursive by default, so the summary counts the projects too.
#[test]
fn listing_packages_of_a_project_with_an_external_lockfile() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - pkg\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "version": "1.0.0" }).to_string(),
    )
    .expect("write root package.json");
    let pkg = workspace.join("pkg");
    fs::create_dir_all(&pkg).expect("create pkg");
    fs::write(
        pkg.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "dependencies": { PKG: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write pkg package.json");
    run_ok(&workspace, &["install"]);

    let output = run_ok(&pkg, &["list"]);
    let dir = canonical(&pkg);
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\npkg@1.0.0 {dir}\n│\n│   dependencies:\n└── {PKG}@100.0.0\n\n1 package\n"
        ),
    );
}

/// Regression test for pnpm/pnpm#6873.
#[test]
fn listing_packages_with_local_file_directory_dependency() {
    let (_root, workspace, _registry) = setup_registry();
    // Standalone project (no workspace) keeps the `file:` path relative
    // to the project itself.
    fs::remove_file(workspace.join("pnpm-workspace.yaml")).expect("remove pnpm-workspace.yaml");
    let dep = workspace.join("dep");
    let pkg = workspace.join("pkg");
    fs::create_dir_all(&dep).expect("create dep");
    fs::create_dir_all(&pkg).expect("create pkg");
    fs::write(dep.join("package.json"), json!({ "name": "dep", "version": "1.0.0" }).to_string())
        .expect("write dep package.json");
    fs::write(
        pkg.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "dependencies": { "dep": "file:../dep" },
        })
        .to_string(),
    )
    .expect("write pkg package.json");
    run_ok(&pkg, &["install"]);

    let output = run_ok(&pkg, &["list", "--prod"]);
    let dir = canonical(&pkg);
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\npkg@1.0.0 {dir}\n│\n│   dependencies:\n└── dep@file:../dep\n\n1 package\n"
        ),
    );
}

#[test]
fn listing_packages_with_lockfile_only() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { PKG: "100.0.0" },
            "devDependencies": { HELLO: "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install", "--lockfile-only"]);
    let dir = canonical(&workspace);

    let prod_only = run_ok(&workspace, &["list", "--lockfile-only", "--prod"]);
    assert_eq!(
        prod_only,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   dependencies:\n└── {PKG}@100.0.0\n\n1 package\n"
        ),
    );

    let dev_only = run_ok(&workspace, &["list", "--lockfile-only", "--dev"]);
    assert_eq!(
        dev_only,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   devDependencies:\n└── {HELLO}@1.0.0\n\n1 package\n"
        ),
    );

    let both = run_ok(&workspace, &["list", "--lockfile-only"]);
    assert_eq!(
        both,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   dependencies:\n├── {PKG}@100.0.0\n│\n│   devDependencies:\n└── {HELLO}@1.0.0\n\n2 packages\n"
        ),
    );
}

#[test]
fn listing_packages_with_lockfile_only_in_json_format() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { PKG: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install", "--lockfile-only"]);

    let output = run_ok(&workspace, &["list", "--json", "--lockfile-only"]);
    let parsed: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0]["name"], "project");
    assert_eq!(parsed[0]["dependencies"][PKG]["version"], "100.0.0");

    assert_eq!(parsed[0].get("unsavedDependencies"), None);

    let extra = workspace.join("node_modules/extra");
    fs::create_dir_all(&extra).unwrap();
    fs::write(
        extra.join("package.json"),
        json!({ "name": "extra", "version": "1.0.0" }).to_string(),
    )
    .unwrap();

    let with_extra = run_ok(&workspace, &["list", "--json", "--lockfile-only"]);
    eprintln!("{with_extra}");
    assert_eq!(with_extra, output);
}

#[test]
fn listing_packages_with_branch_lockfile_only_in_json_format() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let lib = root.path().join("lib");
    fs::create_dir(&lib).unwrap();
    fs::write(
        lib.join("package.json"),
        json!({ "name": "demo-library", "version": "1.0.0" }).to_string(),
    )
    .unwrap();
    run_ok(&lib, &["pack", "--ignore-scripts"]);
    pnpm_testing_utils_registry::git_repo::init_isolated_repo(&workspace);
    fs::write(workspace.join("package.json"), json!({ "name": "app" }).to_string()).unwrap();
    run_ok(&workspace, &["install", "--offline", "--ignore-scripts"]);
    let shared_lockfile = workspace.join("pnpm-lock.yaml");
    let original_lockfile = fs::read(&shared_lockfile).unwrap();

    fs::write(workspace.join("pnpm-workspace.yaml"), "gitBranchLockfile: true\n").unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "app",
            "dependencies": { "demo-library": "file:../lib/demo-library-1.0.0.tgz" },
        })
        .to_string(),
    )
    .unwrap();
    run_ok(&workspace, &["install", "--offline", "--ignore-scripts", "--no-frozen-lockfile"]);
    let branch_lockfile = workspace.join("pnpm-lock.main.yaml");
    assert_eq!(fs::read(&shared_lockfile).unwrap(), original_lockfile);
    let assert_list = || {
        let output = run_ok(&workspace, &["list", "--lockfile-only", "--json"]);
        let parsed: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
        assert_eq!(parsed[0]["dependencies"]["demo-library"]["version"], "1.0.0", "{output}");
        assert!(parsed[0]["unsavedDependencies"]["demo-library"].is_null(), "{output}");
    };

    assert_list();
    let branch_contents = fs::read(&branch_lockfile).unwrap();
    let malformed = "lockfileVersion: [\n";
    fs::write(&branch_lockfile, malformed).unwrap();
    for args in [&["list", "--json"][..], &["list", "--lockfile-only", "--json"]] {
        let broken =
            pnpm_in(&workspace, args).output().expect("run list with a broken branch lockfile");
        assert!(!broken.status.success(), "{args:?}: {broken:?}");
    }
    fs::write(&branch_lockfile, branch_contents).unwrap();
    fs::write(&shared_lockfile, malformed).unwrap();
    let installed = run_ok(&workspace, &["list", "--json"]);
    let parsed: Vec<Value> = serde_json::from_str(&installed).expect("parse list JSON");
    assert_eq!(parsed[0]["dependencies"]["demo-library"]["version"], "1.0.0", "{installed}");
    fs::remove_file(&shared_lockfile).unwrap();
    assert_list();
    run_ok(&workspace, &["clean"]);
    assert_list();
    fs::write(&shared_lockfile, original_lockfile).unwrap();
    assert_list();
    fs::remove_file(&shared_lockfile).unwrap();
    fs::rename(branch_lockfile, shared_lockfile).unwrap();
    assert_list();
}

#[test]
fn listing_specific_package_with_lockfile_only() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { PKG: "100.0.0", HELLO: "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install", "--lockfile-only"]);

    let output = run_ok(&workspace, &["list", "--lockfile-only", PKG]);
    let dir = canonical(&workspace);
    assert_eq!(
        output,
        format!(
            "{LEGEND}\n\nproject@0.0.0 {dir}\n│\n│   dependencies:\n└── {PKG}@100.0.0\n\n1 package\n"
        ),
    );
}

/// The project header and a searched package are the bolded labels,
/// hence the search argument.
#[test]
fn list_styles_the_tree_without_corrupting_it() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "private": true,
            "dependencies": { PKG: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install", "--lockfile-only"]);

    let plain = without_colors(pnpm_in(&workspace, ["list", "--lockfile-only", PKG]))
        .output()
        .expect("run pacquet list");
    assert!(plain.status.success(), "list should succeed: {plain:?}");
    let colored = with_colors(pnpm_in(&workspace, ["list", "--lockfile-only", PKG]))
        .output()
        .expect("run pacquet list with colors");
    assert!(colored.status.success(), "colored list should succeed: {colored:?}");

    let plain_stdout = String::from_utf8_lossy(&plain.stdout);
    let colored_stdout = String::from_utf8_lossy(&colored.stdout);
    eprintln!("PLAIN:\n{plain_stdout}\nCOLORED:\n{colored_stdout}\n");
    assert!(colored_stdout.contains('\u{1b}'), "colors should be on");
    assert_eq!(strip_ansi_codes(&colored_stdout), plain_stdout);
}

/// Regression test for pnpm/pnpm#8519.
#[test]
fn list_json_reports_private_field_when_arguments_are_provided() {
    for (private_field, expected) in [(None, false), (Some(false), false), (Some(true), true)] {
        let (_root, workspace, _registry) = setup_registry();
        let mut manifest = json!({ "name": "root", "version": "0.0.0" });
        if let Some(private) = private_field {
            manifest["private"] = json!(private);
        }
        fs::write(workspace.join("package.json"), manifest.to_string())
            .expect("write package.json");
        run_ok(&workspace, &["install"]);

        let output = run_ok(&workspace, &["list", "--json", "root"]);
        let parsed: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");
        assert_eq!(parsed.len(), 1, "private_field={private_field:?}");
        assert_eq!(parsed[0]["name"], "root");
        assert_eq!(parsed[0]["private"], json!(expected), "private_field={private_field:?}");
        assert!(parsed[0]["path"].is_string());
    }
}

#[test]
fn ls_loads_a_finder_from_pnpmfile() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"
module.exports = { finders: { hasPeerA } }
function hasPeerA (context) {
  const manifest = context.readManifest()
  if (manifest?.peerDependencies?.['@pnpm.e2e/peer-a'] == null) {
    return false
  }
  return `@pnpm.e2e/peer-a@${manifest.peerDependencies['@pnpm.e2e/peer-a']}`
}
",
    )
    .expect("write .pnpmfile.cjs");
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { HELLO: "1.0.0", "@pnpm.e2e/abc": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["list", "--find-by=hasPeerA"]);
    assert!(output.contains("@pnpm.e2e/abc@1.0.0"), "finder match missing: {output}");
    assert!(output.contains("@pnpm.e2e/peer-a@^1.0.0"), "finder message missing: {output}");
    assert!(
        !output.contains(&format!("{HELLO}@1.0.0")),
        "packages the finder rejected must be pruned: {output}",
    );

    fs::write(
        workspace.join("duplicate.cjs"),
        "module.exports = { finders: { hasPeerA: () => false } }",
    )
    .expect("write duplicate finder");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("pnpmfile:\n  - .pnpmfile.cjs\n  - duplicate.cjs\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("configure pnpmfiles");

    let output =
        pnpm_in(&workspace, ["list", "--find-by=hasPeerA"]).output().expect("run pnpm list");
    assert!(!output.status.success(), "duplicate finder should fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_DUPLICATE_FINDER"), "stderr: {stderr}");
    assert!(stderr.contains(r#"Finder "hasPeerA" defined in both"#), "stderr: {stderr}");
    assert!(stderr.contains(".pnpmfile.cjs"), "stderr: {stderr}");
    assert!(stderr.contains("duplicate.cjs"), "stderr: {stderr}");
}

/// An unknown `--find-by` name fails with `ERR_PNPM_FINDER_NOT_FOUND`.
#[test]
fn ls_with_unknown_finder_fails() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "project", "version": "0.0.0" }).to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install"]);

    let output = pnpm_in(&workspace, ["list", "--find-by=no-such-finder"])
        .output()
        .expect("run pacquet list");
    assert!(!output.status.success(), "unknown finder should fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("No finder with name no-such-finder is found"), "stderr: {stderr}");
}

#[test]
fn finder_returning_empty_string_does_not_match() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { HELLO: "1.0.0", "@pnpm.e2e/abc": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"module.exports = {
  finders: {
    emptyForHello: (ctx) => ctx.name === '@pnpm.e2e/abc' ? 'matched abc' : '',
  },
};
",
    )
    .expect("write .pnpmfile.cjs");
    run_ok(&workspace, &["install"]);

    let list_out = run_ok(&workspace, &["list", "--find-by=emptyForHello"]);
    assert!(list_out.contains("@pnpm.e2e/abc@1.0.0"), "expected abc match: {list_out}");
    assert!(list_out.contains("matched abc"), "expected finder message: {list_out}");
    assert!(
        !list_out.contains(&format!("{HELLO}@1.0.0")),
        "empty string return must not match: {list_out}",
    );

    let why_out = run_ok(&workspace, &["why", "--find-by=emptyForHello"]);
    assert!(why_out.contains("@pnpm.e2e/abc@1.0.0"), "expected abc match in why: {why_out}");
    assert!(
        !why_out.contains(&format!("{HELLO}@1.0.0")),
        "empty string return must not match in why: {why_out}",
    );
}

#[test]
fn list_returns_correct_paths_with_global_virtual_store() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { PKG: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml = yaml.replace("virtualStoreType: project", "virtualStoreType: global");
    yaml.push_str("privateHoistPattern: '*'\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["list", "--json", "--depth=Infinity"]);
    let parsed: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");

    let pkg_path = parsed[0]["dependencies"][PKG]["path"].as_str().expect("pkg path");
    let real = dunce::canonicalize(workspace.join("node_modules").join(PKG))
        .expect("resolve the symlink of the installed package");
    assert_eq!(Path::new(pkg_path), real.as_path());

    let sub_dep_path =
        parsed[0]["dependencies"][PKG]["dependencies"][DEP]["path"].as_str().expect("subdep path");
    assert!(Path::new(sub_dep_path).exists(), "subdep path should exist: {sub_dep_path}");
    assert!(
        Path::new(sub_dep_path).join("package.json").exists(),
        "subdep package.json should exist: {sub_dep_path}",
    );
}

#[test]
fn list_returns_correct_paths_with_hoisted_node_linker() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { PKG: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    let mut yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    yaml.push_str("nodeLinker: hoisted\n");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write workspace yaml");
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["list", "--json", "--depth=Infinity"]);
    let parsed: Vec<Value> = serde_json::from_str(&output).expect("parse list JSON");

    let pkg_path = parsed[0]["dependencies"][PKG]["path"].as_str().expect("pkg path");
    let real_pkg = dunce::canonicalize(workspace.join("node_modules").join(PKG))
        .expect("resolve installed package");
    assert_eq!(dunce::canonicalize(Path::new(pkg_path)).expect("canonicalize pkg_path"), real_pkg);

    let sub_dep_path =
        parsed[0]["dependencies"][PKG]["dependencies"][DEP]["path"].as_str().expect("subdep path");
    let real_sub_dep = dunce::canonicalize(workspace.join("node_modules").join(DEP))
        .expect("resolve hoisted subdep");
    assert_eq!(
        dunce::canonicalize(Path::new(sub_dep_path)).expect("canonicalize sub_dep_path"),
        real_sub_dep,
    );
}

/// `--long` appends the description, repository, and filesystem path
/// under each node.
#[test]
fn list_in_long_format_appends_manifest_details() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "project",
            "version": "0.0.0",
            "dependencies": { HELLO: "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    run_ok(&workspace, &["install"]);

    let output = run_ok(&workspace, &["list", "--long"]);
    assert!(output.contains(&format!("{HELLO}@1.0.0")), "long output: {output}");
    assert!(
        output.contains("A package with a hello world js bin"),
        "description line missing: {output}",
    );
    assert!(
        output.contains(
            "https://github.com/pnpm/pnpm/tree/master/test/packages/hello-world-js-bin@1.0.0"
        ),
        "repository line missing: {output}",
    );
    // The virtual-store dirname identifies the path line without
    // assuming the platform's path separators.
    assert!(
        output.contains(&format!("{}@1.0.0", HELLO.replace('/', "+"))),
        "package path line missing: {output}",
    );

    // `ll` is `list --long`.
    let ll_output = run_ok(&workspace, &["ll"]);
    assert_eq!(ll_output, output);
}

/// The exact flags electron-builder's node-module collector passes to
/// `pnpm list`; the CLI rejecting `--loglevel` breaks Electron packaging
/// ([pnpm/pnpm#14024](https://github.com/pnpm/pnpm/issues/14024)).
#[test]
fn list_accepts_the_global_loglevel_flag() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "app", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");

    let output = pacquet
        .with_arg("list")
        .with_arg("--prod")
        .with_arg("--json")
        .with_arg("--depth")
        .with_arg("Infinity")
        .with_arg("--loglevel")
        .with_arg("error")
        .output()
        .expect("spawn pacquet list");

    assert!(
        output.status.success(),
        "list with --loglevel should succeed:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );

    drop(root);
}

mod local_refs;
mod manifest_formats;
mod workspace;

#[test]
fn lockfile_only_finder_reads_manifest_from_configured_store_without_modules() {
    let (_root, workspace, _registry) = setup_registry();
    fs::write(
        workspace.join("package.json"),
        json!({
            "dependencies": { "@pnpm.e2e/abc": "1.0.0" },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"
module.exports = { finders: {
  cached: ctx => ctx.readManifest()?.peerDependencies?.['@pnpm.e2e/peer-a'] === '^1.0.0'
} }
",
    )
    .unwrap();
    run_ok(&workspace, &["install", "--lockfile-only"]);
    run_ok(&workspace, &["fetch"]);
    if workspace.join("node_modules").exists() {
        fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    }
    let output = run_ok(&workspace, &["list", "--lockfile-only", "--find-by=cached", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(parsed[0]["dependencies"]["@pnpm.e2e/abc"]["version"], "1.0.0");
    let why = run_ok(&workspace, &["why", "--lockfile-only", "--find-by=cached"]);
    assert!(why.contains("@pnpm.e2e/abc"), "{why}");
    assert!(!workspace.join("node_modules").exists());
}
