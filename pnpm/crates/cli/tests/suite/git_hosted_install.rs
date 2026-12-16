//! Installing a dependency hosted in a git repository.
//!
//! Ports the install half of
//! `TypeScript repo: installing/deps-installer/test/install/fromRepo.ts`
//! plus the git-hosted `prepare` case from `lifecycleScripts.ts:311`.
//!
//! Upstream points these at real repositories on github.com. Here each
//! test builds its own repo on disk and installs it over `git+file://`
//! ([`GitRepoFixture`]), so the git install path runs end to end without
//! reaching the network, the same technique upstream's own
//! `createGitPreparePackage` uses. What that trades away is the *host*
//! identity: a `github:`/`gitlab:`/`bitbucket:` spec resolves to the
//! host's archive URL (a `gitHosted: true` tarball resolution), while a
//! `file:` repo has no archive endpoint and resolves to `type: git`.
//! The host-archive shape is pinned at the resolver level in
//! `pnpm-resolving-git-resolver`.

use crate::_utils;

use std::{
    fmt::Write as _,
    fs,
    path::Path,
    process::Command,
};

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
};
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    diagnostics::assert_diagnostic_contains,
    git_repo::GitRepoFixture,
};
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};

use _utils::{
    append_workspace_yaml_key,
    assert_failure,
    assert_success,
    importer_specifier,
    importer_version,
    ndjson_records,
    read_lockfile,
    read_manifest,
    write_manifest_value,
};

/// The `hi` package upstream installs under the `say-hi` alias. Two bin
/// names under one script make bin linking observable, and the package
/// name differs from every alias the tests give it.
fn say_hi_repo(root: &Path) -> (GitRepoFixture, String) {
    let repo = GitRepoFixture::init(root, "hi");
    repo.write_file(
        "package.json",
        r#"{"name":"hi","version":"1.0.0","main":"index.js","bin":{"hi":"index.js","szia":"index.js"}}"#,
    );
    repo.write_file("index.js", "#!/usr/bin/env node\nmodule.exports = 'Hi'\n");
    let commit = repo.commit("init");
    (repo, commit)
}

/// A single-package repo named after `name`, at `version`.
fn simple_repo(root: &Path, name: &str, version: &str) -> (GitRepoFixture, String) {
    let repo = GitRepoFixture::init(root, name);
    repo.write_file(
        "package.json",
        &format!(r#"{{"name":"{name}","version":"{version}","main":"index.js"}}"#),
    );
    repo.write_file("index.js", "module.exports = true\n");
    let commit = repo.commit("init");
    (repo, commit)
}

/// A fresh `pnpm` invocation in `workspace`.
///
/// [`CommandTempCwd`] hands out one prepared `Command`; follow-up runs
/// against the same project build their own. The registry, store, and
/// cache all come from the config files the harness already wrote into
/// the workspace, so nothing else has to be re-threaded.
fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

/// Write `project/package.json` with `dependencies` set to `deps`.
fn write_dependencies(project: &Path, deps: &[(&str, &str)]) {
    let dependencies: serde_json::Map<String, Value> = deps
        .iter()
        .map(|(name, spec)| ((*name).to_string(), json!(spec)))
        .collect();
    write_manifest_value(
        project,
        &json!({ "name": "project", "version": "1.0.0", "dependencies": dependencies }),
    );
}

fn add_submodule(repository: &Path, url: &str, path: &str) {
    Command::new("git")
        .with_current_dir(repository)
        .with_args(["-c", "protocol.file.allow=always", "submodule", "add", "--", url, path])
        .assert()
        .success();
}

/// The lone `packages:` entry whose key names `name`, as a
/// `(package_key, metadata)` pair.
fn sole_package<'a>(
    lockfile: &'a Lockfile,
    name: &str,
) -> (String, &'a pnpm_lockfile::PackageMetadata) {
    let prefix = format!("{name}@");
    let mut matches = lockfile.packages
        .as_ref()
        .expect("lockfile has packages")
        .iter()
        .filter(|(key, _)| key.to_string().starts_with(&prefix))
        .map(|(key, metadata)| (key.to_string(), metadata));
    let found = matches
        .next()
        .unwrap_or_else(|| panic!("no packages entry for {name}"));
    assert!(matches.next().is_none(), "expected exactly one packages entry for {name}");
    found
}

/// The `type: git` resolution of the lone `packages:` entry for `name`.
fn git_resolution<'a>(lockfile: &'a Lockfile, name: &str) -> &'a pnpm_lockfile::GitResolution {
    match &sole_package(lockfile, name).1.resolution {
        LockfileResolution::Git(git) => git,
        other => panic!("expected a git resolution for {name}, got {other:?}"),
    }
}

/// TS: `from a git repo` (`fromRepo.ts:174`).
///
/// Upstream reaches github over `git+ssh://` and skips itself on CI;
/// the `file:` repo here resolves through the same non-host branch
/// (`LockfileResolution::Git`) without needing an SSH agent.
#[test]
fn install_from_a_git_repo() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let (repo, commit) = simple_repo(root.path(), "is-negative", "1.0.0");
    write_dependencies(&workspace, &[("is-negative", &repo.git_url_at(&commit))]);

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert!(workspace.join("node_modules/is-negative/package.json").exists());
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let resolution = git_resolution(&lockfile, "is-negative");
    assert_eq!(resolution.commit, commit);
    assert_eq!(resolution.repo, repo.file_url());
    assert_eq!(resolution.path, None);
    // A non-host git dep with no alias records the bare `git+...#<commit>`
    // ref in the importer, not `is-negative@git+...`, byte-for-byte what
    // pnpm 11 writes.
    assert_eq!(importer_version(&lockfile, ".", "is-negative"), repo.git_url_at(&commit));

    drop((root, npmrc_info));
}

/// A SHA-256 repository's commits are 64 hexadecimal characters. A
/// dependency on one installs by tag, which resolves to such a commit,
/// and by the full commit itself.
#[test]
fn install_from_a_sha256_git_repo() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init_sha256(root.path(), "is-negative");
    repo.write_file("package.json", r#"{"name":"is-negative","version":"1.0.0"}"#);
    let commit = repo.commit("init");
    repo.tag("v1.0.0");
    assert_eq!(commit.len(), 64, "the fixture's commit is a SHA-256 hash");

    write_dependencies(&workspace, &[("is-negative", &repo.git_url_at("v1.0.0"))]);
    pacquet
        .with_args(["install"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/is-negative/package.json").exists());
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(git_resolution(&lockfile, "is-negative").commit, commit);

    write_dependencies(&workspace, &[("is-negative", &repo.git_url_at(&commit))]);
    pnpm_at(&workspace)
        .with_args(["install"])
        .assert()
        .success();
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(git_resolution(&lockfile, "is-negative").commit, commit);
    assert_eq!(importer_specifier(&lockfile, ".", "is-negative"), repo.git_url_at(&commit));

    drop((root, npmrc_info));
}

/// The name keys the lockfile entry of a git-hosted package, so a
/// repository whose manifest has none cannot be installed.
#[test]
fn install_from_a_git_repo_whose_manifest_has_no_name_fails() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "nameless");
    repo.write_file("package.json", r#"{"version":"1.0.0"}"#);
    let commit = repo.commit("init");
    let specifier = repo.git_url_at(&commit);
    write_dependencies(&workspace, &[("nameless", &specifier)]);

    let output = pacquet
        .with_args(["install"])
        .output()
        .expect("run pnpm install");

    assert_failure(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_diagnostic_contains(&stderr, "ERR_PNPM_MISSING_PACKAGE_NAME");
    assert_diagnostic_contains(
        &stderr,
        &format!("Can't install {specifier}: Missing package name"),
    );
    assert!(!workspace.join("pnpm-lock.yaml").exists(), "no lockfile may be written");

    drop((root, npmrc_info));
}

#[test]
fn install_from_a_git_repo_with_submodules() {
    let CommandTempCwd {
        mut pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let module = GitRepoFixture::init(root.path(), "native");
    module.write_file("answer.js", "module.exports = 42\n");
    let _module_commit = module.commit("init");
    let (repository, _initial_commit) = simple_repo(root.path(), "with-submodule", "1.0.0");
    add_submodule(&root.path().join("with-submodule-src"), &module.file_url(), "native");
    let commit = repository.commit("add submodule");
    write_dependencies(&workspace, &[("with-submodule", &repository.git_url_at(&commit))]);

    pacquet = pacquet
        .with_env("GIT_CONFIG_COUNT", "1")
        .with_env("GIT_CONFIG_KEY_0", "protocol.file.allow")
        .with_env("GIT_CONFIG_VALUE_0", "always");
    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(workspace.join("node_modules/with-submodule/native/answer.js"))
            .unwrap()
            .trim(),
        "module.exports = 42",
    );

    drop((root, npmrc_info));
}

#[test]
fn install_from_a_git_repo_with_nested_submodules() {
    let CommandTempCwd {
        mut pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let inner = GitRepoFixture::init(root.path(), "inner");
    inner.write_file("inner.js", "module.exports = 'inner'\n");
    let _inner_commit = inner.commit("init inner");

    let middle = GitRepoFixture::init(root.path(), "middle");
    middle.write_file("middle.js", "module.exports = 'middle'\n");
    let _middle_init = middle.commit("init middle");
    add_submodule(&root.path().join("middle-src"), &inner.file_url(), "inner");
    let _middle_commit = middle.commit("add inner submodule");

    let (repository, _initial_commit) = simple_repo(root.path(), "with-nested-submodule", "1.0.0");
    add_submodule(&root.path().join("with-nested-submodule-src"), &middle.file_url(), "middle");
    let commit = repository.commit("add middle submodule");
    write_dependencies(&workspace, &[("with-nested-submodule", &repository.git_url_at(&commit))]);

    pacquet = pacquet
        .with_env("GIT_CONFIG_COUNT", "1")
        .with_env("GIT_CONFIG_KEY_0", "protocol.file.allow")
        .with_env("GIT_CONFIG_VALUE_0", "always");
    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(workspace.join(
            "node_modules/with-nested-submodule/middle/inner/inner.js"
        ))
        .unwrap()
        .trim(),
        "module.exports = 'inner'",
    );

    drop((root, npmrc_info));
}

#[test]
fn lockfile_only_from_a_git_repo_with_submodules_does_not_fetch_submodules() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let (_module, module_commit) = simple_repo(root.path(), "submodule-target", "1.0.0");
    let (repository, _initial_commit) = simple_repo(root.path(), "with-broken-submodule", "1.0.0");
    let work = root.path().join("with-broken-submodule-src");
    repository.write_file(
        ".gitmodules",
        "[submodule \"native\"]\npath = native\nurl = file:///nonexistent/submodule.git\n",
    );
    Command::new("git")
        .with_current_dir(&work)
        .with_args(["update-index", "--add", "--cacheinfo", "160000", &module_commit, "native"])
        .assert()
        .success();
    let commit = repository.commit("add broken submodule");
    write_dependencies(&workspace, &[("with-broken-submodule", &repository.git_url_at(&commit))]);

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let resolution = git_resolution(&lockfile, "with-broken-submodule");
    assert_eq!(resolution.commit, commit);

    drop((root, npmrc_info));
}

/// No pnpm version computes an integrity for a git checkout, yet
/// lockfiles in the wild record one. Installing must not choke on it, and
/// must not write it back; nothing verifies a git checkout against a
/// hash. See <https://github.com/pnpm/pnpm/issues/13042>.
#[test]
fn install_from_a_git_repo_whose_lockfile_records_an_integrity() {
    const INTEGRITY: &str = "sha512-gf6ZldcfCDyNXPRiW3lQjEP1Z9rrUM/4Cn7BZbv3SdTA82zxWRP8OmLwvGR974uuENhGCFgFdN11z3n1Ofpprg==";

    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let (repo, commit) = simple_repo(root.path(), "is-negative", "1.0.0");
    write_dependencies(&workspace, &[("is-negative", &repo.git_url_at(&commit))]);

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let written = fs::read_to_string(&lockfile_path).expect("read lockfile");
    let with_integrity = written.replace(", repo: ", &format!(", integrity: {INTEGRITY}, repo: "));
    assert_ne!(with_integrity, written, "the git resolution must have a `repo` key to edit");
    fs::write(&lockfile_path, &with_integrity).expect("write lockfile");

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/is-negative/package.json").exists());
    let lockfile = read_lockfile(&lockfile_path);
    assert_eq!(git_resolution(&lockfile, "is-negative").integrity, None, "read back as a hash");

    // Adding a dependency is what next rewrites the lockfile; the hash
    // leaves with that write rather than provoking one of its own.
    let (other, other_commit) = simple_repo(root.path(), "is-positive", "1.0.0");
    write_dependencies(
        &workspace,
        &[
            ("is-negative", &repo.git_url_at(&commit)),
            ("is-positive", &other.git_url_at(&other_commit)),
        ],
    );
    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let rewritten = fs::read_to_string(&lockfile_path).expect("read rewritten lockfile");
    assert!(!rewritten.contains(INTEGRITY), "the rewritten lockfile still advertises the hash");
    let lockfile = read_lockfile(&lockfile_path);
    assert_eq!(git_resolution(&lockfile, "is-negative").commit, commit);

    drop((root, npmrc_info));
}

/// TS: `from a github repo with different name via named installation`
/// (`fromRepo.ts:61`).
///
/// The alias is the point: the manifest and the importer entry key on
/// `say-hi`, while the package resolves to `hi`, so the importer's
/// version keeps the `hi@` prefix, the `pnpm:root` event reports both
/// names, and both of the package's bins are linked under their own
/// names rather than the alias.
#[test]
fn install_from_a_git_repo_with_a_different_name_via_named_installation() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let (repo, commit) = say_hi_repo(root.path());
    let spec = repo.git_url_at(&commit);

    let output = pacquet
        .with_args(["add", &format!("say-hi@{spec}"), "--reporter=ndjson"])
        .output()
        .expect("run pnpm add");
    assert_success(&output);

    assert_eq!(
        read_manifest(&workspace)["dependencies"],
        json!({ "say-hi": spec }),
        "the git specifier is saved verbatim under the alias",
    );

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(importer_specifier(&lockfile, ".", "say-hi"), spec);
    assert_eq!(importer_version(&lockfile, ".", "say-hi"), format!("hi@{spec}"));

    let added = ndjson_records(&output)
        .into_iter()
        .filter_map(|record| {
            (record.get("name").and_then(Value::as_str) == Some("pnpm:root"))
                .then(|| record.get("added").cloned())
                .flatten()
        })
        .find(|added| added.get("name").and_then(Value::as_str) == Some("say-hi"))
        .expect("a pnpm:root `added` record for say-hi");
    assert_eq!(added["realName"], "hi");
    assert_eq!(added["version"], "1.0.0");
    assert_eq!(added["dependencyType"], "prod");

    for bin in ["hi", "szia"] {
        assert!(
            workspace
                .join("node_modules/.bin")
                .join(bin)
                .exists(),
            "{bin} should be linked into node_modules/.bin",
        );
    }

    drop((root, npmrc_info));
}

/// TS: `from a github repo with different name` (`fromRepo.ts:105`).
///
/// Same shape as the named-installation case, reached through a
/// manifest that already declares the alias rather than through `add`,
/// upstream keeps both because the two entered the installer by
/// different routes.
#[test]
fn install_from_a_git_repo_with_a_different_name() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let (repo, commit) = say_hi_repo(root.path());
    let spec = repo.git_url_at(&commit);
    write_dependencies(&workspace, &[("say-hi", &spec)]);

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(importer_specifier(&lockfile, ".", "say-hi"), spec);
    assert_eq!(importer_version(&lockfile, ".", "say-hi"), format!("hi@{spec}"));
    assert_eq!(sole_package(&lockfile, "hi").1.version.as_deref(), Some("1.0.0"));

    let linked = workspace.join("node_modules/say-hi/package.json");
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&linked).expect("read the linked manifest"))
            .expect("parse the linked manifest");
    assert_eq!(manifest["name"], "hi", "the alias directory holds the real package");

    drop((root, npmrc_info));
}

/// TS: `re-adding a git repo with a different tag` (`fromRepo.ts:276`).
///
/// Each tag is a distinct commit, so re-adding must re-resolve to the
/// second one and leave exactly one `packages:` entry behind, a stale
/// entry for the first tag would mean the old commit is still installed.
#[test]
fn re_adding_a_git_repo_with_a_different_tag() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "is-negative");
    repo.write_file("package.json", r#"{"name":"is-negative","version":"1.0.0"}"#);
    let first_commit = repo.commit("1.0.0");
    repo.tag("1.0.0");
    repo.write_file("package.json", r#"{"name":"is-negative","version":"1.0.1"}"#);
    let second_commit = repo.commit("1.0.1");
    repo.tag("1.0.1");
    assert_ne!(first_commit, second_commit);

    let installed_version = |workspace: &Path| -> String {
        let manifest: Value = serde_json::from_str(
            &std::fs::read_to_string(workspace.join("node_modules/is-negative/package.json"))
                .expect("read the installed manifest"),
        )
        .expect("parse the installed manifest");
        manifest["version"]
            .as_str()
            .expect("version is a string")
            .to_string()
    };

    write_dependencies(&workspace, &[("is-negative", &repo.git_url_at("1.0.0"))]);
    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert_eq!(installed_version(&workspace), "1.0.0");
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(git_resolution(&lockfile, "is-negative").commit, first_commit);

    write_dependencies(&workspace, &[("is-negative", &repo.git_url_at("1.0.1"))]);
    pnpm_at(&workspace)
        .with_args(["install"])
        .assert()
        .success();

    assert_eq!(installed_version(&workspace), "1.0.1");
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(git_resolution(&lockfile, "is-negative").commit, second_commit);
    assert_eq!(
        importer_specifier(&lockfile, ".", "is-negative"),
        repo.git_url_at("1.0.1"),
        "the tag the user wrote is preserved, not the commit it resolved to",
    );

    drop((root, npmrc_info));
}

/// TS: `from subdirectories of a git repo` (`fromRepo.ts:366`).
///
/// Two packages out of one repo: each `#path:` selects its own
/// subdirectory, and the two must not collide even though they share a
/// repo and a commit.
#[test]
fn install_from_subdirectories_of_a_git_repo() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "test-git-subfolder-fetch");
    repo.write_file("package.json", r#"{"name":"monorepo-root","version":"0.0.0"}"#);
    for name in ["simple-react-app", "simple-express-server"] {
        repo.write_file(
            &format!("packages/{name}/package.json"),
            &format!(r#"{{"name":"@my-namespace/{name}","version":"1.0.0","main":"index.js"}}"#),
        );
        repo.write_file(&format!("packages/{name}/index.js"), "module.exports = true\n");
    }
    let commit = repo.commit("init");

    let react_spec = format!("{}&path:/packages/simple-react-app", repo.git_url_at(&commit));
    let express_spec = format!("{}&path:/packages/simple-express-server", repo.git_url_at(&commit));
    write_dependencies(
        &workspace,
        &[
            ("@my-namespace/simple-react-app", &react_spec),
            ("@my-namespace/simple-express-server", &express_spec),
        ],
    );

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    for name in ["simple-react-app", "simple-express-server"] {
        let package = format!("@my-namespace/{name}");
        assert!(
            workspace
                .join("node_modules")
                .join(&package)
                .join("package.json")
                .exists(),
            "{package} should be installed",
        );
        let resolution = git_resolution(&lockfile, &package);
        assert_eq!(resolution.commit, commit);
        assert_eq!(resolution.path.as_deref(), Some(format!("/packages/{name}").as_str()));
    }

    drop((root, npmrc_info));
}

/// TS: `no hash character for github subdirectory install`
/// (`fromRepo.ts:389`).
///
/// `#path:/&<ref>` puts the ref *after* the `path:` parameter with no
/// second `#`, so the whole fragment has to be split on `&` rather than
/// read as "everything after the hash is the committish".
#[test]
fn no_hash_character_for_subdirectory_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "only-allow");
    repo.write_file("package.json", r#"{"name":"only-allow","version":"1.2.1","main":"index.js"}"#);
    repo.write_file("index.js", "module.exports = true\n");
    let commit = repo.commit("init");
    repo.tag("v1.2.1");

    write_dependencies(
        &workspace,
        &[("only-allow", &format!("git+{}#path:/&v1.2.1", repo.file_url()))],
    );

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let resolution = git_resolution(&lockfile, "only-allow");
    assert_eq!(resolution.commit, commit, "`v1.2.1` after the `&` is the committish");
    assert_eq!(resolution.path.as_deref(), Some("/"), "`path:/` is the repo root");

    drop((root, npmrc_info));
}

// TS: `from a github repo` / `from a github repo through URL`
// (`fromRepo.ts:31`, `fromRepo.ts:48`). The forge spelling only changes
// normalization; a local git URL exercises the alias-less add path without
// depending on a public service.
#[test]
fn add_from_a_git_url_without_an_alias() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let (repo, commit) = simple_repo(root.path(), "is-negative", "1.0.0");
    let spec = repo.git_url_at(&commit);

    pacquet
        .with_args(["add", &spec])
        .assert()
        .success();

    assert_eq!(read_manifest(&workspace)["dependencies"], json!({ "is-negative": spec }));
    let manifest_path = workspace.join("node_modules/is-negative/package.json");
    eprintln!("MANIFEST: {}\n", manifest_path.display());
    assert!(manifest_path.exists());

    drop((root, npmrc_info));
}

#[test]
fn aliasless_git_add_rejects_an_invalid_manifest_name_without_mutating_the_project() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "invalid-package-name");
    repo.write_file("package.json", r#"{"name":"../invalid","version":"1.0.0","main":"index.js"}"#);
    repo.write_file("index.js", "module.exports = true\n");
    let commit = repo.commit("init");
    let spec = repo.git_url_at(&commit);
    write_manifest_value(&workspace, &json!({ "name": "project", "version": "1.0.0" }));
    let manifest_before =
        fs::read_to_string(workspace.join("package.json")).expect("read manifest");

    let output = pacquet
        .with_args(["add", &spec])
        .output()
        .expect("run pnpm add");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_INVALID_PACKAGE_NAME"), "stderr:\n{stderr}");
    assert_eq!(
        fs::read_to_string(workspace.join("package.json")).expect("reread manifest"),
        manifest_before,
    );

    drop((root, npmrc_info));
}

// TS: `should not update when adding unrelated dependency`
// (`fromRepo.ts:323`).
#[test]
fn adding_an_unrelated_dependency_reuses_the_locked_git_commit() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "moving-git-dep");
    repo.write_file(
        "package.json",
        r#"{"name":"moving-git-dep","version":"1.0.0","main":"index.js"}"#,
    );
    repo.write_file("index.js", "module.exports = 1\n");
    let first_commit = repo.commit("first");
    let spec = repo.git_url_at("main");
    write_dependencies(&workspace, &[("moving-git-dep", &spec)]);
    pacquet
        .with_args(["install"])
        .assert()
        .success();

    repo.write_file("index.js", "module.exports = 2\n");
    let second_commit = repo.commit("second");
    assert_ne!(first_commit, second_commit);
    pnpm_at(&workspace)
        .with_args(["add", "@pnpm.e2e/abc"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(git_resolution(&lockfile, "moving-git-dep").commit, first_commit);

    drop((root, npmrc_info));
}

// TS: `a subdependency is from a github repo with different name`
// (`fromRepo.ts:150`) and `don't fail when peer dependency is fetched from
// GitHub` (`peerDependencies.ts:30`).
#[test]
fn registry_dependency_can_alias_a_git_dependency_that_provides_a_peer() {
    let fixture = CommandTempCwd::init();
    let (repo, commit) = say_hi_repo(fixture.root.path());
    let served = repo.serve_http();
    let spec = served.git_url_at(&commit);
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = fixture.add_mocked_registry_with_substitutions(&[(
        "github:zkochan/hi#4cdebec76b7b9d1f6e219e06c42d92a6b8ea60cd",
        &spec,
    )]);
    append_workspace_yaml_key(&workspace, "blockExoticSubdeps", false);

    pacquet
        .with_args(["add", "@pnpm.e2e/has-aliased-git-dependency"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let parent: pnpm_lockfile::PkgNameVerPeer =
        "@pnpm.e2e/has-aliased-git-dependency@1.0.0".parse().expect("parse parent key");
    let snapshot = &lockfile.snapshots.as_ref().expect("lockfile has snapshots")[&parent];
    assert_eq!(
        snapshot.dependencies
            .as_ref()
            .expect("parent has dependencies")
            .get(&"say-hi".parse().expect("parse dependency name"))
            .expect("say-hi dependency")
            .to_string(),
        format!("hi@{spec}"),
    );
    for bin in ["hi", "szia"] {
        let bin_path = workspace
            .join("node_modules/@pnpm.e2e/has-aliased-git-dependency/node_modules/.bin")
            .join(bin);
        eprintln!("BIN: {}\n", bin_path.display());
        assert!(bin_path.exists(), "{bin} should be linked for the registry package");
    }

    drop((served, root, npmrc_info));
}

/// A git specifier names a repository, not a package, so the name the
/// peer is matched on lives only in the repo's own manifest, read
/// during resolution, early enough for the hoist that
/// `resolvePeersFromWorkspaceRoot` runs
/// (<https://github.com/pnpm/pnpm/issues/13351>).
#[test]
fn an_aliased_git_root_dependency_provides_another_importers_peer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "scoped-peer");
    repo.write_file("package.json", r#"{"name":"@scoped/peer","version":"1.0.0"}"#);
    let commit = repo.commit("init");
    let spec = repo.git_url_at(&commit);
    write_manifest_value(
        &workspace,
        &json!({
            "name": "root",
            "version": "1.0.0",
            "private": true,
            "dependencies": { "vendored-peer": spec },
        }),
    );
    let app = workspace.join("app");
    fs::create_dir(&app).expect("create the app project");
    write_manifest_value(
        &app,
        &json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "@having/scoped-peer": "1.0.0" },
        }),
    );
    append_workspace_yaml_key(&workspace, "packages", "[app]");

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = read_lockfile(&lockfile_path);
    let git_key = format!("@scoped/peer@{spec}");
    assert_eq!(importer_version(&lockfile, ".", "vendored-peer"), git_key);
    assert_eq!(
        importer_version(&lockfile, "app", "@having/scoped-peer"),
        format!("1.0.0({git_key})"),
    );
    assert_eq!(
        sole_package(&lockfile, "@scoped/peer").0,
        git_key,
        "the peer must be the root's git dep, not a second copy off the registry",
    );

    // Every install after the first re-resolves with the prior lockfile
    // in hand, which is the shape a real workspace spends its life in.
    let first_install = fs::read(&lockfile_path).expect("read the lockfile");
    pnpm_at(&workspace)
        .with_args(["install", "--no-prefer-frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(
        fs::read(&lockfile_path).expect("reread the lockfile"),
        first_install,
        "re-resolving against the recorded lockfile must not move the peer",
    );

    drop((root, npmrc_info));
}

// TS: `updating package that has a github-hosted dependency`
// (`lockfile.ts:600`).
#[test]
fn updating_a_registry_package_that_has_a_git_dependency() {
    let fixture = CommandTempCwd::init();
    let (repo, commit) = simple_repo(fixture.root.path(), "is-positive", "1.0.0");
    let served = repo.serve_http();
    let spec = served.git_url_at(&commit);
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = fixture.add_mocked_registry_with_substitutions(&[("kevva/is-positive", &spec)]);
    append_workspace_yaml_key(&workspace, "blockExoticSubdeps", false);

    pacquet
        .with_args(["add", "@pnpm.e2e/has-github-dep@1"])
        .assert()
        .success();
    pnpm_at(&workspace)
        .with_args(["add", "@pnpm.e2e/has-github-dep@latest"])
        .assert()
        .success();

    assert_eq!(read_manifest(&workspace)["dependencies"]["@pnpm.e2e/has-github-dep"], "^2.0.0");

    drop((served, root, npmrc_info));
}

/// The store index is shared with the TypeScript CLI, which keys a git
/// dependency's row by the bare `git+…#<commit>` resolution id. Keying
/// it by the lockfile's `<name>@git+…` form instead leaves a store
/// warmed by one stack cold for the other
/// ([#13365](https://github.com/pnpm/pnpm/issues/13365)).
#[test]
fn a_git_dependency_is_indexed_under_the_bare_resolution_id() {
    let fixture = CommandTempCwd::init();
    let (repo, commit) = say_hi_repo(fixture.root.path());
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = fixture.add_mocked_registry();
    write_dependencies(&workspace, &[("hi", &repo.git_url_at(&commit))]);

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir.clone());
    let keys = pnpm_store_dir::StoreIndex::open_readonly_in(&store_dir)
        .expect("open the store index")
        .keys()
        .expect("read the store index keys");
    let pkg_id = repo.git_url_at(&commit);
    assert!(
        keys.iter()
            .any(|key| key == &format!("{pkg_id}\tbuilt")),
        "no store-index row keyed by the bare resolution id {pkg_id:?}: {keys:?}",
    );
    assert!(
        !keys
            .iter()
            .any(|key| key.starts_with("hi@")),
        "the lockfile-shaped `<name>@<id>` key must not reach the store index: {keys:?}",
    );

    drop((root, npmrc_info));
}

/// Append an `allowBuilds` block to the `pnpm-workspace.yaml` the
/// harness wrote, opting the listed `<name>@<specifier>` keys into
/// running lifecycle scripts.
fn allow_builds(workspace: &Path, keys: &[&str]) {
    let path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = std::fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
    assert!(
        !yaml.contains("allowBuilds:"),
        "pnpm-workspace.yaml already has an `allowBuilds:` key, update this helper",
    );
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str("allowBuilds:\n");
    for key in keys {
        // The keys are URLs, so they carry `:` and must be quoted to
        // stay a single YAML scalar.
        writeln!(yaml, "  {key:?}: true").expect("format allowBuilds entry");
    }
    std::fs::write(&path, yaml).expect("write pnpm-workspace.yaml");
}

/// A git dependency is packed by pnpm rather than by its publisher, so
/// its `files` field is what decides the installed file set.
#[test]
fn files_field_of_a_git_dependency_does_not_match_at_depth() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "packs-its-own-src");
    repo.write_file(
        "package.json",
        r#"{"name":"packs-its-own-src","version":"1.0.0","main":"src/index.js","files":["src"]}"#,
    );
    repo.write_file("src/index.js", "module.exports = true\n");
    repo.write_file("example/src/App.js", "module.exports = 'example'\n");
    let commit = repo.commit("init");
    write_dependencies(&workspace, &[("packs-its-own-src", &repo.git_url_at(&commit))]);

    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();

    let installed = workspace.join("node_modules/packs-its-own-src");
    assert!(installed.join("src/index.js").is_file(), "the published src ships");
    assert!(!installed.join("example").exists(), "the repository's example app is not published");

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn subdirectory_packages_share_one_source_through_resolution_and_install() {
    assert_subdirectory_source_reuse("isolated");
}

#[cfg(unix)]
#[test]
fn hoisted_subdirectory_packages_share_one_source_through_resolution_and_install() {
    assert_subdirectory_source_reuse("hoisted");
}

#[cfg(unix)]
fn assert_subdirectory_source_reuse(node_linker: &str) {
    use pnpm_testing_utils_registry::git_repo::GitCommandLog;
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "shared-source");
    repo.write_file("package.json", r#"{"name":"source-root","version":"1.0.0"}"#);
    repo.write_file("marker", "original");
    repo.write_file("prepare.cjs", r"
const fs = require('node:fs');
const path = require('node:path');
const cp = require('node:child_process');
const root = path.resolve('../..');
if (fs.readFileSync(path.join(root, 'marker'), 'utf8') !== 'original') throw Error('source contaminated');
const config = fs.readFileSync(path.join(root, '.git/config'), 'utf8');
if (config.includes('contaminated')) throw Error('git metadata contaminated');
const commit = cp.execFileSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
fs.writeFileSync('result.json', JSON.stringify({ name: JSON.parse(fs.readFileSync('package.json', 'utf8')).name, commit }));
fs.writeFileSync(path.join(root, 'marker'), 'contaminated');
fs.appendFileSync(path.join(root, '.git/config'), '\n# contaminated\n');
");
    for name in ["sdk", "contract"] {
        repo.write_file(
            &format!("packages/{name}/package.json"),
            &json!({
                "name": name, "version": "1.0.0", "scripts": {"prepare": "node ../../prepare.cjs"}
            })
            .to_string(),
        );
        repo.write_file(&format!("packages/{name}/index.js"), name);
    }
    let commit = repo.commit("initial");
    let sdk = format!("{}&path:/packages/sdk", repo.git_url_at(&commit));
    let contract = format!("{}&path:/packages/contract", repo.git_url_at(&commit));
    write_dependencies(&workspace, &[("sdk", &sdk), ("contract", &contract)]);
    allow_builds(&workspace, &[&format!("sdk@{sdk}"), &format!("contract@{contract}")]);
    append_workspace_yaml_key(&workspace, "nodeLinker", node_linker);
    let log = GitCommandLog::new(root.path());
    let wrapper_path = prepend_to_path(log.bin.parent().unwrap());
    let mut total_acquisitions = 0;
    for pass in &INSTALL_PASSES {
        pass.clear_previous_install(&workspace, &npmrc_info.store_dir);
        let mut command =
            pnpm_at(&workspace).with_env("PATH", &wrapper_path).with_args(pass.args());
        command.assert().success();
        total_acquisitions += pass.expected_acquisitions;
        let acquisitions = log.acquisitions();
        assert_eq!(acquisitions.len(), total_acquisitions, "{node_linker}: {}", pass.name);
        let survivors: Vec<_> = acquisitions
            .iter()
            .filter(|source| source.exists())
            .collect();
        assert!(survivors.is_empty(), "{} left checkouts at {survivors:?}", pass.name);
        assert_packages_prepared_from_their_own_checkout(&workspace, &commit);
    }
}

#[cfg(unix)]
#[test]
fn aliasless_subdirectory_adds_share_one_source_while_resolving() {
    use pnpm_testing_utils_registry::git_repo::GitCommandLog;
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "shared-source");
    for name in ["sdk", "contract"] {
        repo.write_file(
            &format!("packages/{name}/package.json"),
            &json!({"name": name, "version": "1.0.0"}).to_string(),
        );
    }
    let commit = repo.commit("initial");
    let specs = ["sdk", "contract"].map(|name| {
        format!("{}&path:/packages/{name}", repo.git_url_at(&commit))
    });
    let log = GitCommandLog::new(root.path());
    let mut command = pnpm_at(&workspace)
        .with_env("PATH", prepend_to_path(log.bin.parent().unwrap()))
        .with_arg("add")
        .with_args(&specs);
    command.assert().success();

    // One checkout serves both selectors' name discovery; the install
    // that follows resolves them again from its own cache.
    assert_eq!(log.acquisitions().len(), 2);
    let dependencies = read_manifest(&workspace)["dependencies"].clone();
    for name in ["sdk", "contract"] {
        assert!(dependencies.get(name).is_some(), "{name} missing from {dependencies}");
        assert_eq!(read_manifest(&workspace.join("node_modules").join(name))["name"], name);
    }

    drop((root, npmrc_info));
}

/// One `pnpm install` of the shared-source workspace. A reinstall starts
/// from an empty `node_modules` with `--frozen-lockfile`; a cold one also
/// empties the store, so the source has to be acquired again.
#[cfg(unix)]
struct InstallPass {
    name: &'static str,
    reinstall: bool,
    cold_store: bool,
    expected_acquisitions: usize,
}

#[cfg(unix)]
const INSTALL_PASSES: [InstallPass; 3] = [
    InstallPass { name: "fresh", reinstall: false, cold_store: false, expected_acquisitions: 1 },
    InstallPass {
        name: "frozen-cold",
        reinstall: true,
        cold_store: true,
        expected_acquisitions: 1,
    },
    InstallPass { name: "warm", reinstall: true, cold_store: false, expected_acquisitions: 0 },
];

#[cfg(unix)]
impl InstallPass {
    fn clear_previous_install(&self, workspace: &Path, store_dir: &Path) {
        if self.reinstall {
            fs::remove_dir_all(workspace.join("node_modules")).unwrap();
        }
        if self.cold_store {
            fs::remove_dir_all(store_dir).unwrap();
        }
    }

    fn args(&self) -> &'static [&'static str] {
        if self.reinstall { &["install", "--frozen-lockfile"] } else { &["install"] }
    }
}

#[cfg(unix)]
fn prepend_to_path(dir: &Path) -> std::ffi::OsString {
    let original = std::env::var_os("PATH").unwrap();
    let entries = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&original));
    std::env::join_paths(entries).unwrap()
}

#[cfg(unix)]
fn assert_packages_prepared_from_their_own_checkout(workspace: &Path, commit: &str) {
    for name in ["sdk", "contract"] {
        let package = workspace.join("node_modules").join(name);
        assert_eq!(read_manifest(&package)["name"], name);
        assert_eq!(fs::read_to_string(package.join("index.js")).unwrap(), name);
        let result: Value =
            serde_json::from_str(&fs::read_to_string(package.join("result.json")).unwrap())
                .unwrap();
        assert_eq!(result, json!({"name": name, "commit": commit}));
    }
}

/// <https://github.com/pnpm/pnpm/issues/16899>
#[cfg(unix)]
#[test]
fn a_tag_shared_by_many_workspace_projects_is_looked_up_once() {
    use pnpm_testing_utils_registry::git_repo::GitCommandLog;
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let (repo, commit) = simple_repo(root.path(), "tagged", "1.0.0");
    repo.tag("v1.0.0");
    let projects = ["a", "b", "c"];
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&workspace_yaml).unwrap();
    fs::write(
        &workspace_yaml,
        format!(
            "{yaml}packages:\n  - projects/*\nlinkWorkspacePackages: true\ncatalog:\n  tagged: '{}'\n",
            repo.git_url_at("v1.0.0"),
        ),
    )
    .unwrap();
    write_manifest_value(&workspace, &json!({ "name": "root", "private": true }));
    for project in projects {
        let dir = workspace.join("projects").join(project);
        fs::create_dir_all(&dir).unwrap();
        write_manifest_value(
            &dir,
            &json!({ "name": project, "version": "1.0.0", "dependencies": { "tagged": "catalog:" } }),
        );
    }
    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    // A pnpmfile the lockfile has not recorded makes the next install
    // resolve every project again.
    fs::write(workspace.join(".pnpmfile.cjs"), "module.exports = { hooks: {} }\n").unwrap();
    let log = GitCommandLog::new(root.path());

    pnpm_at(&workspace)
        .with_env("PATH", prepend_to_path(log.bin.parent().unwrap()))
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(log.ls_remote_calls().len(), 1, "{:?}", log.ls_remote_calls());
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(git_resolution(&lockfile, "tagged").commit, commit);
    for project in projects {
        let installed = workspace
            .join("projects")
            .join(project)
            .join("node_modules/tagged");
        assert_eq!(read_manifest(&installed)["name"], "tagged");
    }

    drop((root, npmrc_info));
}

/// <https://github.com/pnpm/pnpm/issues/18104>
#[cfg(unix)]
#[test]
fn lockfile_update_reuses_the_locked_commit_of_a_git_dependency_with_peers() {
    use pnpm_testing_utils_registry::git_repo::GitCommandLog;
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "with-peer");
    repo.write_file(
        "package.json",
        r#"{"name":"with-peer","version":"1.0.0","dependencies":{"@pnpm.e2e/foo":"1.0.0"},"peerDependencies":{"@pnpm.e2e/peer-a":"^1.0.0"}}"#,
    );
    let commit = repo.commit("init");
    repo.tag("v1.0.0");
    let spec = repo.git_url_at("v1.0.0");
    write_dependencies(
        &workspace,
        &[("with-peer", &spec), ("@pnpm.e2e/peer-a", "1.0.0"), ("@pnpm.e2e/bar", "100.0.0")],
    );
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let before = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    write_dependencies(
        &workspace,
        &[("with-peer", &spec), ("@pnpm.e2e/peer-a", "1.0.0"), ("@pnpm.e2e/bar", "100.1.0")],
    );
    let log = GitCommandLog::new(root.path());

    pnpm_at(&workspace)
        .with_args([
            "install",
            "--lockfile-only",
            "--ignore-scripts",
            "--ignore-pnpmfile",
            "--no-frozen-lockfile",
        ])
        .with_env("PATH", prepend_to_path(log.bin.parent().unwrap()))
        .assert()
        .success();

    assert_eq!(log.ls_remote_calls(), Vec::<String>::new());
    assert_eq!(log.acquisitions(), Vec::<std::path::PathBuf>::new());
    let after = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(git_resolution(&after, "with-peer").commit, commit);
    assert_eq!(importer_version(&after, ".", "@pnpm.e2e/bar"), "100.1.0");
    let with_peer_snapshots = |lockfile: &Lockfile| {
        lockfile.snapshots
            .as_ref()
            .expect("lockfile has snapshots")
            .iter()
            .filter(|(key, _)| key.to_string().starts_with("with-peer@"))
            .map(|(key, snapshot)| (key.to_string(), snapshot.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(with_peer_snapshots(&after), with_peer_snapshots(&before));
    assert_eq!(sole_package(&after, "with-peer"), sole_package(&before, "with-peer"));

    drop((root, npmrc_info));
}

/// <https://github.com/pnpm/pnpm/issues/18757>
#[test]
fn update_of_another_dependency_keeps_the_optional_peer_of_a_git_dependency() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let repo = GitRepoFixture::init(root.path(), "with-optional-peer");
    repo.write_file(
        "package.json",
        &json!({
            "name": "with-optional-peer",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/peer-a": "^1.0.0" },
            "peerDependenciesMeta": { "@pnpm.e2e/peer-a": { "optional": true } },
        })
        .to_string(),
    );
    let _commit = repo.commit("init");
    write_dependencies(
        &workspace,
        &[
            ("with-optional-peer", &repo.git_url_at("main")),
            ("@pnpm.e2e/peer-a", "1.0.0"),
            ("@pnpm.e2e/bar", "^100.0.0"),
        ],
    );
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let before = read_lockfile(&workspace.join("pnpm-lock.yaml"));

    pnpm_at(&workspace)
        .with_args(["update", "@pnpm.e2e/bar", "--lockfile-only"])
        .assert()
        .success();

    let after = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let git_entries = |lockfile: &Lockfile| {
        let snapshots = lockfile.snapshots
            .as_ref()
            .expect("lockfile has snapshots")
            .iter()
            .filter(|(key, _)| key.to_string().starts_with("with-optional-peer@"))
            .map(|(key, snapshot)| (key.to_string(), snapshot.clone()))
            .collect::<Vec<_>>();
        let importer = importer_version(lockfile, ".", "with-optional-peer");
        let (package_key, package) = sole_package(lockfile, "with-optional-peer");
        (importer, snapshots, package_key, package.clone())
    };
    let locked = git_entries(&before);
    assert!(locked.0.ends_with("(@pnpm.e2e/peer-a@1.0.0)"), "{locked:?}");
    assert_eq!(git_entries(&after), locked);

    drop((root, npmrc_info));
}

#[cfg(unix)]
#[test]
fn lockfile_update_keeps_the_aliased_git_child_of_a_git_dependency_with_peers() {
    use pnpm_testing_utils_registry::git_repo::GitCommandLog;
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let (hi_repo, _) = say_hi_repo(root.path());
    let repo = GitRepoFixture::init(root.path(), "with-peer");
    repo.write_file(
        "package.json",
        &json!({
            "name": "with-peer",
            "version": "1.0.0",
            "dependencies": { "say-hi": hi_repo.git_url_at("main") },
            "peerDependencies": { "@pnpm.e2e/peer-a": "^1.0.0" },
        })
        .to_string(),
    );
    let _commit = repo.commit("init");
    let spec = repo.git_url_at("main");
    append_workspace_yaml_key(&workspace, "blockExoticSubdeps", false);
    write_dependencies(
        &workspace,
        &[("with-peer", &spec), ("@pnpm.e2e/peer-a", "1.0.0"), ("@pnpm.e2e/bar", "100.0.0")],
    );
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let before = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    write_dependencies(
        &workspace,
        &[("with-peer", &spec), ("@pnpm.e2e/peer-a", "1.0.0"), ("@pnpm.e2e/bar", "100.1.0")],
    );
    let log = GitCommandLog::new(root.path());

    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only", "--no-frozen-lockfile", "--ignore-scripts"])
        .with_arg("--store-dir")
        .with_arg(root.path().join("empty-store"))
        .with_arg("--cache-dir")
        .with_arg(root.path().join("empty-cache"))
        .with_env("PATH", prepend_to_path(log.bin.parent().unwrap()))
        .assert()
        .success();

    assert_eq!(log.ls_remote_calls(), Vec::<String>::new());
    assert_eq!(log.acquisitions(), Vec::<std::path::PathBuf>::new());
    let after = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let git_snapshots = |lockfile: &Lockfile| {
        lockfile.snapshots
            .as_ref()
            .expect("lockfile has snapshots")
            .iter()
            .filter(|(key, _)| !key.to_string().starts_with("@pnpm.e2e/"))
            .map(|(key, snapshot)| (key.to_string(), snapshot.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let locked = git_snapshots(&before);
    assert_eq!(locked.len(), 2, "{locked:?}");
    assert_eq!(git_snapshots(&after), locked);

    let config_path = workspace.join("pnpm-workspace.yaml");
    let config = fs::read_to_string(&config_path).unwrap();
    fs::write(
        &config_path,
        config.replace("blockExoticSubdeps: false", "blockExoticSubdeps: true"),
    )
    .unwrap();
    write_dependencies(
        &workspace,
        &[("with-peer", &spec), ("@pnpm.e2e/peer-a", "1.0.0"), ("@pnpm.e2e/bar", "100.0.0")],
    );
    let blocked = pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only", "--no-frozen-lockfile", "--ignore-scripts"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&blocked.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_EXOTIC_SUBDEP"), "stderr:\n{stderr}");

    drop((root, npmrc_info));
}

mod builds;
