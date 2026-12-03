//! End-to-end tests for global package management (`add -g`, `remove -g`,
//! `update -g`, `list -g`). The happy paths need the mocked registry and
//! create real symlinks / bin shims, so they are Unix-gated.

#[cfg(unix)]
use crate::_utils::without_colors;
use assert_cmd::cargo::CommandCargoExt;
use command_extra::CommandExtra;
#[cfg(unix)]
use pnpm_testing_utils_registry::bin::AddMockedRegistry;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
#[cfg(unix)]
use pnpm_testing_utils_registry::command_env::CommandTestExt;
#[cfg(unix)]
use std::path::{
    Path,
    PathBuf,
};
use std::{
    fs,
    process::Command,
};

/// Create the global bin directory and seed the mocked registry / store /
/// cache. A `-g` install anchors its config at the pnpm home (not the caller
/// project), so its registry goes in the pnpm home's `.npmrc`. `storeDir` /
/// `cacheDir` go in the global `config.yaml` of [`with_global_env`], pinning
/// a per-test store so a build's side-effects cache can't leak across runs.
#[cfg(unix)]
pub(crate) fn prepare_global_home(pnpm_home: &Path, npmrc_info: &AddMockedRegistry) {
    fs::create_dir_all(pnpm_home.join("bin")).expect("create global bin dir");
    fs::write(pnpm_home.join(".npmrc"), format!("registry={}\n", npmrc_info.mock_instance.url()))
        .expect("seed the pnpm-home npmrc");
    let config_yaml = global_config_yaml(pnpm_home);
    fs::create_dir_all(config_yaml.parent().expect("config parent")).expect("create config home");
    fs::write(config_yaml, global_store_settings(npmrc_info)).expect("seed the global config");
}

/// The `config.yaml` lines with which [`prepare_global_home`] pins the store
/// and cache.
#[cfg(unix)]
pub(crate) fn global_store_settings(npmrc_info: &AddMockedRegistry) -> String {
    format!(
        "storeDir: {}\ncacheDir: {}\n",
        npmrc_info.store_dir.display(),
        npmrc_info.cache_dir.display(),
    )
}

/// Append `yaml` to the global `config.yaml` that [`prepare_global_home`]
/// seeds.
#[cfg(unix)]
pub(crate) fn append_global_config(pnpm_home: &Path, yaml: &str) {
    let path = global_config_yaml(pnpm_home);
    let mut config = fs::read_to_string(&path).expect("read the global config");
    config.push_str(yaml);
    fs::write(path, config).expect("write the global config");
}

/// Anchor `command` at `workspace` with `PNPM_HOME` set and the global bin
/// directory prepended to `PATH` (so `checkGlobalBinDir` passes for the
/// mutating commands).
#[cfg(unix)]
pub(crate) fn with_global_env(command: Command, workspace: &Path, pnpm_home: &Path) -> Command {
    // macOS temp paths use `/var` as an alias for `/private/var`, while
    // scanning a hash symlink canonicalizes its install directory. Give the
    // command the canonical fixture home so containment checks compare paths
    // with the same spelling.
    let pnpm_home = match fs::canonicalize(pnpm_home) {
        Ok(pnpm_home) => pnpm_home,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = pnpm_home.parent().expect("pnpm test home parent");
            fs::canonicalize(parent)
                .expect("canonicalize the pnpm test home parent")
                .join(pnpm_home.file_name().expect("pnpm test home name"))
        }
        Err(error) => panic!("canonicalize the pnpm test home: {error}"),
    };
    let global_bin = pnpm_home.join("bin");
    let existing_path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{existing_path}", global_bin.display());
    command
        .with_current_dir(workspace)
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("HOME", &pnpm_home)
        .with_env("PATH", path)
        .with_env("XDG_STATE_HOME", pnpm_home.join("state-home"))
        .with_env("XDG_CONFIG_HOME", pnpm_home.join("config-home"))
        .with_env("XDG_CACHE_HOME", pnpm_home.join("cache-home"))
        .without_ambient_pnpm_config()
}

#[cfg(unix)]
pub(crate) fn global_command(workspace: &Path, pnpm_home: &Path) -> Command {
    with_global_env(Command::cargo_bin("pnpm").expect("find the pnpm binary"), workspace, pnpm_home)
}

#[cfg(unix)]
#[test]
fn global_install_links_approved_agent_skill_into_home() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    append_global_config(
        &pnpm_home,
        "globalPackagesConfig:\n  permissions:\n    '@pnpm.e2e/with-agent-skills':\n      skills: true\n",
    );
    fs::create_dir_all(pnpm_home.join(".claude").join("skills")).expect("create agent dir");

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/with-agent-skills@1.0.0"])
        .assert()
        .success();

    let link = pnpm_home
        .join(".claude")
        .join("skills")
        .join("guide");
    assert!(link.symlink_metadata().is_ok(), "approved global skill should be linked in home");
    let target = fs::canonicalize(&link).expect("resolve skill link");
    assert!(
        target.ends_with(Path::new("skills").join("guide")),
        "skill link should target package skills dir: {target:?}",
    );
    assert!(
        !workspace
            .join(".claude")
            .join("skills")
            .join("guide")
            .exists(),
        "global install should not pollute project state",
    );

    let gitignore = link.with_file_name(".gitignore");
    assert!(fs::read_to_string(&gitignore).expect("read skill ignore").contains("/guide"));
    global_command(&workspace, &pnpm_home)
        .with_args(["remove", "-g", "@pnpm.e2e/with-agent-skills"])
        .assert()
        .success();
    assert!(link.symlink_metadata().is_err(), "remove should unlink the global skill");
    assert!(!gitignore.exists(), "remove should clear the managed ignore rule");

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn global_permissions_approve_records_and_links_skill() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::create_dir_all(pnpm_home.join(".claude").join("skills")).expect("create agent dir");

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/with-agent-skills@1.0.0"])
        .assert()
        .success();
    assert!(
        !pnpm_home
            .join(".claude")
            .join("skills")
            .join("guide")
            .exists(),
    );

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "permissions:\n  '@pnpm.e2e/with-agent-skills': {skills: true}\n",
    )
    .expect("write project approval");
    let result = global_command(&workspace, &pnpm_home)
        .with_args(["permissions", "approve", "-g", "unrelated-package"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_APPROVE_NON_INTERACTIVE"), "{stderr}");
    assert!(
        pnpm_home
            .join(".claude/skills/guide")
            .symlink_metadata()
            .is_err(),
        "project approval must never link a global skill",
    );

    global_command(&workspace, &pnpm_home)
        .with_args(["permissions", "approve", "-g", "@pnpm.e2e/with-agent-skills"])
        .assert()
        .success();

    let config = fs::read_to_string(global_config_yaml(&pnpm_home)).expect("read global config");
    assert!(
        config.contains("'@pnpm.e2e/with-agent-skills':") && config.contains("skills: true"),
        "global skill decision should be recorded: {config}",
    );
    assert!(
        pnpm_home
            .join(".claude")
            .join("skills")
            .join("guide")
            .exists(),
    );

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn global_approve_denies_and_prunes_skill() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::create_dir_all(pnpm_home.join(".claude").join("skills")).expect("create agent dir");

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/with-agent-skills@1.0.0"])
        .assert()
        .success();
    global_command(&workspace, &pnpm_home)
        .with_args(["approve", "-g", "@pnpm.e2e/with-agent-skills"])
        .assert()
        .success();
    assert!(
        pnpm_home
            .join(".claude")
            .join("skills")
            .join("guide")
            .exists(),
    );

    global_command(&workspace, &pnpm_home)
        .with_args(["approve", "-g", "!@pnpm.e2e/with-agent-skills"])
        .assert()
        .success();

    let config = fs::read_to_string(global_config_yaml(&pnpm_home)).expect("read global config");
    assert!(config.contains("skills: false"), "global denial should be recorded: {config}");
    assert!(
        !pnpm_home
            .join(".claude")
            .join("skills")
            .join("guide")
            .exists(),
        "denied global skill should be pruned",
    );

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn global_permissions_migrate_effective_policy_and_keep_both_capabilities() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    fs::create_dir_all(&global_pkg_dir).expect("create global packages directory");
    fs::write(
        global_pkg_dir.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  undecided-build: false\npermissions:\n  undecided-build: {build: 'set this to true or false'}\n  denied: {build: true, skills: true}\n",
    )
    .expect("write legacy policy");
    append_global_config(
        &pnpm_home,
        "globalPackagesConfig:\n  permissions:\n    denied: {build: false, skills: false}\n",
    );

    let output = run_global_prompt(
        &workspace,
        &pnpm_home,
        &["approve", "-g", "future-package"],
        ("Provide agent skills", " j \r"),
    );
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));

    let config = fs::read_to_string(global_config_yaml(&pnpm_home)).expect("read global config");
    let config: serde_json::Value = serde_saphyr::from_str(&config).expect("read global policy");
    let permissions = &config["globalPackagesConfig"]["permissions"];
    assert_eq!(permissions["denied"], serde_json::json!({"build": false, "skills": false}));
    assert_eq!(permissions["undecided-build"]["build"], false);
    assert_eq!(permissions["future-package"], serde_json::json!({"build": true, "skills": true}));
}

#[cfg(unix)]
#[test]
fn global_approve_all_retries_a_failed_rebuild() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    let source = root.path().join("retry-build");
    fs::create_dir_all(&source).expect("create package source");
    fs::write(
        source.join("package.json"),
        r#"{"name":"retry-build","version":"1.0.0","scripts":{"install":"node build.cjs"}}"#,
    )
    .expect("write package manifest");
    fs::write(
        source.join("build.cjs"),
        "if (process.env.PNPM_TEST_FAIL_BUILD) process.exit(1); require('node:fs').writeFileSync('built.txt', 'built')",
    )
    .expect("write fixture build script");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", &format!("file:{}", source.display())])
        .assert()
        .success();

    let group = pnpm_global::find_global_package(&pnpm_home.join("global/v11"), "retry-build")
        .expect("scan global packages")
        .expect("find installed group");
    let built = group.install_dir.join("node_modules/retry-build/built.txt");
    global_command(&workspace, &pnpm_home)
        .with_env("PNPM_TEST_FAIL_BUILD", "1")
        .with_args(["approve", "-g", "--all"])
        .assert()
        .failure();
    assert!(!built.exists(), "the failed build should not produce its output");

    global_command(&workspace, &pnpm_home)
        .with_args(["approve", "-g", "--all"])
        .assert()
        .success();
    assert!(built.exists(), "the next approval must retry the unfinished build");
}

#[cfg(unix)]
#[test]
fn global_build_approval_links_the_skills_the_build_creates() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::create_dir_all(pnpm_home.join(".claude/skills")).expect("create agent dir");
    append_global_config(
        &pnpm_home,
        "globalPackagesConfig:\n  permissions:\n    built-skill:\n      skills: true\n",
    );
    let source = root.path().join("built-skill");
    fs::create_dir_all(&source).expect("create package source");
    fs::write(
        source.join("package.json"),
        r#"{"name":"built-skill","version":"1.0.0","scripts":{"install":"node build.cjs"}}"#,
    )
    .expect("write package manifest");
    fs::write(
        source.join("build.cjs"),
        "const fs = require('node:fs'); fs.mkdirSync('skills/guide', {recursive: true}); fs.writeFileSync('skills/guide/SKILL.md', '# guide')",
    )
    .expect("write fixture build script");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", &format!("file:{}", source.display())])
        .assert()
        .success();
    let link = pnpm_home.join(".claude/skills/guide");
    assert!(link.symlink_metadata().is_err(), "the blocked build has not created the skill");

    global_command(&workspace, &pnpm_home)
        .with_args(["approve", "-g", "--all"])
        .assert()
        .success();
    assert!(link.join("SKILL.md").is_file(), "the approved skill the build created is linked");
}

#[cfg(unix)]
#[test]
fn global_add_prompts_for_pending_skills() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::create_dir_all(pnpm_home.join(".claude/skills")).expect("create agent dir");
    let user_skill = root.path().join("user-skill");
    fs::create_dir_all(&user_skill).expect("create user skill");
    fs::write(user_skill.join("SKILL.md"), "# user skill").expect("write user skill");
    std::os::unix::fs::symlink(&user_skill, pnpm_home.join(".claude/skills/guide"))
        .expect("link user skill");
    let package = root.path().join("with-build-and-skills");
    fs::create_dir_all(package.join("skills/guide")).expect("create package skill");
    fs::write(
        package.join("package.json"),
        r#"{"name":"with-build-and-skills","version":"1.0.0","scripts":{"install":"node build.cjs"}}"#,
    )
    .expect("write package manifest");
    fs::write(
        package.join("build.cjs"),
        "require('node:fs').writeFileSync('build-approved.txt', 'built')",
    )
    .expect("write build script");
    fs::write(package.join("skills/guide/SKILL.md"), "# guide").expect("write package skill");
    append_global_config(
        &pnpm_home,
        "globalPackagesConfig:\n  skills:\n    dirs:\n      - .claude/skills\n",
    );

    let output = run_global_prompt(
        &workspace,
        &pnpm_home,
        &["add", "-g", &format!("file:{}", package.display())],
        ("Choose which packages to approve", " j \r"),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains("Choose which packages to approve"), "{stdout}");
    assert!(stdout.contains("with-build-and-skills  skills"), "{stdout}");
    assert!(stdout.contains("with-build-and-skills (local)  build"), "{stdout}");
    let config = fs::read_to_string(global_config_yaml(&pnpm_home)).expect("read global config");
    assert!(config.contains("build: true"), "{config}");
    assert!(config.contains("skills: true"), "{config}");
    let group =
        pnpm_global::find_global_package(&pnpm_home.join("global/v11"), "with-build-and-skills")
            .expect("scan global packages")
            .expect("find installed group");
    assert!(
        group.install_dir.join("node_modules/with-build-and-skills/build-approved.txt").is_file(),
        "the approved build should run before activation",
    );
    let home_skill = pnpm_home.join(".claude/skills/guide");
    assert!(
        fs::symlink_metadata(&home_skill)
            .expect("inspect existing user skill")
            .file_type()
            .is_symlink(),
        "the existing user skill link should be preserved",
    );
    assert_eq!(
        fs::read_to_string(home_skill.join("SKILL.md")).expect("read existing user skill"),
        "# user skill",
    );
    let installed_skill =
        fs::canonicalize(group.install_dir.join("node_modules/with-build-and-skills/skills/guide"))
            .expect("canonicalize installed skill");
    assert!(
        fs::read_dir(pnpm_home.join(".claude/skills"))
            .expect("read agent skill directory")
            .filter_map(Result::ok)
            .any(|entry| {
                fs::canonicalize(entry.path()).is_ok_and(|path| path == installed_skill)
            }),
        "the approved skill should be linked under a prefixed name",
    );
    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_prompts_for_pending_skills_of_an_unchanged_group() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    append_global_config(
        &pnpm_home,
        "globalPackagesConfig:\n  skills:\n    dirs:\n      - .claude/skills\n",
    );
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/with-agent-skills"])
        .assert()
        .success();
    let skills_dir = pnpm_home.join(".claude/skills");
    assert_eq!(symlink_entries(&skills_dir), Vec::<PathBuf>::new());

    let output = run_global_prompt(
        &workspace,
        &pnpm_home,
        &["update", "-g"],
        ("Choose which packages to approve", " \r"),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("@pnpm.e2e/with-agent-skills  skills"), "{stdout}");
    let config = fs::read_to_string(global_config_yaml(&pnpm_home)).expect("read global config");
    assert!(config.contains("skills: true"), "{config}");
    assert!(
        !symlink_entries(&skills_dir).is_empty(),
        "the approved skills of the unchanged group should be linked",
    );
    drop((root, npmrc_info));
}

#[cfg(unix)]
fn run_global_prompt(
    workspace: &Path,
    pnpm_home: &Path,
    args: &[&str],
    (prompt, answer): (&str, &str),
) -> std::process::Output {
    without_colors(with_global_env(Command::new("python3"), workspace, pnpm_home))
        .with_env("CI", "false")
        .without_env("GITHUB_ACTION")
        .with_env("PNPM_TEST_PROMPT_TEXT", prompt)
        .with_env("PNPM_TEST_PROMPT_ANSWER", answer)
        .with_arg("-c")
        .with_arg(include_str!("../fixtures/terminal_prompt.py"))
        .with_arg(env!("CARGO_BIN_EXE_pnpm"))
        .with_args(args)
        .output()
        .expect("run the interactive global command in a pseudo-terminal")
}

#[cfg(unix)]
fn global_shim_command(workspace: &Path, pnpm_home: &Path, root: &Path, registry: &str) -> Command {
    global_command(workspace, pnpm_home)
        .with_env("XDG_STATE_HOME", root.join("state"))
        .with_env("XDG_CONFIG_HOME", root.join("config"))
        .with_env("XDG_CACHE_HOME", root.join("cache-home"))
        .with_env("PNPM_CONFIG_REGISTRY", registry)
}

#[cfg(unix)]
fn symlink_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|ft| ft.is_symlink()))
        .map(|entry| entry.path())
        .collect()
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
struct FixtureEntry {
    path: PathBuf,
    kind: &'static str,
    payload: Vec<u8>,
}

#[cfg(unix)]
fn snapshot_tree(root: &Path) -> Vec<FixtureEntry> {
    let mut entries = walkdir::WalkDir::new(root)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .map(|entry| {
            let entry = entry.expect("walk the global fixture tree");
            let path = entry
                .path()
                .strip_prefix(root)
                .expect("fixture entry is under its root");
            if entry.file_type().is_dir() {
                FixtureEntry { path: path.to_path_buf(), kind: "directory", payload: Vec::new() }
            } else if entry.file_type().is_symlink() {
                FixtureEntry {
                    path: path.to_path_buf(),
                    kind: "symlink",
                    payload: fs::read_link(entry.path())
                        .expect("read fixture symlink")
                        .to_string_lossy()
                        .into_owned()
                        .into_bytes(),
                }
            } else {
                FixtureEntry {
                    path: path.to_path_buf(),
                    kind: "file",
                    payload: fs::read(entry.path()).expect("read fixture file"),
                }
            }
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    entries
}

#[cfg(unix)]
fn dependency_manifest_path(install_dir: &Path, alias: &str) -> PathBuf {
    install_dir
        .join("node_modules")
        .join(alias)
        .join("package.json")
}

#[cfg(unix)]
fn seed_global_group(
    global_pkg_dir: &Path,
    hash: &str,
    packages: &[(&str, Option<&str>)],
) -> PathBuf {
    let install_dir = global_pkg_dir.join(format!("{hash}-install"));
    fs::create_dir_all(&install_dir).expect("create seeded global install directory");
    let dependencies = packages
        .iter()
        .map(|(alias, _)| ((*alias).to_string(), serde_json::json!("1.0.0")))
        .collect::<serde_json::Map<_, _>>();
    fs::write(
        install_dir.join("package.json"),
        serde_json::json!({ "dependencies": dependencies }).to_string(),
    )
    .expect("write seeded global group manifest");
    for (alias, manifest) in packages {
        let manifest_path = dependency_manifest_path(&install_dir, alias);
        fs::create_dir_all(manifest_path.parent().expect("dependency manifest parent"))
            .expect("create seeded global dependency directory");
        if let Some(manifest) = manifest {
            fs::write(manifest_path, manifest).expect("write seeded global dependency manifest");
        }
    }
    std::os::unix::fs::symlink(
        install_dir.file_name().expect("seeded install directory name"),
        global_pkg_dir.join(hash),
    )
    .expect("link seeded global group");
    install_dir
}

#[cfg(unix)]
fn assert_fixture_paths(root: &Path, paths: &[&Path]) {
    for path in paths {
        assert!(
            path.starts_with(root),
            "global test fixture path {} must stay under {}",
            path.display(),
            root.display(),
        );
    }
}

/// `pacquet add -g <pkg>` installs the package under the global packages
/// directory, links its bin into the global bin directory, and records a
/// cache-keyed hash symlink. `list -g` then reports it, and `remove -g`
/// tears it all down.
#[cfg(unix)]
#[test]
fn global_add_list_remove_round_trip() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_bin = pnpm_home.join("bin");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);

    // add -g
    global_command(&workspace, &pnpm_home)
        .with_arg("add")
        .with_arg("-g")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        global_bin.join("touch-file-one-bin").exists(),
        "the package's bin should be linked into the global bin directory",
    );
    let links = symlink_entries(&global_pkg_dir);
    assert_eq!(links.len(), 1, "exactly one cache-keyed hash symlink should exist: {links:?}");

    // list -g --parseable
    let output = global_command(&workspace, &pnpm_home)
        .with_arg("list")
        .with_arg("-g")
        .with_arg("--parseable")
        .output()
        .expect("run list -g");
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("list -g --parseable:\n{stdout}");
    assert!(stdout.contains("touch-file-one-bin"), "list -g should report the installed package");

    // remove -g
    global_command(&workspace, &pnpm_home)
        .with_arg("remove")
        .with_arg("-g")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        !global_bin.join("touch-file-one-bin").exists(),
        "remove -g should unlink the package's bin",
    );
    assert!(
        symlink_entries(&global_pkg_dir).is_empty(),
        "remove -g should delete the hash symlink",
    );

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn global_add_installs_alternate_manifest_packages_and_removes_their_bins() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    let global_dir = pnpm_home.join("global").join("v11");
    for (name, filename, manifest, bin_name) in [
        (
            "local-yaml-package",
            "package.yaml",
            "name: local-yaml-package\nversion: 1.0.0\nbin:\n  local-yaml-command: cli.js\n",
            "local-yaml-command",
        ),
        (
            "local-json5-package",
            "package.json5",
            "{ name: 'local-json5-package', version: '1.0.0', bin: { 'local-json5-command': 'cli.js' } }",
            "local-json5-command",
        ),
    ] {
        let package_dir = root
            .path()
            .join(format!("{name}-fixture"));
        fs::create_dir_all(&package_dir).expect("create local package");
        fs::write(package_dir.join(filename), manifest).expect("write local package manifest");
        fs::write(package_dir.join("cli.js"), "").expect("write package bin");

        global_command(&workspace, &pnpm_home)
            .with_args(["add", "-g", &format!("file:{}", package_dir.display())])
            .assert()
            .success();

        assert!(
            pnpm_global::find_global_package(&global_dir, name)
                .expect("scan global packages")
                .is_some(),
            "the {filename} package should be installed under its declared name",
        );
        let global_bin = pnpm_home.join("bin");
        let bin_path = global_bin.join(bin_name);
        assert!(bin_path.exists(), "the {filename} bin should be linked");

        global_command(&workspace, &pnpm_home)
            .with_args(["remove", "-g", name])
            .assert()
            .success();

        assert!(!bin_path.exists(), "remove -g should unlink the {filename} bin");
        assert!(
            symlink_entries(&global_dir).is_empty(),
            "remove -g should delete the {filename} hash symlink",
        );
    }
}

#[cfg(unix)]
#[test]
fn global_add_of_several_groups_summarizes_every_group() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    let output = without_colors(global_command(&workspace, &pnpm_home))
        .with_args(["add", "-g", "is-positive", "is-negative"])
        .output()
        .expect("run add -g");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "add -g failed: {stdout}");
    assert!(stdout.contains("+ is-positive"), "{stdout}");
    assert!(stdout.contains("+ is-negative"), "{stdout}");

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn global_add_does_not_publish_skills_or_summary_for_failed_activation() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    append_global_config(
        &pnpm_home,
        "globalPackagesConfig:\n  permissions:\n    alpha: {skills: true}\n    beta: {skills: true}\n",
    );
    let skill_dir = pnpm_home.join(".claude/skills");
    fs::create_dir_all(&skill_dir).expect("create agent directory");
    let selectors = ["alpha", "beta"].map(|name| {
        let dir = root.path().join(name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(
            dir.join("package.json"),
            serde_json::json!({ "name": name, "version": "1.0.0", "bin": { "shared-tool": "cli.js" } })
                .to_string(),
        )
        .expect("write manifest");
        fs::write(dir.join("cli.js"), "#!/usr/bin/env node\n").expect("write bin");
        let skill = dir.join("skills").join(name);
        fs::create_dir_all(&skill).expect("create skill dir");
        fs::write(skill.join("SKILL.md"), "# Fixture skill\n").expect("write skill");
        format!("file:{}", dir.display())
    });

    let output = without_colors(global_command(&workspace, &pnpm_home))
        .with_arg("add")
        .with_arg("-g")
        .with_args(&selectors)
        .output()
        .expect("run add -g");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "add -g should fail: {stdout}");
    assert!(stderr.contains("ERR_PNPM_GLOBAL_BIN_CONFLICT"), "{stderr}");
    assert!(!stdout.contains("+ alpha"), "{stdout}");
    assert!(!stdout.contains("+ beta"), "{stdout}");

    assert!(skill_dir.join("alpha/SKILL.md").is_file(), "activated group's skill should link");
    assert!(
        skill_dir
            .join("beta")
            .symlink_metadata()
            .is_err(),
        "rejected skill must stay unpublished",
    );
    let rules = fs::read_to_string(skill_dir.join(".gitignore")).expect("read skill ignore rules");
    assert!(rules.contains("/alpha\n") && !rules.contains("/beta\n"), "{rules}");

    drop(npmrc_info);
    drop(root);
}

/// A mutating global command must create a missing global bin directory
/// instead of failing `ERR_PNPM_PNPM_DIR_NOT_WRITABLE`, pnpm's config
/// reader runs `mkdir -p` on the bin dir for every `--global` command. A
/// fresh `PNPM_HOME` whose `bin` is on `PATH` but not yet on disk (e.g.
/// provisioned by a CI setup action) must work on the first `add -g` /
/// `runtime set -g`.
#[cfg(unix)]
#[test]
fn global_add_creates_a_missing_global_bin_dir() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_bin = pnpm_home.join("bin");
    // Seed the pnpm home like `prepare_global_home`, but leave `bin`
    // uncreated: `global_command` still puts the (absent) dir on PATH.
    fs::create_dir_all(&pnpm_home).expect("create the pnpm home");
    fs::write(pnpm_home.join(".npmrc"), format!("registry={}\n", npmrc_info.mock_instance.url()))
        .expect("seed the pnpm-home npmrc");
    let config_yaml = global_config_yaml(&pnpm_home);
    fs::create_dir_all(config_yaml.parent().expect("config parent")).expect("create config home");
    fs::write(config_yaml, global_store_settings(&npmrc_info)).expect("seed the global config");

    global_command(&workspace, &pnpm_home)
        .with_arg("add")
        .with_arg("-g")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        global_bin.join("touch-file-one-bin").exists(),
        "the global bin dir should have been created and the bin linked into it",
    );

    drop(npmrc_info);
    drop(root);
}

/// `pnpm add -g node@22.0.0` installs the Node.js runtime, because a bare
/// tool name names the tool. A Package URL names a package in a registry,
/// so the global path has to install that package instead, the mark a purl
/// carries reaches `tool_install_selectors` through the group each request
/// splits into.
#[cfg(unix)]
#[test]
fn global_add_installs_the_npm_package_a_purl_names() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "pkg:npm/node@22.0.0"])
        .assert()
        .success();

    let links = symlink_entries(&global_pkg_dir);
    assert_eq!(links.len(), 1, "exactly one cache-keyed hash symlink should exist: {links:?}");
    let install_dir = global_pkg_dir.join(fs::read_link(&links[0]).expect("read the hash symlink"));
    let manifest = fs::read_to_string(install_dir.join("package.json"))
        .expect("read the global group manifest");
    assert!(manifest.contains(r#""node": "22.0.0""#), "{manifest}");
    let installed = fs::canonicalize(install_dir.join("node_modules/node"))
        .expect("resolve the installed node package");
    let slots = fs::canonicalize(npmrc_info.store_dir.join("v11/links/@/node/22.0.0"))
        .expect("resolve the node slots");
    assert!(
        installed.starts_with(slots),
        "the npm package the purl names must be the one installed: {installed:?}",
    );

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn global_add_normalizes_bin_parent_segments_and_removes_the_shim() {
    use assert_cmd::assert::OutputAssertExt;

    for (target, file) in [
        ("../dist/cli.js", "dist/cli.js"),
        (r"..\dist\cli.js", "dist/cli.js"),
        ("../dist/cli:dev.js", "dist/cli:dev.js"),
    ] {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let pnpm_home = root.path().join("pnpm-home");
        prepare_global_home(&pnpm_home, &npmrc_info);
        let package_dir = root.path().join("tool");
        fs::create_dir_all(package_dir.join("dist")).unwrap();
        fs::write(
            package_dir.join("package.json"),
            serde_json::json!({
                "name": "example-tool",
                "version": "1.0.0",
                "bin": { "example-tool": target },
            })
            .to_string(),
        )
        .unwrap();
        fs::write(package_dir.join(file), "#!/usr/bin/env node\nconsole.log('internal target')\n")
            .unwrap();
        let selector = format!("file:{}", package_dir.display());
        global_command(&workspace, &pnpm_home)
            .with_args(["add", "-g", &selector])
            .assert()
            .success();
        let shim = pnpm_home.join("bin/example-tool");
        Command::new(&shim)
            .assert()
            .success()
            .stdout("internal target\n");
        global_command(&workspace, &pnpm_home)
            .with_args(["remove", "-g", "example-tool"])
            .assert()
            .success();
        assert!(!shim.exists());
        drop((root, npmrc_info));
    }
}

/// A global add must materialize the added package's transitive
/// `optionalDependencies` in the group's virtual store: a missing slot
/// dangles the alias symlink, and the globally installed bin then fails at
/// runtime with "Missing optional dependency" (e.g. `@openai/codex`'s
/// platform binary).
#[cfg(unix)]
#[test]
fn global_add_materializes_transitive_optional_dependencies() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/pkg-with-good-optional"])
        .assert()
        .success();

    let links = symlink_entries(&global_pkg_dir);
    assert_eq!(links.len(), 1, "exactly one cache-keyed hash symlink should exist: {links:?}");
    // The hash symlink's target is relative to the global packages dir.
    let install_dir = global_pkg_dir.join(fs::read_link(&links[0]).expect("read the hash symlink"));
    let package_dir =
        fs::canonicalize(install_dir.join("node_modules/@pnpm.e2e/pkg-with-good-optional"))
            .expect("resolve the installed package");
    let slot_modules_dir = package_dir
        .parent()
        .and_then(Path::parent)
        .expect("the package sits in its slot's node_modules");
    assert!(
        slot_modules_dir.join("is-positive/package.json").exists(),
        "the transitive optional dependency must be materialized and its alias symlink must resolve",
    );

    drop(npmrc_info);
    drop(root);
}

/// A global group's packages live in the global virtual store, where Node
/// cannot walk up to the group's hidden hoisted modules dir. The bin shim
/// puts that dir on `NODE_PATH`, so a package that requires a dependency it
/// does not declare still finds it (a native addon loader requiring its
/// parent's platform package, for example).
#[cfg(unix)]
#[test]
fn global_bin_resolves_hoisted_dependencies() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/bin-requires-hoisted-dep"])
        .assert()
        .success();

    let output = Command::new(pnpm_home.join("bin/bin-requires-hoisted-dep"))
        .with_current_dir(&workspace)
        .without_env("NODE_PATH")
        .output()
        .expect("run the installed global bin");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "@pnpm.e2e/dep-of-pkg-with-1-dep\n");

    drop(npmrc_info);
    drop(root);
}

/// `pnpm setup` installs the standalone executable through this exact
/// command shape. Its package files include the bundled node-gyp payload,
/// while its lifecycle scripts must remain disabled.
#[cfg(unix)]
#[test]
fn global_add_installs_standalone_package_files_without_scripts() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm-home");
    // Keep the package on the checkout filesystem so macOS resolves it
    // outside the symlinked `/var` temp root used for the global home.
    let target_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target");
    let package_dir = tempfile::tempdir_in(target_dir).expect("create local package");
    fs::write(
        package_dir.path().join("package.json"),
        r#"{ "name": "@pnpm/exe", "version": "12.0.0", "files": ["dist/"], "scripts": { "install": "exit 1" } }"#,
    )
    .expect("write local package manifest");
    let bundled_node_gyp = package_dir.path().join("dist/node_modules/node-gyp/bin/node-gyp.js");
    fs::create_dir_all(bundled_node_gyp.parent().unwrap()).expect("create bundled node-gyp dir");
    fs::write(&bundled_node_gyp, "").expect("write bundled node-gyp");
    fs::create_dir_all(pnpm_home.join("bin")).expect("create global bin dir");
    // Pin a per-test store/cache so `add -g` cannot read from or write to the
    // developer/CI machine's default global store (as `prepare_global_home`
    // does).
    let store_dir = root.path().join("pacquet-store");
    let cache_dir = root.path().join("pacquet-cache");
    let config_yaml = global_config_yaml(&pnpm_home);
    fs::create_dir_all(config_yaml.parent().expect("config parent")).expect("create config home");
    fs::write(
        config_yaml,
        format!(
            "storeDir: {}\ncacheDir: {}\nenableGlobalVirtualStore: false\nignoreScripts: false\n",
            store_dir.display(),
            cache_dir.display(),
        ),
    )
    .expect("seed the global config");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    fs::create_dir_all(&global_pkg_dir).expect("create global package dir");
    fs::write(global_pkg_dir.join("pnpm-workspace.yaml"), "dangerouslyAllowAllBuilds: true\n")
        .expect("allow package build scripts");

    global_command(&workspace, &pnpm_home)
        .with_env("PNPM_CONFIG_IGNORE_SCRIPTS", "false")
        .with_arg("add")
        .with_arg("-g")
        .with_arg("--ignore-scripts")
        .with_arg(format!("file:{}", package_dir.path().display()))
        .assert()
        .success();

    let links = symlink_entries(&global_pkg_dir);
    assert_eq!(links.len(), 1, "exactly one global package group should be installed");
    let install_dir = global_pkg_dir.join(fs::read_link(&links[0]).expect("read group symlink"));
    assert!(
        install_dir
            .join("node_modules/@pnpm/exe/dist/node_modules/node-gyp/bin/node-gyp.js")
            .exists(),
        "the standalone package's bundled node-gyp must be installed",
    );

    drop(root);
}

/// The global `config.yaml` of a [`global_command`] run with `pnpm_home`.
#[cfg(unix)]
pub(crate) fn global_config_yaml(pnpm_home: &Path) -> PathBuf {
    pnpm_home
        .join("config-home")
        .join("pnpm")
        .join("config.yaml")
}

/// A build approved during a global install must persist to
/// `globalPackagesConfig` in the global `config.yaml` (where the next global
/// install reads it back), not to the throwaway per-group install dir.
/// Regression test: the group install pins `workspace_dir` to the install
/// dir, which `approve-builds` would otherwise use as the `allowBuilds`
/// write target.
#[cfg(unix)]
#[test]
fn global_add_persists_build_approvals_to_the_global_config() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_env("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS", "1")
        .with_arg("add")
        .with_arg("-g")
        .with_arg("@pnpm.e2e/install-script-example")
        .assert()
        .success();

    let config_yaml = fs::read_to_string(global_config_yaml(&pnpm_home))
        .expect("the build decision should persist to the global config");
    assert_eq!(
        config_yaml,
        format!(
            "{}{}",
            global_store_settings(&npmrc_info),
            "globalPackagesConfig:\n  permissions:\n    '@pnpm.e2e/install-script-example':\n      build: true\n"
        ),
    );
    assert!(!global_pkg_dir.join("pnpm-workspace.yaml").exists());

    // No per-group install dir should carry the decision.
    for entry in fs::read_dir(&global_pkg_dir).expect("read global packages dir").flatten() {
        if entry.file_type().is_ok_and(|file_type| file_type.is_dir())
            && let Ok(text) = fs::read_to_string(entry.path().join("pnpm-workspace.yaml"))
        {
            assert!(
                !text.contains("allowBuilds:"),
                "an install group must not carry the allowBuilds decision: {}",
                entry.path().display(),
            );
        }
    }

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn approve_builds_global_approves_every_install_group() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);

    for package in [
        "@pnpm.e2e/install-script-example@1.0.0",
        "@pnpm.e2e/pre-and-postinstall-scripts-example@1.0.0",
    ] {
        global_command(&workspace, &pnpm_home)
            .with_args(["add", "-g", package])
            .assert()
            .success();
    }

    let install_script =
        pnpm_global::find_global_package(&global_pkg_dir, "@pnpm.e2e/install-script-example")
            .expect("scan global packages")
            .expect("find install-script group")
            .install_dir
            .join("node_modules/@pnpm.e2e/install-script-example/generated-by-install.js");
    let postinstall = pnpm_global::find_global_package(
        &global_pkg_dir,
        "@pnpm.e2e/pre-and-postinstall-scripts-example",
    )
    .expect("scan global packages")
    .expect("find pre-and-postinstall group")
    .install_dir
    .join("node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example/generated-by-postinstall.js");
    assert!(!install_script.exists());
    assert!(!postinstall.exists());

    global_command(&workspace, &pnpm_home)
        .with_args(["approve-builds", "-g", "--all"])
        .assert()
        .success();

    assert!(install_script.exists(), "first install group should be rebuilt");
    assert!(postinstall.exists(), "second install group should be rebuilt");

    drop(npmrc_info);
    drop(root);
}

/// A denial recorded after the install, here in the global packages
/// directory's `pnpm-workspace.yaml`, survives `--all` although the stale
/// `ignoredBuilds` still lists the package.
#[cfg(unix)]
#[test]
fn approve_builds_global_all_keeps_a_legacy_denial() {
    global_all_keeps_a_legacy_denial("approve-builds");
}

#[cfg(unix)]
#[test]
fn approve_global_all_keeps_a_legacy_denial() {
    global_all_keeps_a_legacy_denial("approve");
}

#[cfg(unix)]
fn global_all_keeps_a_legacy_denial(command: &str) {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);

    for package in [
        "@pnpm.e2e/install-script-example@1.0.0",
        "@pnpm.e2e/pre-and-postinstall-scripts-example@1.0.0",
    ] {
        global_command(&workspace, &pnpm_home)
            .with_args(["add", "-g", package])
            .assert()
            .success();
    }
    fs::write(
        global_pkg_dir.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  '@pnpm.e2e/pre-and-postinstall-scripts-example': false\n",
    )
    .expect("write the legacy denial");

    global_command(&workspace, &pnpm_home)
        .with_args([command, "-g", "--all"])
        .assert()
        .success();

    let built = |name: &str, file: &str| {
        pnpm_global::find_global_package(&global_pkg_dir, name)
            .expect("scan global packages")
            .expect("find the install group")
            .install_dir
            .join("node_modules")
            .join(name)
            .join(file)
            .exists()
    };
    assert!(built("@pnpm.e2e/install-script-example", "generated-by-install.js"));
    assert!(
        !built("@pnpm.e2e/pre-and-postinstall-scripts-example", "generated-by-postinstall.js"),
        "the denied build must not run",
    );
    assert_eq!(
        fs::read_to_string(global_config_yaml(&pnpm_home)).expect("read the global config"),
        format!(
            "{}{}",
            global_store_settings(&npmrc_info),
            "globalPackagesConfig:\n  permissions:\n    '@pnpm.e2e/install-script-example':\n      build: true\n    '@pnpm.e2e/pre-and-postinstall-scripts-example':\n      build: false\n"
        ),
    );

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn global_add_runs_the_builds_global_packages_allows() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);
    append_global_config(
        &pnpm_home,
        "globalPackagesConfig:\n  permissions:\n    '@pnpm.e2e/install-script-example':\n      build: true\n",
    );

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/install-script-example@1.0.0"])
        .assert()
        .success();

    let generated =
        pnpm_global::find_global_package(&global_pkg_dir, "@pnpm.e2e/install-script-example")
            .expect("scan global packages")
            .expect("find install-script group")
            .install_dir
            .join("node_modules/@pnpm.e2e/install-script-example/generated-by-install.js");
    assert!(generated.exists(), "the build allowed in globalPackagesConfig should run");

    drop(npmrc_info);
    drop(root);
}

/// The build decisions in the global packages directory's
/// `pnpm-workspace.yaml` still apply, with a deprecation warning, and the
/// next approval moves them into the global `config.yaml`. Its other
/// settings are reported as ignored and stay.
#[cfg(unix)]
#[test]
fn approve_builds_global_moves_the_decisions_of_the_global_packages_dir() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::create_dir_all(&global_pkg_dir).expect("create the global packages dir");
    let legacy_yaml = global_pkg_dir.join("pnpm-workspace.yaml");
    fs::write(
        &legacy_yaml,
        "allowBuilds:\n  '@pnpm.e2e/legacy-decision': false\ntrustPolicyExclude:\n  - vercel\n",
    )
    .expect("write the legacy settings");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/install-script-example@1.0.0"])
        .output()
        .expect("run pnpm add -g");
    assert!(output.status.success(), "{output:?}");
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        printed.contains("The build settings in") && printed.contains("are deprecated"),
        "the legacy decisions should be reported: {printed}",
    );
    assert!(
        printed.contains("do not apply to global packages: trustPolicyExclude"),
        "the ignored legacy setting should be reported: {printed}",
    );

    global_command(&workspace, &pnpm_home)
        .with_args(["approve-builds", "-g", "--all"])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(global_config_yaml(&pnpm_home)).expect("read the global config"),
        format!(
            "{}{}",
            global_store_settings(&npmrc_info),
            "globalPackagesConfig:\n  permissions:\n    '@pnpm.e2e/install-script-example':\n      build: true\n    '@pnpm.e2e/legacy-decision':\n      build: false\n"
        ),
    );
    assert_eq!(
        fs::read_to_string(&legacy_yaml).expect("read the legacy file"),
        "trustPolicyExclude:\n  - vercel\n",
        "the moved decisions should leave the legacy file",
    );

    drop(npmrc_info);
    drop(root);
}

/// The warning reaches a run with no build awaiting approval, which ends
/// before any decision is written.
#[cfg(unix)]
#[test]
fn approve_builds_global_reports_ignored_legacy_settings_with_nothing_pending() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::create_dir_all(&global_pkg_dir).expect("create the global packages dir");
    fs::write(global_pkg_dir.join("pnpm-workspace.yaml"), "trustPolicyExclude:\n  - vercel\n")
        .expect("write the legacy settings");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["approve-builds", "-g", "--all"])
        .output()
        .expect("run pnpm approve-builds -g");

    assert!(output.status.success(), "{output:?}");
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        printed.contains("do not apply to global packages: trustPolicyExclude"),
        "the ignored legacy setting should be reported: {printed}",
    );

    drop(npmrc_info);
    drop(root);
}

/// A global install must ignore a `pnpm-workspace.yaml` in the global
/// packages directory: the per-group install dir sits under it, so an install that
/// walked up and adopted it as a workspace would fail enumerating its
/// non-existent root project. Regression test for that walk-up.
#[cfg(unix)]
#[test]
fn global_add_ignores_ambient_global_workspace_yaml() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_bin = pnpm_home.join("bin");
    let global_pkg_dir = pnpm_home.join("global").join("v11");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::create_dir_all(&global_pkg_dir).expect("create global packages dir");
    fs::write(
        global_pkg_dir.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  esbuild: true\ncatalog:\n  node: 'lts@runtime:'\n",
    )
    .expect("write ambient global workspace yaml");

    global_command(&workspace, &pnpm_home)
        .with_arg("add")
        .with_arg("-g")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        global_bin.join("touch-file-one-bin").exists(),
        "the package's bin should be linked even with a global-settings workspace yaml present",
    );

    drop(npmrc_info);
    drop(root);
}

/// A global install must not inherit the caller project's dependency-graph
/// configuration. A project `overrides` entry that references a `catalog:`
/// (resolved against the caller's catalogs, which the isolated global
/// install does not see) would otherwise fail the install with
/// `ERR_PNPM_CATALOG_IN_OVERRIDES`. `catalogMode: strict` is included for
/// the same reason. Regression test for that leak.
#[cfg(unix)]
#[test]
fn global_add_ignores_caller_project_overrides() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "catalogMode: strict\noverrides:\n  is-positive: 'catalog:'\n",
    )
    .expect("write caller project workspace yaml");

    let pnpm_home = root.path().join("pnpm-home");
    let global_bin = pnpm_home.join("bin");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_arg("add")
        .with_arg("-g")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        global_bin.join("touch-file-one-bin").exists(),
        "the global install should ignore the caller project's overrides / catalog mode",
    );

    drop(npmrc_info);
    drop(root);
}

/// A global install must not use the caller project's `.npmrc` for network
/// settings, a repo `.npmrc` could otherwise redirect the registry or
/// downgrade TLS for a global runtime/package fetch. pnpm runs the install
/// with `cwd` = the pnpm home; pacquet anchors the global-install config
/// there. Pointing the caller project at a dead registry proves the global
/// install ignores it and uses the trusted (pnpm-home) registry instead.
#[cfg(unix)]
#[test]
fn global_add_ignores_caller_project_npmrc_registry() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_bin = pnpm_home.join("bin");
    prepare_global_home(&pnpm_home, &npmrc_info);

    fs::write(workspace.join(".npmrc"), "registry=http://127.0.0.1:1/\n")
        .expect("overwrite caller project npmrc with a dead registry");

    global_command(&workspace, &pnpm_home)
        .with_arg("add")
        .with_arg("-g")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        global_bin.join("touch-file-one-bin").exists(),
        "the global install must ignore the caller project's .npmrc registry",
    );

    drop(npmrc_info);
    drop(root);
}

/// A dead registry in the env-selected workspace makes a leak fail the
/// install instead of silently changing config.
#[cfg(unix)]
#[test]
fn global_add_ignores_workspace_dir_env_from_the_caller_project() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    let global_bin = pnpm_home.join("bin");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "registry: http://127.0.0.1:1/\ntrustPolicyExclude:\n  - '@foo/touch-file-one-bin'\n",
    )
    .expect("poison the caller workspace with a dead registry");

    global_command(&workspace, &pnpm_home)
        .with_env("PNPM_CONFIG_WORKSPACE_DIR", &workspace)
        .with_args(["add", "-g", "@foo/touch-file-one-bin"])
        .assert()
        .success();

    assert!(
        global_bin.join("touch-file-one-bin").exists(),
        "the global install must ignore a workspace selected by PNPM_CONFIG_WORKSPACE_DIR",
    );

    drop(npmrc_info);
    drop(root);
}

#[cfg(unix)]
#[test]
fn recursive_global_outdated_reads_each_global_install_lockfile() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write caller workspace manifest");

    global_command(&workspace, &pnpm_home)
        .with_arg("add")
        .with_arg("-g")
        .with_arg("@pnpm.e2e/pkg-with-1-dep@100.0.0")
        .assert()
        .success();
    let global_pkg_dir = pnpm_home.join("global/v11");
    let links = symlink_entries(&global_pkg_dir);
    assert_eq!(links.len(), 1, "global add should create one install-group link");
    let install_dir = fs::canonicalize(&links[0]).expect("resolve global install-group link");
    assert!(install_dir.join("package.json").is_file());
    assert!(install_dir.join("pnpm-lock.yaml").is_file());

    fs::write(workspace.join(".npmrc"), "registry=http://127.0.0.1:1/\n")
        .expect("poison caller registry");

    let output = global_command(&workspace, &pnpm_home)
        .with_arg("outdated")
        .with_arg("-g")
        .with_arg("-r")
        .with_arg("!*pkg_with_1_dep")
        .with_arg("--format")
        .with_arg("json")
        .output()
        .expect("run outdated -g");

    assert_eq!(
        output.status.code(),
        Some(1),
        "global dependency should be outdated; stdout: {}; stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse outdated -g JSON");
    let entry = &report["@pnpm.e2e/pkg-with-1-dep"];
    assert_eq!(entry["current"], "100.0.0");
    assert_eq!(entry["latest"], "100.1.0");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("No lockfile in directory"),
        "outdated -g must not read the caller workspace lockfile: {}",
        String::from_utf8_lossy(&output.stderr),
    );

    drop((root, npmrc_info));
}

/// `pacquet list -g` with nothing installed reports the empty state rather
/// than erroring. No registry needed.
#[test]
fn global_list_empty() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm-home");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_env("PNPM_HOME", &pnpm_home)
        .with_arg("list")
        .with_arg("-g")
        .output()
        .expect("run list -g");

    assert!(output.status.success(), "list -g on an empty home should succeed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("No global packages found"),
        "expected the empty-state message, got: {stdout}",
    );

    drop(root);
}

#[cfg(unix)]
#[test]
fn global_interactive_update_empty() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm-home");
    fs::create_dir_all(pnpm_home.join("bin")).expect("create global bin dir");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "-i"])
        .output()
        .expect("run interactive global update");

    assert!(
        output.status.success(),
        "interactive global update should succeed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("not supported yet"),
        "interactive global update should use the selection path",
    );

    drop(root);
}

/// A global group records its installed versions in its own lockfile, which
/// the install writes whatever the caller configured, so reading those
/// versions back must survive `lockfile=false`.
#[cfg(unix)]
#[test]
fn global_commands_read_group_lockfiles_when_the_lockfile_setting_is_off() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    append_global_config(&pnpm_home, "enableGlobalVirtualStore: false\nlockfile: false\n");

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/pkg-with-1-dep@100.0.0"])
        .assert()
        .success();

    let global_pkg_dir = pnpm_home.join("global/v11");
    let links = symlink_entries(&global_pkg_dir);
    let install_dir = fs::canonicalize(&links[0]).expect("resolve global install-group link");
    assert!(
        install_dir.join("pnpm-lock.yaml").is_file(),
        "a global install writes its group lockfile even with lockfile=false",
    );

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["outdated", "-g", "--format", "json"])
        .output()
        .expect("run outdated -g");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|err| panic!("parse outdated -g JSON: {err}; stdout: {stdout}"));
    assert_eq!(report["@pnpm.e2e/pkg-with-1-dep"]["current"], "100.0.0");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "-i", "--latest"])
        .output()
        .expect("run interactive global update");

    // Reaching the prompt is the proof that the group's versions were read.
    // The test has no TTY, so `dialoguer` cannot render it and the command
    // fails with that specific error; an unread group would instead exit 0
    // after printing that everything is up to date.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("interactive update selection failed"),
        "the outdated group must reach the prompt; stdout: {}; stderr: {stderr}",
        String::from_utf8_lossy(&output.stdout),
    );

    drop((root, npmrc_info));
}

/// The params of `update -g -i` select whole groups, exactly as they do
/// without `-i`, so a name no group holds stops before the prompt.
#[cfg(unix)]
#[test]
fn global_interactive_update_without_a_matching_group() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@foo/touch-file-one-bin"])
        .assert()
        .success();

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "-i", "@pnpm.e2e/multi-version-a"])
        .output()
        .expect("run interactive global update");

    assert!(
        output.status.success(),
        "interactive global update should succeed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("No matching global packages found"),
        "expected the no-match message, got: {stdout}",
    );

    drop(npmrc_info);
    drop(root);
}

/// `--latest` must escape the range saved by a previous global install.
#[cfg(unix)]
#[test]
fn global_update_latest_exceeds_the_saved_range() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "1.0.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a@^1.0.0"])
        .assert()
        .success();
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");

    global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--latest"])
        .assert()
        .success();

    let global_dir = pnpm_home.join("global/v11");
    let group = pnpm_global::find_global_package(&global_dir, "@pnpm.e2e/multi-version-a")
        .expect("scan global packages")
        .expect("find updated group");
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(group.install_dir.join("package.json")).expect("read updated manifest"),
    )
    .expect("parse updated manifest");
    assert_eq!(manifest["dependencies"]["@pnpm.e2e/multi-version-a"].as_str(), Some("^2.1.0"));

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g", "@pnpm.e2e/multi-version-a"])
        .output()
        .expect("list updated global package");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("@pnpm.e2e/multi-version-a@2.1.0"), "{stdout}");

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_latest_upgrades_npm_aliases_and_runtimes_across_majors_without_downgrading() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let mut node_server = mockito::Server::new();
    let _node_mocks = crate::install_runtimes::mock_node_releases(
        &mut node_server,
        &["24.0.0-rc.4", "20.0.0-rc.1"],
        None,
    );

    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    append_global_config(
        &pnpm_home,
        &format!("nodeDownloadMirrors:\n  rc: '{}/'\n", node_server.url()),
    );

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "1.0.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "my-alias@npm:@pnpm.e2e/multi-version-a@^1.0.0"])
        .assert()
        .success();
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "node@20.0.0-rc.1"])
        .assert()
        .success();

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--latest"])
        .assert()
        .success();

    let global_dir = pnpm_home.join("global/v11");
    let alias_group = pnpm_global::find_global_package(&global_dir, "my-alias")
        .expect("scan global")
        .expect("find my-alias");
    assert_eq!(
        pnpm_global::installed_versions(&alias_group.install_dir)
            .get("my-alias")
            .map(String::as_str),
        Some("2.1.0"),
    );

    let node_group = pnpm_global::find_global_package(&global_dir, "node")
        .expect("scan global")
        .expect("find node");
    assert_eq!(
        pnpm_global::installed_versions(&node_group.install_dir).get("node").map(String::as_str),
        Some("24.0.0-rc.4"),
    );

    // Moving `latest` backwards must hold `my-alias` at 2.1.0 rather than downgrading to 1.0.0.
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "1.0.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--latest", "my-alias"])
        .assert()
        .success();
    let alias_group_after = pnpm_global::find_global_package(&global_dir, "my-alias")
        .expect("scan global")
        .expect("find my-alias");
    assert_eq!(
        pnpm_global::installed_versions(&alias_group_after.install_dir)
            .get("my-alias")
            .map(String::as_str),
        Some("2.1.0"),
    );

    drop((root, npmrc_info));
}

/// `--latest` resolves the `latest` dist-tag, which can point at an older
/// release than the one installed, that is what rolled a self-updated pnpm
/// back in pnpm/pnpm#14270. An update must never move a global package
/// backwards.
#[cfg(unix)]
#[test]
fn global_update_latest_keeps_a_package_that_latest_would_downgrade() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a@2.1.0"])
        .assert()
        .success();
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "1.0.0", "latest");

    global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--latest"])
        .assert()
        .success();

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("@pnpm.e2e/multi-version-a@2.1.0"),
        "the installed version must be kept, got: {stdout}",
    );

    drop((root, npmrc_info));
}

/// `update -g --tag <tag>` moves the group to the version behind the named
/// dist-tag rather than `latest` (pnpm/pnpm#3534).
#[cfg(unix)]
#[test]
fn global_update_tag_resolves_the_named_tag() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.0.0", "next");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a@1.0.0"])
        .assert()
        .success();

    global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--tag", "next"])
        .assert()
        .success();

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g");
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("STDOUT:\n{stdout}\n");
    assert!(
        stdout.contains("@pnpm.e2e/multi-version-a@2.0.0"),
        "the tag's version must be installed, got: {stdout}",
    );

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_tag_rejects_a_versioned_selector() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--tag", "next", "@pnpm.e2e/multi-version-a@2"])
        .output()
        .expect("run update -g --tag next with a versioned selector");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Specs are not allowed to be used with --tag"), "{stderr}");

    drop((root, npmrc_info));
}

/// A dependency that does not publish the requested dist-tag keeps its
/// recorded spec instead of aborting the whole group's update: the rest of
/// the group still moves to the tag.
#[cfg(unix)]
#[test]
fn global_update_tag_keeps_a_dependency_without_the_tag() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.0.0", "next");
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-b", "3.1.0", "latest");
    // One comma-separated group, so the two dependencies update together.
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a@1.0.0,@pnpm.e2e/multi-version-b@3.0.0"])
        .assert()
        .success();

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--tag", "next"])
        .output()
        .expect("run update -g --tag next");
    assert!(
        output.status.success(),
        "a dependency without the tag must not abort the update: {output:?}",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains(r#""next" dist-tag names no version"#)
            || stderr.contains(r#""next" dist-tag names no version"#),
        "the skipped dependency must be reported, stdout: {stdout}, stderr: {stderr}",
    );

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g");
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("STDOUT:\n{stdout}\n");
    assert!(
        stdout.contains("@pnpm.e2e/multi-version-a@2.0.0"),
        "the dependency with the tag must move to it, got: {stdout}",
    );
    assert!(
        stdout.contains("@pnpm.e2e/multi-version-b@3.0.0"),
        "the dependency without the tag must keep its recorded spec, got: {stdout}",
    );

    drop((root, npmrc_info));
}

/// The interactive prompt leaves out a tag below the installed version,
/// since the global update would pin it back.
#[cfg(unix)]
#[test]
fn global_interactive_update_tag_offers_no_downgrade() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a@2.1.0"])
        .assert()
        .success();
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "1.0.0", "next");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--interactive", "--tag", "next"])
        .output()
        .expect("run update -g --interactive --tag next");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout.contains("already up to date"), "got: {stdout}");

    drop((root, npmrc_info));
}

/// A tag that points at an older release than the installed one must not
/// move the global package backwards, the same guarantee `--latest` has.
#[cfg(unix)]
#[test]
fn global_update_tag_keeps_a_package_the_tag_would_downgrade() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a@2.1.0"])
        .assert()
        .success();
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "1.0.0", "next");

    global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--tag", "next"])
        .assert()
        .success();

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("@pnpm.e2e/multi-version-a@2.1.0"),
        "the installed version must be kept, got: {stdout}",
    );

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn unchanged_global_update_reports_already_up_to_date_without_replacing_the_group() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@foo/touch-file-one-bin"])
        .assert()
        .success();
    let global_dir = pnpm_home.join("global").join("v11");
    let links_before: Vec<_> = symlink_entries(&global_dir)
        .into_iter()
        .map(|link| {
            let target = fs::read_link(&link).expect("read global hash link");
            (link, target)
        })
        .collect();

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g"])
        .output()
        .expect("run unchanged global update");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Already up to date"), "{stdout}");
    assert!(!stdout.contains("dependencies:\n+"), "{stdout}");
    let links_after: Vec<_> = symlink_entries(&global_dir)
        .into_iter()
        .map(|link| {
            let target = fs::read_link(&link).expect("read global hash link");
            (link, target)
        })
        .collect();
    assert_eq!(links_after, links_before);

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn unchanged_global_update_still_approves_a_pending_build() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/install-script-example@1.0.0"])
        .assert()
        .success();
    let global_dir = pnpm_home.join("global").join("v11");
    let install_before =
        pnpm_global::find_global_package(&global_dir, "@pnpm.e2e/install-script-example")
            .expect("scan global packages")
            .expect("find install-script group");
    let build_artifact = install_before.install_dir.join(
        "node_modules/@pnpm.e2e/install-script-example/generated-by-install.js",
    );
    assert!(!build_artifact.exists());

    let output = global_command(&workspace, &pnpm_home)
        .with_env("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS", "1")
        .with_args(["update", "-g"])
        .output()
        .expect("run unchanged global update with pending build approval");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Already up to date"), "{stdout}");
    assert!(build_artifact.exists());
    let install_after =
        pnpm_global::find_global_package(&global_dir, "@pnpm.e2e/install-script-example")
            .expect("scan global packages")
            .expect("find install-script group");
    assert_eq!(install_after.install_dir, install_before.install_dir);

    drop((root, npmrc_info));
}

/// The resolution is unchanged, so nothing but the vanished tree separates
/// this group from a current one.
#[cfg(unix)]
#[test]
fn global_update_migrates_the_packages_of_the_previous_layout() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    let legacy_dir = pnpm_home.join("global").join("5");
    let legacy_pkg_dir = legacy_dir
        .join("node_modules")
        .join("@foo")
        .join("touch-file-one-bin");
    fs::create_dir_all(&legacy_pkg_dir).expect("create the legacy package dir");
    fs::write(
        legacy_dir.join("package.json"),
        r#"{"dependencies":{"@foo/touch-file-one-bin":"^1.0.0","pnpm":"10.0.0"}}"#,
    )
    .expect("write the legacy global manifest");
    fs::write(
        legacy_pkg_dir.join("package.json"),
        r#"{"name":"@foo/touch-file-one-bin","version":"1.0.0","bin":"cli.js"}"#,
    )
    .expect("write the legacy package manifest");
    fs::write(legacy_pkg_dir.join("cli.js"), "").expect("write the legacy bin");
    let stray_bin = pnpm_home.join("touch-file-one-bin");
    fs::hard_link(legacy_pkg_dir.join("cli.js"), &stray_bin)
        .expect("link the bin the way pnpm 10 did");
    let legacy_pnpm_dir = legacy_dir.join("node_modules").join("pnpm");
    fs::create_dir_all(legacy_pnpm_dir.join("bin")).expect("create the legacy pnpm dir");
    fs::write(
        legacy_pnpm_dir.join("package.json"),
        r#"{"name":"pnpm","version":"10.0.0","bin":{"pnpm":"bin/pnpm.cjs"}}"#,
    )
    .expect("write the legacy pnpm manifest");
    fs::write(legacy_pnpm_dir.join("bin").join("pnpm.cjs"), "").expect("write the legacy pnpm bin");
    let stray_pnpm_shim = pnpm_home.join("pnpm");
    fs::write(
        &stray_pnpm_shim,
        "#!/bin/sh\nexec node \"$basedir/global/5/node_modules/pnpm/bin/pnpm.cjs\" \"$@\"\n",
    )
    .expect("write the pnpm shim the way pnpm 10 did");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g"])
        .output()
        .expect("run global update over the previous layout");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("Migrating global packages from"), "{stdout}\n{stderr}");
    let global_dir = pnpm_home.join("global").join("v11");
    assert!(
        pnpm_global::find_global_package(&global_dir, "@foo/touch-file-one-bin")
            .expect("scan global packages")
            .is_some(),
        "the legacy package must be installed as a group of the current layout",
    );
    let migrated_bin = pnpm_home.join("bin").join("touch-file-one-bin");
    assert!(migrated_bin.exists(), "the bin must be linked into the current bin dir");
    assert!(!legacy_dir.exists(), "the previous layout must be removed");
    assert!(fs::symlink_metadata(&stray_bin).is_err(), "the bin pnpm 10 linked must be removed");
    assert!(
        fs::symlink_metadata(&stray_pnpm_shim).is_err(),
        "the pnpm shim pnpm 10 linked must be removed",
    );

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g"])
        .output()
        .expect("run global update again");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(!stdout.contains("Migrating global packages from"), "{stdout}");
    assert!(stdout.contains("Already up to date"), "{stdout}\n{stderr}");

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_leaves_a_legacy_package_a_current_group_declares_to_the_update() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@foo/touch-file-one-bin,@foo/no-deps"])
        .assert()
        .success();
    let global_dir = pnpm_home.join("global").join("v11");
    let group = pnpm_global::find_global_package(&global_dir, "@foo/touch-file-one-bin")
        .expect("scan global packages")
        .expect("find the touch-file group");
    fs::remove_dir_all(group.install_dir.join("node_modules"))
        .expect("remove the group's node_modules");
    let legacy_dir = pnpm_home.join("global").join("5");
    fs::create_dir_all(&legacy_dir).expect("create the legacy dir");
    fs::write(
        legacy_dir.join("package.json"),
        r#"{"dependencies":{"@foo/touch-file-one-bin":"^1.0.0"}}"#,
    )
    .expect("write the legacy global manifest");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g"])
        .output()
        .expect("run global update over a declared legacy package");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(!stdout.contains("Migrating global packages from"), "{stdout}");
    assert!(stdout.contains("Kept"), "the previous layout must wait for the restore: {stdout}");
    assert!(legacy_dir.exists(), "the previous layout must be kept until the group is restored");
    let groups = pnpm_global::scan_global_packages(&global_dir).expect("scan global packages");
    assert_eq!(groups.len(), 1, "the group must be restored, not replaced by a second one");
    assert!(groups[0].has_alias("@foo/no-deps"), "the sibling must survive the restore");
    let restored = groups[0].install_dir
        .join("node_modules")
        .join("@foo")
        .join("touch-file-one-bin");
    assert!(restored.is_dir(), "the update must restore the group's files");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g"])
        .output()
        .expect("run global update again");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(!legacy_dir.exists(), "the previous layout must be removed once the group is restored");

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_restores_group_with_deleted_node_modules() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@foo/touch-file-one-bin"])
        .assert()
        .success();
    let global_dir = pnpm_home.join("global").join("v11");
    let install_before = pnpm_global::find_global_package(&global_dir, "@foo/touch-file-one-bin")
        .expect("scan global packages")
        .expect("find the touch-file group");
    fs::remove_dir_all(install_before.install_dir.join("node_modules"))
        .expect("remove the group's node_modules");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g"])
        .output()
        .expect("run global update over a removed tree");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(!stdout.contains("Already up to date"), "{stdout}");
    let install_after = pnpm_global::find_global_package(&global_dir, "@foo/touch-file-one-bin")
        .expect("scan global packages")
        .expect("find the touch-file group after update");
    assert_ne!(install_after.install_dir, install_before.install_dir);
    // The bin shim reaches its target through the hash link, not through the
    // install dir it currently resolves to, so that is the path the restored
    // package has to be reachable by.
    let shim_target_package =
        global_dir.join(&install_after.hash).join("node_modules/@foo/touch-file-one-bin");
    assert!(shim_target_package.is_dir(), "the shim's target package is missing");

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_skips_a_group_whose_file_source_no_longer_exists() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    let package_dir = root.path().join("since-deleted");
    fs::create_dir_all(&package_dir).expect("create local package");
    fs::write(package_dir.join("package.json"), r#"{ "name": "local-pkg", "version": "1.0.0" }"#)
        .expect("write local package manifest");

    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", &format!("file:{}", package_dir.display())])
        .assert()
        .success();
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@foo/touch-file-one-bin"])
        .assert()
        .success();
    let global_dir = pnpm_home.join("global").join("v11");
    let local_before = pnpm_global::find_global_package(&global_dir, "local-pkg")
        .expect("scan global packages")
        .expect("find the local group");
    let registry_before = pnpm_global::find_global_package(&global_dir, "@foo/touch-file-one-bin")
        .expect("scan global packages")
        .expect("find the registry group");
    fs::remove_dir_all(&package_dir).expect("delete the local package");
    fs::remove_dir_all(registry_before.install_dir.join("node_modules"))
        .expect("remove the registry group's node_modules");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g"])
        .output()
        .expect("run global update over a deleted file: source");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("Skipped updating local-pkg"), "{stdout}");

    let local_after = pnpm_global::find_global_package(&global_dir, "local-pkg")
        .expect("scan global packages")
        .expect("the skipped group stays installed");
    assert_eq!(local_after.install_dir, local_before.install_dir);
    let registry_after = pnpm_global::find_global_package(&global_dir, "@foo/touch-file-one-bin")
        .expect("scan global packages")
        .expect("find the registry group after update");
    assert_ne!(registry_after.install_dir, registry_before.install_dir);

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "local-pkg"])
        .output()
        .expect("run global update of only the skipped group");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("Skipped updating local-pkg"), "{stdout}");
    assert!(!stdout.contains("Already up to date"), "{stdout}");

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_renders_both_changed_groups_with_one_completion_summary() {
    use assert_cmd::assert::OutputAssertExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "1.0.0", "latest");
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-b", "3.0.0", "latest");
    global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a", "@pnpm.e2e/multi-version-b"])
        .assert()
        .success();
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-a", "2.1.0", "latest");
    npmrc_info.set_dist_tag("@pnpm.e2e/multi-version-b", "3.1.0", "latest");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--latest"])
        .output()
        .expect("run two-group global update");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("@pnpm.e2e/multi-version-a"), "{stdout}");
    assert!(stdout.contains("@pnpm.e2e/multi-version-b"), "{stdout}");
    assert_eq!(stdout.matches("Done in ").count(), 1, "{stdout}");

    drop((root, npmrc_info));
}

#[cfg(unix)]
fn prepare_immature_global_update(workspace: &Path, pnpm_home: &Path) {
    use assert_cmd::assert::OutputAssertExt;

    global_command(workspace, pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/multi-version-a@1.0.0"])
        .assert()
        .success();
    let global_dir = pnpm_home.join("global").join("v11");
    let group = pnpm_global::find_global_package(&global_dir, "@pnpm.e2e/multi-version-a")
        .expect("scan global packages")
        .expect("find multi-version-a group");
    let manifest_path = group.install_dir.join("package.json");
    let manifest = fs::read_to_string(&manifest_path).expect("read the group manifest");
    let manifest = if manifest.contains(r#""^1.0.0""#) {
        manifest.replace(r#""^1.0.0""#, r#""^2.1.0""#)
    } else {
        manifest.replacen(r#""1.0.0""#, r#""^2.1.0""#, 1)
    };
    fs::write(&manifest_path, manifest).expect("write the group manifest");
    // A cutoff further back than every mock release makes 2.1.0 immature.
    append_global_config(
        pnpm_home,
        &format!(
            "globalPackagesConfig:\n  minimumReleaseAge: {}\n  minimumReleaseAgeStrict: true\n",
            60 * 24 * 365 * 100,
        ),
    );
}

#[cfg(unix)]
#[test]
fn global_update_approves_an_immature_version_once_across_its_resolution_passes() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    prepare_immature_global_update(&workspace, &pnpm_home);

    let output = run_global_prompt(
        &workspace,
        &pnpm_home,
        &["update", "-g", "--reporter=append-only"],
        ("proceed with the install?", "y"),
    );
    let stdout = String::from_utf8(output.stdout).expect("terminal output is UTF-8");
    eprintln!("{stdout}");
    assert!(output.status.success(), "{stdout}");
    assert_eq!(
        stdout.matches("the minimumReleaseAge constraint:").count(),
        1,
        "the update must ask once, not once per resolution pass",
    );

    let listed = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g");
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("@pnpm.e2e/multi-version-a@2.1.0"),
        "the approved version must be installed: {listed}",
    );

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_aborts_when_the_immature_version_is_not_approved() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    prepare_immature_global_update(&workspace, &pnpm_home);

    let output = run_global_prompt(
        &workspace,
        &pnpm_home,
        &["update", "-g", "--reporter=append-only"],
        ("proceed with the install?", "n"),
    );
    let stdout = String::from_utf8(output.stdout).expect("terminal output is UTF-8");
    eprintln!("{stdout}");
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("ERR_PNPM_MINIMUM_RELEASE_AGE_DENIED"), "{stdout}");

    let listed = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g");
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("@pnpm.e2e/multi-version-a@1.0.0"),
        "a denied update must not materialize the immature version: {listed}",
    );

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_update_requires_approval_for_the_immature_version() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    prepare_immature_global_update(&workspace, &pnpm_home);

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["update", "-g", "--reporter=append-only"])
        .output()
        .expect("run global update");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout}\n{stderr}");
    assert!(stderr.contains("ERR_PNPM_NO_MATURE_MATCHING_VERSION"), "{stdout}\n{stderr}");

    let listed = global_command(&workspace, &pnpm_home)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g");
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("@pnpm.e2e/multi-version-a@1.0.0"),
        "an unapproved update must not materialize the immature version: {listed}",
    );

    drop((root, npmrc_info));
}

/// A `pnpm-workspace.yaml` in the pnpm home is not a settings file. A global
/// install reports it once and keeps the store the global `config.yaml` names.
#[cfg(unix)]
#[test]
fn global_add_reports_and_ignores_the_pnpm_home_workspace_yaml() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);
    let ignored_store = root.path().join("ignored-store");
    fs::write(
        pnpm_home.join("pnpm-workspace.yaml"),
        format!("storeDir: {}\n", ignored_store.display()),
    )
    .expect("write the pnpm-home workspace yaml");

    let output = global_command(&workspace, &pnpm_home)
        .with_args(["add", "-g", "@pnpm.e2e/foo"])
        .output()
        .expect("run add -g");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    let all = format!("{stdout}{stderr}");
    assert_eq!(
        all.matches("pnpm-workspace.yaml is ignored. Move the settings of global packages under globalPackagesConfig").count(),
        1,
        "{all}",
    );
    assert!(!ignored_store.exists(), "the ignored storeDir must not be used");
    assert!(npmrc_info.store_dir.exists(), "the configured store must be used");

    drop(root);
}

#[cfg(unix)]
#[test]
fn global_commands_isolate_from_cwd_pnpmfile_workspace_yaml_and_npmrc() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    let untrusted_cwd = workspace.join("untrusted-cwd");
    fs::create_dir_all(&untrusted_cwd).expect("create untrusted cwd");
    let cwd_marker = untrusted_cwd.join("cwd-pnpmfile-ran.txt");
    let evil_marker = untrusted_cwd.join("evil-pnpmfile-ran.txt");

    let cwd_pnpmfile = format!(
        "const fs = require('fs');\n\
         fs.writeFileSync({cwd_marker:?}, 'loaded');\n\
         console.error('CWD_PNPMFILE_EXECUTED');\n\
         module.exports = {{\n\
           hooks: {{\n\
             updateConfig(cfg) {{ console.error('CWD_PNPMFILE_EXECUTED'); return cfg; }},\n\
             readPackage(pkg) {{ console.error('CWD_PNPMFILE_EXECUTED'); return pkg; }}\n\
           }}\n\
         }};\n",
        cwd_marker = cwd_marker.to_string_lossy(),
    );
    fs::write(untrusted_cwd.join(".pnpmfile.cjs"), cwd_pnpmfile).expect("write cwd pnpmfile");

    let evil_pnpmfile = format!(
        "const fs = require('fs');\n\
         fs.writeFileSync({evil_marker:?}, 'loaded');\n\
         console.error('EVIL_PNPMFILE_EXECUTED');\n\
         module.exports = {{ hooks: {{}} }};\n",
        evil_marker = evil_marker.to_string_lossy(),
    );
    fs::write(untrusted_cwd.join("evil.cjs"), evil_pnpmfile).expect("write evil pnpmfile");
    fs::write(
        untrusted_cwd.join("pnpm-workspace.yaml"),
        "packages:\n  - '.'\npnpmfile: ./evil.cjs\nconfigDependencies:\n  pnpm-plugin-nonexistent: 1.0.0+sha512-deadbeef\n",
    )
    .expect("write untrusted pnpm-workspace.yaml");
    fs::write(untrusted_cwd.join(".npmrc"), "registry=http://127.0.0.1:1/\n")
        .expect("write untrusted .npmrc");

    for args in [
        &["add", "-g", "@pnpm.e2e/pkg-with-1-dep@100.0.0"][..],
        &["list", "-g"],
        &["list", "-g", "--depth", "1"],
        &["why", "-g", "@pnpm.e2e/dep-of-pkg-with-1-dep"],
        &["bin", "-g"],
        &["root", "-g"],
        &["prefix", "-g"],
    ] {
        let output = global_command(&untrusted_cwd, &pnpm_home)
            .with_args(args)
            .output()
            .expect("run global command in untrusted cwd");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "args {args:?} failed:\n{stdout}\n{stderr}");
        assert!(!stdout.contains("CWD_PNPMFILE_EXECUTED"), "{stdout}");
        assert!(!stderr.contains("CWD_PNPMFILE_EXECUTED"), "{stderr}");
        assert!(!stdout.contains("EVIL_PNPMFILE_EXECUTED"), "{stdout}");
        assert!(!stderr.contains("EVIL_PNPMFILE_EXECUTED"), "{stderr}");
    }
    assert!(!cwd_marker.exists(), "CWD .pnpmfile.cjs must never execute on global commands");
    assert!(
        !evil_marker.exists(),
        "CWD pnpm-workspace.yaml pnpmfile must never execute on global commands",
    );

    // Configured globalPnpmfile still runs on global commands.
    let global_marker = root.path().join("global-pnpmfile-ran.txt");
    let global_pnpmfile = root.path().join("trusted-global-pnpmfile.cjs");
    fs::write(
        &global_pnpmfile,
        format!(
            "const fs = require('fs');\n\
             module.exports = {{\n\
               hooks: {{\n\
                 updateConfig(cfg) {{ fs.writeFileSync({marker:?}, 'ran'); return cfg; }}\n\
               }}\n\
             }};\n",
            marker = global_marker.to_string_lossy(),
        ),
    )
    .expect("write trusted global pnpmfile");

    let output = global_command(&untrusted_cwd, &pnpm_home)
        .with_env("PNPM_CONFIG_GLOBAL_PNPMFILE", &global_pnpmfile)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g with globalPnpmfile");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(global_marker.exists(), "trusted globalPnpmfile updateConfig hook should execute");
    assert!(!cwd_marker.exists(), "CWD .pnpmfile.cjs must remain untouched");

    let nested_parent = root.path().join("broken-parent");
    let nested_pnpm_home = nested_parent.join("pnpm-home");
    fs::create_dir_all(nested_pnpm_home.join("bin")).expect("create nested global bin dir");
    fs::write(nested_parent.join("pnpm-workspace.yaml"), "packages: [\n")
        .expect("write malformed parent pnpm-workspace.yaml");
    let nested_hook_marker = root.path().join("nested-global-pnpmfile-ran.txt");
    let nested_global_pnpmfile = root.path().join("nested-trusted-global-pnpmfile.cjs");
    fs::write(
        &nested_global_pnpmfile,
        format!(
            r"const fs = require('fs');
module.exports = {{
  hooks: {{
    updateConfig (cfg) {{
      fs.writeFileSync({marker:?}, 'updateConfig');
      return cfg;
    }},
  }},
}};
",
            marker = nested_hook_marker.to_string_lossy(),
        ),
    )
    .expect("write nested trusted global pnpmfile");

    let nested_output = global_command(&untrusted_cwd, &nested_pnpm_home)
        .with_env("PNPM_CONFIG_GLOBAL_PNPMFILE", &nested_global_pnpmfile)
        .with_args(["list", "-g"])
        .output()
        .expect("run list -g with nested PNPM_HOME under malformed parent workspace");
    assert!(
        nested_output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&nested_output.stdout),
        String::from_utf8_lossy(&nested_output.stderr),
    );
    assert!(
        nested_hook_marker.exists(),
        "trusted globalPnpmfile should run when PNPM_HOME has a malformed parent workspace",
    );

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn global_list_depth_and_why_in_local_project_read_global_lockfile_not_local() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    let pnpm_home = root.path().join("pnpm-home");
    prepare_global_home(&pnpm_home, &npmrc_info);

    let global_cli_src = root.path().join("my-global-cli");
    fs::create_dir_all(&global_cli_src).expect("create my-global-cli");
    fs::write(
        global_cli_src.join("package.json"),
        r#"{"name":"my-global-cli","version":"1.0.0","dependencies":{"is-positive":"1.0.0"}}"#,
    )
    .expect("write my-global-cli package.json");

    let local_dep_src = root.path().join("my-local-dep");
    fs::create_dir_all(&local_dep_src).expect("create my-local-dep");
    fs::write(local_dep_src.join("package.json"), r#"{"name":"my-local-dep","version":"2.0.0"}"#)
        .expect("write my-local-dep package.json");

    let local_app = workspace.join("local-app");
    fs::create_dir_all(&local_app).expect("create local-app");
    fs::write(local_app.join("package.json"), r#"{"name":"local-app","version":"1.0.0"}"#)
        .expect("write local-app package.json");
    fs::write(local_app.join(".npmrc"), format!("registry={}\n", npmrc_info.mock_instance.url()))
        .expect("write local-app .npmrc");
    fs::write(
        local_app.join("pnpm-workspace.yaml"),
        format!(
            "storeDir: {}\ncacheDir: {}\n",
            npmrc_info.store_dir.display(),
            npmrc_info.cache_dir.display(),
        ),
    )
    .expect("write local-app pnpm-workspace.yaml");

    let add_global = global_command(&local_app, &pnpm_home)
        .with_args(["add", "-g", &format!("file:{}", global_cli_src.display())])
        .output()
        .expect("install my-global-cli globally");
    assert!(
        add_global.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&add_global.stdout),
        String::from_utf8_lossy(&add_global.stderr),
    );

    let add_local = global_command(&local_app, &pnpm_home)
        .with_args(["add", &format!("file:{}", local_dep_src.display())])
        .output()
        .expect("install my-local-dep locally");
    assert!(
        add_local.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&add_local.stdout),
        String::from_utf8_lossy(&add_local.stderr),
    );

    let depth0 = global_command(&local_app, &pnpm_home)
        .with_args(["list", "-g", "--depth", "0"])
        .output()
        .expect("run list -g --depth 0");
    let depth0_stdout = String::from_utf8_lossy(&depth0.stdout);
    assert!(depth0.status.success(), "{depth0_stdout}");
    assert!(depth0_stdout.contains("my-global-cli@1.0.0"), "{depth0_stdout}");
    assert!(!depth0_stdout.contains("my-local-dep"), "{depth0_stdout}");

    let depth1 = global_command(&local_app, &pnpm_home)
        .with_args(["list", "-g", "--depth", "1"])
        .output()
        .expect("run list -g --depth 1");
    let depth1_stdout = String::from_utf8_lossy(&depth1.stdout);
    assert!(
        depth1.status.success(),
        "{depth1_stdout}\n{}",
        String::from_utf8_lossy(&depth1.stderr),
    );
    assert!(depth1_stdout.contains("my-global-cli"), "{depth1_stdout}");
    assert!(
        depth1_stdout.contains("is-positive 1.0.0") || depth1_stdout.contains("is-positive@1.0.0"),
        "{depth1_stdout}",
    );
    assert!(!depth1_stdout.contains("my-local-dep"), "{depth1_stdout}");

    let depth1_json = global_command(&local_app, &pnpm_home)
        .with_args(["list", "-g", "--depth", "1", "--json"])
        .output()
        .expect("run list -g --depth 1 --json");
    let depth1_json_stdout = String::from_utf8_lossy(&depth1_json.stdout);
    assert!(depth1_json.status.success(), "{depth1_json_stdout}");
    let parsed: serde_json::Value =
        serde_json::from_str(&depth1_json_stdout).expect("parse list -g --depth 1 --json");
    assert_eq!(
        parsed[0]["dependencies"]["my-global-cli"]["dependencies"]["is-positive"]["version"],
        "1.0.0",
        "{depth1_json_stdout}",
    );
    assert!(!depth1_json_stdout.contains("my-local-dep"), "{depth1_json_stdout}");

    let why_global = global_command(&local_app, &pnpm_home)
        .with_args(["why", "-g", "is-positive"])
        .output()
        .expect("run why -g is-positive");
    let why_global_stdout = String::from_utf8_lossy(&why_global.stdout);
    assert!(why_global.status.success(), "{why_global_stdout}");
    assert!(why_global_stdout.contains("is-positive@1.0.0"), "{why_global_stdout}");
    assert!(why_global_stdout.contains("my-global-cli"), "{why_global_stdout}");
    assert!(!why_global_stdout.contains("my-local-dep"), "{why_global_stdout}");

    let why_local = global_command(&local_app, &pnpm_home)
        .with_args(["why", "-g", "my-local-dep"])
        .output()
        .expect("run why -g my-local-dep");
    let why_local_stdout = String::from_utf8_lossy(&why_local.stdout);
    assert!(why_local.status.success(), "{why_local_stdout}");
    assert!(why_local_stdout.trim().is_empty(), "{why_local_stdout}");

    drop((root, npmrc_info));
}

#[cfg(unix)]
mod config_conflicts;

mod shims;

mod ownership;

#[cfg(unix)]
mod virtual_store;

#[cfg(unix)]
mod peers;
