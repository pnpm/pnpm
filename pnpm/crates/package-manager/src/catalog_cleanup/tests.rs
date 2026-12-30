use super::{
    WriteWorkspaceCatalogsError,
    installed_prune_versions,
    lockfile_versions::record_resolved_package_versions,
    mature_exclusions::MatureExclusions,
    post_install_prune,
    prune_against_project_lockfiles,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    EnvLockfile,
    Lockfile,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_workspace_manifest_writer::ResolvedPackageVersions;
use std::path::Path;
use tempfile::tempdir;

fn resolved_package_versions(lockfile: &Lockfile) -> ResolvedPackageVersions {
    let mut resolved = ResolvedPackageVersions::new();
    record_resolved_package_versions(
        lockfile.snapshots.iter().flat_map(|snapshots| snapshots.keys()),
        &mut resolved,
    );
    resolved
}

/// A package resolved only from a non-semver source registers its name
/// with an empty version set, so the cleanup pass keeps its bare-name
/// `minimumReleaseAgeExclude` entry while still pruning versioned ones.
#[test]
fn registers_non_semver_packages_by_name_only() {
    let lockfile = Lockfile::parse(
        "lockfileVersion: '9.0'\n\
         snapshots:\n  \
         foo@https://codeload.github.com/owner/repo/tarball/deadbeef: {}\n  \
         bar@1.0.0: {}\n",
        Path::new("pnpm-lock.yaml"),
    )
    .expect("lockfile parses")
    .expect("lockfile is non-empty");

    let resolved = resolved_package_versions(&lockfile);

    assert_eq!(resolved.get("foo").map(std::collections::BTreeSet::len), Some(0));
    assert_eq!(
        resolved
            .get("bar")
            .map(|versions| versions.contains("1.0.0")),
        Some(true),
    );
}

/// A registry-qualified snapshot key (`<name>@<registryName>:<version>`)
/// registers the version after the prefix, so a versioned
/// `minimumReleaseAgeExclude` entry for it survives the cleanup pass.
#[test]
fn registers_the_version_of_a_registry_qualified_key() {
    let lockfile = Lockfile::parse(
        "lockfileVersion: '9.0'\nsnapshots:\n  foo@myregistry:1.0.0: {}\n",
        Path::new("pnpm-lock.yaml"),
    )
    .expect("lockfile parses")
    .expect("lockfile is non-empty");

    let resolved = resolved_package_versions(&lockfile);

    assert_eq!(
        resolved
            .get("foo")
            .map(|versions| versions.contains("1.0.0")),
        Some(true),
    );
}

#[test]
fn registers_a_crate_tool_under_its_crate_name_and_its_bare_name() {
    let lockfile = Lockfile::parse(
        "lockfileVersion: '9.0'\nsnapshots:\n  demo@crate:1.0.0: {}\n",
        Path::new("pnpm-lock.yaml"),
    )
    .expect("lockfile parses")
    .expect("lockfile is non-empty");

    let resolved = resolved_package_versions(&lockfile);

    assert_eq!(
        resolved
            .get("crate:demo")
            .map(|versions| versions.contains("1.0.0")),
        Some(true),
    );
    // The bare name keeps an undecided `demo@crate:1.0.0` allowBuilds entry.
    // It carries no version, so it confirms no npm release of `demo`.
    assert!(resolved["demo"].is_empty());
}

/// With `sharedWorkspaceLockfile: false` the install anchors the wanted
/// lockfile at the active project, so it records that project's
/// dependencies only, while `minimumReleaseAgeExclude` in
/// `pnpm-workspace.yaml` governs every project. `foo@1.0.0` may well be a
/// sibling project's dependency, so the pass must not prune it off one
/// project's lockfile.
#[tokio::test]
async fn skips_the_pass_when_the_workspace_lockfile_is_not_shared() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    let project_dir = workspace_dir.join("project");
    std::fs::create_dir_all(&project_dir).expect("create project dir");
    let workspace_yaml = workspace_dir.join("pnpm-workspace.yaml");
    std::fs::write(&workspace_yaml, "minimumReleaseAgeExclude:\n  - foo@1.0.0\n")
        .expect("write pnpm-workspace.yaml");
    std::fs::write(
        project_dir.join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\nsnapshots:\n  bar@2.0.0: {}\n",
    )
    .expect("write project pnpm-lock.yaml");
    let manifest = PackageManifest::from_value(
        project_dir.join("package.json"),
        serde_json::json!({ "name": "project", "version": "1.0.0" }),
    );
    let mut config = Config::new();
    config.minimum_release_age_exclude_prune = true;
    config.shared_workspace_lockfile = false;

    post_install_prune::<pnpm_reporter::SilentReporter>(
        &config,
        Some(workspace_dir),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    assert_eq!(
        std::fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml"),
        "minimumReleaseAgeExclude:\n  - foo@1.0.0\n",
    );
}

/// The shared lockfile covers every project, so an entry no snapshot
/// records is pruned; here down to an empty manifest, which is deleted.
#[tokio::test]
async fn prunes_against_the_shared_workspace_lockfile() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(
        workspace_dir.join("pnpm-workspace.yaml"),
        "minimumReleaseAgeExclude:\n  - foo@1.0.0\n",
    )
    .expect("write pnpm-workspace.yaml");
    std::fs::write(
        workspace_dir.join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\nsnapshots:\n  bar@2.0.0: {}\n",
    )
    .expect("write pnpm-lock.yaml");
    let manifest = PackageManifest::from_value(
        workspace_dir.join("package.json"),
        serde_json::json!({ "name": "project", "version": "1.0.0" }),
    );
    let mut config = Config::new();
    config.minimum_release_age_exclude_prune = true;

    post_install_prune::<pnpm_reporter::SilentReporter>(
        &config,
        Some(workspace_dir),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    assert!(
        !workspace_dir.join("pnpm-workspace.yaml").exists(),
        "the pruned-to-empty manifest must be deleted",
    );
}

/// Under per-project lockfiles each entry is checked against the union of
/// every project's lockfile, the workspace root's included, so only the
/// entry no lockfile records is pruned.
#[tokio::test]
async fn prunes_against_the_union_of_the_project_lockfiles() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(
        workspace_dir.join("pnpm-workspace.yaml"),
        "packages:\n  - pkgs/*\n\
         minimumReleaseAgeExclude:\n  - foo@1.0.0\n  - bar@2.0.0\n  - baz@3.0.0\n  - qux@4.0.0\n",
    )
    .expect("write pnpm-workspace.yaml");
    std::fs::write(workspace_dir.join("package.json"), r#"{"name":"root"}"#)
        .expect("write root package.json");
    std::fs::write(
        workspace_dir.join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\nsnapshots:\n  baz@3.0.0: {}\n",
    )
    .expect("write root pnpm-lock.yaml");
    for (name, snapshot) in [("a", "foo@1.0.0"), ("b", "bar@2.0.0")] {
        let project_dir = workspace_dir.join("pkgs").join(name);
        std::fs::create_dir_all(&project_dir).expect("create project dir");
        std::fs::write(project_dir.join("package.json"), format!(r#"{{"name":"{name}"}}"#))
            .expect("write project package.json");
        std::fs::write(
            project_dir.join("pnpm-lock.yaml"),
            format!("lockfileVersion: '9.0'\nsnapshots:\n  {snapshot}: {{}}\n"),
        )
        .expect("write project pnpm-lock.yaml");
    }
    let mut config = Config::new();
    config.minimum_release_age_exclude_prune = true;
    config.shared_workspace_lockfile = false;

    prune_against_project_lockfiles::<pnpm_reporter::SilentReporter>(
        &config,
        workspace_dir,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    assert_eq!(
        std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
            .expect("read pnpm-workspace.yaml"),
        "packages:\n  - pkgs/*\n\
         minimumReleaseAgeExclude:\n  - foo@1.0.0\n  - bar@2.0.0\n  - baz@3.0.0\n",
    );
}

/// A project with no lockfile has recorded nothing, so no entry can be
/// proven unresolved and the pass leaves the list alone.
#[tokio::test]
async fn skips_the_pass_when_a_project_has_no_lockfile() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    let workspace_yaml = "packages:\n  - pkgs/*\nminimumReleaseAgeExclude:\n  - foo@1.0.0\n";
    std::fs::write(workspace_dir.join("pnpm-workspace.yaml"), workspace_yaml)
        .expect("write pnpm-workspace.yaml");
    for name in ["a", "b"] {
        let project_dir = workspace_dir.join("pkgs").join(name);
        std::fs::create_dir_all(&project_dir).expect("create project dir");
        std::fs::write(project_dir.join("package.json"), format!(r#"{{"name":"{name}"}}"#))
            .expect("write project package.json");
    }
    std::fs::write(
        workspace_dir.join("pkgs/a/pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\nsnapshots:\n  bar@2.0.0: {}\n",
    )
    .expect("write project pnpm-lock.yaml");
    let mut config = Config::new();
    config.minimum_release_age_exclude_prune = true;
    config.shared_workspace_lockfile = false;

    prune_against_project_lockfiles::<pnpm_reporter::SilentReporter>(
        &config,
        workspace_dir,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    assert_eq!(
        std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
            .expect("read pnpm-workspace.yaml"),
        workspace_yaml,
    );
}

#[tokio::test]
async fn preserves_config_dependency_excludes_in_all_lockfile_layouts() {
    for layout in ["shared", "per-project", "relocated"] {
        let tmp = tempdir().expect("temp dir");
        let workspace_dir = tmp.path();
        let mut config = Config::new();
        config.minimum_release_age_exclude_prune = true;
        config.unused_trust_policy_exclusions =
            pnpm_workspace::map_settings::UnusedEntryPolicy::Prune;
        config.config_dependencies = Some(
            serde_json::from_value(serde_json::json!({ "@example/plugin": "2.0.0" }))
                .expect("parse config dependency declarations"),
        );
        config.shared_workspace_lockfile = layout != "per-project";
        if layout == "relocated" {
            config.lockfile_dir = Some(workspace_dir.join("locks"));
        }
        let lockfile_dir = config.lockfile_dir_for(workspace_dir);
        std::fs::create_dir_all(lockfile_dir).expect("create lockfile directory");
        std::fs::write(workspace_dir.join("package.json"), r#"{"name":"root"}"#)
            .expect("write manifest");
        std::fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "packages: ['.']\n\
             minimumReleaseAgeExclude:\n  \
             - '@example/plugin'\n  \
             - 'foo@1.0.0 || 2.0.0 || 3.0.0'\n  \
             - unused-plugin\n\
             trustPolicyExclude:\n  \
             - '@example/plugin@1.0.0 || 2.0.0'\n  \
             - foo\n  \
             - unused-plugin\n",
        )
        .expect("write workspace settings");
        std::fs::write(
            lockfile_dir.join("pnpm-lock.yaml"),
            "lockfileVersion: '9.0'\nsnapshots:\n  foo@1.0.0: {}\n",
        )
        .expect("write main lockfile");
        let mut env = EnvLockfile::create();
        env.root_importer_mut().config_dependencies = serde_json::from_value(serde_json::json!({
            "@example/plugin": { "specifier": "2.0.0", "version": "2.0.0" },
            "unused-plugin": { "specifier": "1.0.0", "version": "1.0.0" },
        }))
        .expect("parse config dependency resolutions");
        env.snapshots = serde_saphyr::from_str("'@example/plugin@2.0.0':\n  dependencies:\n    foo: 2.0.0\nfoo@2.0.0: {}\nunused-plugin@1.0.0: {}\n")
            .expect("parse env snapshots");
        env.write(
            lockfile_dir,
            pnpm_lockfile::SymlinkedLockfile::Refuse,
            pnpm_lockfile::EnvDocumentFormat::V9,
        )
        .expect("write env lockfile");
        let manifest =
            PackageManifest::from_path(workspace_dir.join("package.json")).expect("read manifest");

        if layout == "per-project" {
            prune_against_project_lockfiles::<pnpm_reporter::SilentReporter>(
                &config,
                workspace_dir,
                MatureExclusions::Prune,
            )
            .await
            .expect("cleanup runs");
        } else {
            post_install_prune::<pnpm_reporter::SilentReporter>(
                &config,
                Some(workspace_dir),
                &manifest,
                MatureExclusions::Prune,
            )
            .await
            .expect("cleanup runs");
        }

        let yaml = std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
            .expect("read workspace settings");
        let settings: pnpm_config::WorkspaceSettings =
            serde_saphyr::from_str(&yaml).expect("parse workspace settings");
        assert_eq!(
            settings.minimum_release_age_exclude,
            Some(vec!["@example/plugin".into(), "foo@1.0.0 || 2.0.0".into()]),
            "{layout}",
        );
        assert_eq!(
            settings.trust_policy_exclude,
            Some(vec!["@example/plugin@2.0.0".into(), "foo".into()]),
            "{layout}",
        );
    }
}

#[tokio::test]
async fn skips_malformed_env_documents_without_pruning() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(
        workspace_dir.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  foo: set this to true or false\n  stale: set this to true or false\n",
    )
    .expect("write workspace settings");
    std::fs::write(
        workspace_dir.join("pnpm-lock.yaml"),
        "---\ninvalid: [\n---\nlockfileVersion: '9.0'\nsnapshots:\n  foo@1.0.0: {}\n",
    )
    .expect("write lockfile");
    let manifest = PackageManifest::from_value(
        workspace_dir.join("package.json"),
        serde_json::json!({ "name": "project" }),
    );

    post_install_prune::<pnpm_reporter::SilentReporter>(
        &Config::new(),
        Some(workspace_dir),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    let yaml = std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
        .expect("read workspace settings");
    assert!(yaml.contains("foo:") && yaml.contains("stale:"), "nothing is pruned:\n{yaml}");
}

#[tokio::test]
async fn a_malformed_env_document_fails_permissions_pruning() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(workspace_dir.join("pnpm-workspace.yaml"), "allowBuilds:\n  foo: true\n")
        .expect("write workspace settings");
    std::fs::write(
        workspace_dir.join("pnpm-lock.yaml"),
        "---\ninvalid: [\n---\nlockfileVersion: '9.0'\nsnapshots:\n  foo@1.0.0: {}\n",
    )
    .expect("write lockfile");
    let manifest = PackageManifest::from_value(
        workspace_dir.join("package.json"),
        serde_json::json!({ "name": "project" }),
    );
    let mut config = Config::new();
    config.unused_permissions_policy = pnpm_workspace::map_settings::UnusedPermissionsPolicy::Prune;

    let error = post_install_prune::<pnpm_reporter::SilentReporter>(
        &config,
        Some(workspace_dir),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .map(|_| ())
    .expect_err("a malformed env document cannot vouch for config dependencies");
    assert!(matches!(error, WriteWorkspaceCatalogsError::LoadLockfile(_)), "{error:?}");
}

#[tokio::test]
async fn build_placeholders_survive_the_exclusion_prunes_without_permissions_pruning() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(
        workspace_dir.join("pnpm-workspace.yaml"),
        "minimumReleaseAgeExclude:\n  - foo\n  - stale\nallowBuilds:\n  foo: set this to true or false\n  stale: set this to true or false\n",
    )
    .expect("write workspace settings");
    std::fs::write(
        workspace_dir.join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\nsnapshots:\n  foo@1.0.0: {}\n",
    )
    .expect("write lockfile");
    let manifest = PackageManifest::from_value(
        workspace_dir.join("package.json"),
        serde_json::json!({ "name": "project" }),
    );
    let mut config = Config::new();
    config.minimum_release_age_exclude_prune = true;
    config.minimum_release_age_exclude = Some(vec!["foo".to_string(), "stale".to_string()]);

    post_install_prune::<pnpm_reporter::SilentReporter>(
        &config,
        Some(workspace_dir),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    let yaml = std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
        .expect("read workspace settings");
    assert!(!yaml.contains("- stale"), "the exclusion prune still runs:\n{yaml}");
    assert!(
        yaml.contains("stale: set this to true or false"),
        "an undecided placeholder is not pruned without `permissions.unused: prune`:\n{yaml}",
    );
}

#[tokio::test]
async fn permissions_of_workspace_linked_packages_survive_the_prune() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(
        workspace_dir.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  linked-pkg: true\n  stale: false\n",
    )
    .expect("write workspace settings");
    std::fs::write(
        workspace_dir.join("package.json"),
        serde_json::json!({ "name": "linked-pkg" }).to_string(),
    )
    .expect("write project manifest");
    std::fs::write(workspace_dir.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\nsnapshots: {}\n")
        .expect("write lockfile");
    let manifest = PackageManifest::from_value(
        workspace_dir.join("package.json"),
        serde_json::json!({ "name": "linked-pkg" }),
    );
    let mut config = Config::new();
    config.unused_permissions_policy = pnpm_workspace::map_settings::UnusedPermissionsPolicy::Prune;

    post_install_prune::<pnpm_reporter::SilentReporter>(
        &config,
        Some(workspace_dir),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    let yaml = std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
        .expect("read workspace settings");
    assert!(
        yaml.contains("linked-pkg: true"),
        "a workspace-linked package is resolved without a snapshot:\n{yaml}",
    );
    assert!(!yaml.contains("stale"), "an unresolved entry is pruned:\n{yaml}");
}

#[tokio::test]
async fn prunes_decided_allow_builds_only_under_permissions_unused_prune() {
    for enabled in [false, true] {
        let tmp = tempdir().expect("temp dir");
        let workspace_dir = tmp.path();
        std::fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "allowBuilds:\n  foo: true\n  stale: false\n",
        )
        .expect("write workspace settings");
        std::fs::write(
            workspace_dir.join("pnpm-lock.yaml"),
            "lockfileVersion: '9.0'\nsnapshots:\n  foo@1.0.0: {}\n",
        )
        .expect("write lockfile");
        let manifest = PackageManifest::from_value(
            workspace_dir.join("package.json"),
            serde_json::json!({ "name": "project" }),
        );
        let mut config = Config::new();
        config.unused_permissions_policy = if enabled {
            pnpm_workspace::map_settings::UnusedPermissionsPolicy::Prune
        } else {
            pnpm_workspace::map_settings::UnusedPermissionsPolicy::Warn
        };

        post_install_prune::<pnpm_reporter::SilentReporter>(
            &config,
            Some(workspace_dir),
            &manifest,
            MatureExclusions::Prune,
        )
        .await
        .expect("cleanup runs");

        let yaml = std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
            .expect("read workspace settings");
        assert!(yaml.contains("foo:"), "a resolved decision stays, enabled: {enabled}");
        assert_eq!(
            yaml.contains("stale:"),
            !enabled,
            "an unresolved decision is pruned only under `permissions.unused: prune`, enabled: {enabled}",
        );
    }
}

#[tokio::test]
async fn permissions_of_linked_dependencies_survive_the_prune() {
    let tmp = tempdir().expect("temp dir");
    let root = tmp.path().join("workspace");
    let linked_dir = tmp.path().join("linked-dir");
    std::fs::create_dir_all(&root).expect("create workspace dir");
    std::fs::create_dir_all(&linked_dir).expect("create linked dir");
    std::fs::write(
        linked_dir.join("package.json"),
        serde_json::json!({ "name": "linked-target" }).to_string(),
    )
    .expect("write linked manifest");
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  missing-dir: true\npermissions:\n  linked-target:\n    skills: true\n  stale:\n    skills: true\n",
    )
    .expect("write workspace settings");
    std::fs::write(
        root.join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\n\
         importers:\n  \
         .:\n    \
         dependencies:\n      \
         missing-dir:\n        \
         specifier: link:../missing-dir\n        \
         version: link:../missing-dir\n      \
         alias:\n        \
         specifier: link:../linked-dir\n        \
         version: link:../linked-dir\n",
    )
    .expect("write lockfile");
    let manifest = PackageManifest::from_value(
        root.join("package.json"),
        serde_json::json!({ "name": "project" }),
    );
    let mut config = Config::new();
    config.unused_permissions_policy = pnpm_workspace::map_settings::UnusedPermissionsPolicy::Prune;

    post_install_prune::<pnpm_reporter::SilentReporter>(
        &config,
        Some(&root),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    let yaml =
        std::fs::read_to_string(root.join("pnpm-workspace.yaml")).expect("read workspace settings");
    assert!(yaml.contains("missing-dir: true"), "a `link:` dependency stays by alias:\n{yaml}");
    assert!(
        yaml.contains("linked-target:"),
        "an aliased `link:` dependency stays under its manifest name:\n{yaml}",
    );
    assert!(!yaml.contains("stale"), "an unresolved entry is pruned:\n{yaml}");
}

#[tokio::test]
async fn permissions_prune_reads_the_branch_lockfile_the_install_wrote() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(
        workspace_dir.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  foo: true\n  stale: false\n",
    )
    .expect("write workspace settings");
    std::fs::write(workspace_dir.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\nsnapshots: {}\n")
        .expect("write default lockfile");
    std::fs::write(
        workspace_dir.join("pnpm-lock.feature.yaml"),
        "lockfileVersion: '9.0'\nsnapshots:\n  foo@1.0.0: {}\n",
    )
    .expect("write branch lockfile");
    let manifest = PackageManifest::from_value(
        workspace_dir.join("package.json"),
        serde_json::json!({ "name": "project" }),
    );
    let mut config = Config::new();
    config.unused_permissions_policy = pnpm_workspace::map_settings::UnusedPermissionsPolicy::Prune;
    config.git_branch_lockfile_name = Some("pnpm-lock.feature.yaml".to_string());

    post_install_prune::<pnpm_reporter::SilentReporter>(
        &config,
        Some(workspace_dir),
        &manifest,
        MatureExclusions::Prune,
    )
    .await
    .expect("cleanup runs");

    let yaml = std::fs::read_to_string(workspace_dir.join("pnpm-workspace.yaml"))
        .expect("read workspace settings");
    assert!(yaml.contains("foo: true"), "a package of the branch lockfile stays:\n{yaml}");
    assert!(!yaml.contains("stale"), "an unresolved entry is pruned:\n{yaml}");
}

#[test]
fn drift_evidence_keeps_the_workspace_projects_the_prune_keeps() {
    let tmp = tempdir().expect("temp dir");
    let workspace_dir = tmp.path();
    std::fs::write(workspace_dir.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace settings");
    std::fs::create_dir_all(workspace_dir.join("packages/unlinked")).expect("create project dir");
    std::fs::write(
        workspace_dir.join("packages/unlinked/package.json"),
        serde_json::json!({ "name": "unlinked" }).to_string(),
    )
    .expect("write project manifest");
    let content = "lockfileVersion: '9.0'\nsnapshots: {}\n";
    std::fs::write(workspace_dir.join("pnpm-lock.yaml"), content).expect("write lockfile");
    let mut config = Config::new();
    config.unused_permissions_policy = pnpm_workspace::map_settings::UnusedPermissionsPolicy::Prune;
    config.workspace_dir = Some(workspace_dir.to_path_buf());

    config.unused_trust_policy_exclusions = pnpm_workspace::map_settings::UnusedEntryPolicy::Prune;
    let versions = installed_prune_versions(
        &config,
        workspace_dir,
        &pnpm_crypto_hash::create_short_hash(content),
        |_| true,
    )
    .expect("the installed lockfile is readable");

    assert!(versions.including_workspace.contains_key("unlinked"), "{versions:?}");
    assert!(!versions.trust().contains_key("unlinked"), "{versions:?}");
}

#[tokio::test]
async fn unavailable_trust_policy_warnings_do_not_fail_an_install_or_guess_unused_entries() {
    use pnpm_reporter::{
        LogEvent,
        Reporter,
    };
    use pnpm_workspace::map_settings::UnusedEntryPolicy;
    use std::sync::Mutex;

    static MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            if let LogEvent::Global(log) = event {
                MESSAGES
                    .lock()
                    .unwrap()
                    .push(log.message.clone());
            }
        }
    }

    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("pnpm-lock.yaml");
    let main = "lockfileVersion: '9.0'\nsnapshots:\n  foo@1.0.0: {}\n";
    std::fs::write(&path, format!("---\ninvalid: [\n---\n{main}")).unwrap();
    let wanted = Lockfile::parse(main, &path).unwrap().unwrap();
    let manifest = PackageManifest::from_value(
        dir.join("package.json"),
        serde_json::json!({ "name": "project" }),
    );
    let mut config = Config::new();
    config.workspace_dir = Some(dir.to_path_buf());
    config.unused_trust_policy_exclusions = UnusedEntryPolicy::Warn;
    config.trust_policy_exclude = Some(Vec::new());
    post_install_prune::<RecordingReporter>(&config, Some(dir), &manifest, MatureExclusions::Prune)
        .await
        .unwrap();
    assert!(MESSAGES.lock().unwrap().is_empty());

    config.trust_policy_exclude = Some(vec!["plugin".to_string()]);
    post_install_prune::<RecordingReporter>(&config, Some(dir), &manifest, MatureExclusions::Prune)
        .await
        .unwrap();
    let warning = super::exclusions::repeat_install_trust_warning(
        &config,
        &manifest,
        pnpm_lockfile::MaybeLazyLockfile::Loaded(Some(&wanted)),
    );
    let warning = warning.expect("warn about the unavailable check on a repeat install");
    assert!(warning.starts_with("Could not check for unused trustPolicy exclusions"), "{warning}");
    assert_eq!(*MESSAGES.lock().unwrap(), [warning]);

    config.unused_trust_policy_exclusions = UnusedEntryPolicy::Prune;
    assert!(matches!(
        post_install_prune::<RecordingReporter>(
            &config,
            Some(dir),
            &manifest,
            MatureExclusions::Prune
        )
        .await,
        Err(WriteWorkspaceCatalogsError::LoadLockfile(_)),
    ));
}
