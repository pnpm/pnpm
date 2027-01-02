use super::{
    AutoSetup,
    GlobalUpdateMode,
    activation::FsRename,
    bootstrap,
    global_group_config,
    handle_off_path_with,
    has_pnpm_cli_dependency,
    install::resolved_direct_versions,
    remove::{
        FsGlobalRemoval,
        GlobalPackageBinSnapshot,
        snapshot_global_package,
    },
    selectors::{
        infer_local_package_alias,
        replacement_aliases,
        should_replace_existing_package,
    },
    shims::{
        check_virtual_shim_conflicts,
        link_global_bins,
    },
    update_selectors,
    update_selectors::apply_runtime_range_bumps,
};
use crate::{
    cli_args::{
        global::{
            cleanup::{
                FsRemoveDirAll,
                discard_install_dir_on_error_with_fs,
            },
            remove::{
                GlobalInstallCleanup,
                GlobalRemovalTransaction,
                commit_global_removal,
            },
            selectors::{
                is_windows_drive_path,
                resolve_local_param,
                split_comma_separated,
            },
        },
        shim::record_virtual_shim_state,
    },
    shim_dispatch::{
        ShimTarget,
        install_native_shim,
        native_shim_is_installed,
        remove_native_shim,
    },
};
use miette::IntoDiagnostic;
use node_semver::Version;
use pnpm_cmd_shim::{
    Host as CmdShimHost,
    PackageBinSource,
    remove_bin as remove_cmd_shim,
};
use pnpm_config::{
    Config,
    EnvVarOs,
};
use pnpm_fs::{
    force_symlink_dir,
    remove_symlink_dir,
};
use pnpm_global::GlobalPackageInfo;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use serde_json::json;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    ffi::OsString,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};
use tempfile::TempDir;

struct BinRemovalFailure;
struct HashRemovalFailure;

impl FsRename for BinRemovalFailure {
    fn rename(source: &Path, target: &Path) -> io::Result<()> {
        <CmdShimHost as FsRename>::rename(source, target)
    }
}

impl FsGlobalRemoval for BinRemovalFailure {
    fn remove_bin_slot(path: &Path) -> io::Result<()> {
        if path.ends_with("other") {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected other-bin removal failure",
            ));
        }
        remove_cmd_shim(path)
    }
}

impl FsRename for HashRemovalFailure {
    fn rename(source: &Path, target: &Path) -> io::Result<()> {
        <CmdShimHost as FsRename>::rename(source, target)
    }
}

impl FsGlobalRemoval for HashRemovalFailure {
    fn remove_hash_link(path: &Path) -> io::Result<()> {
        if path.ends_with("group-hash") {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected hash-link removal failure",
            ));
        }
        remove_symlink_dir(path)
    }
}

#[test]
fn comma_splits_into_selectors() {
    let base = Path::new("/nonexistent");
    assert_eq!(split_comma_separated("foo,bar", base), vec!["foo", "bar"]);
    assert_eq!(split_comma_separated("foo", base), vec!["foo"]);
}

#[test]
fn urls_are_kept_whole() {
    let base = Path::new("/nonexistent");
    assert_eq!(
        split_comma_separated("https://example.com/a,b.tgz", base),
        vec!["https://example.com/a,b.tgz"],
    );
}

#[test]
fn a_virtual_shim_only_yields_to_its_own_package() {
    let root = tempfile::tempdir().expect("create temp directory");
    let bin_dir = root.path().join("bin");
    let package_dir = root.path().join("package");
    fs::create_dir_all(&package_dir).expect("create package directory");
    fs::write(package_dir.join("cli.js"), "").expect("write package bin");
    install_native_shim(&bin_dir, "tool", &ShimTarget::Virtual("owner".to_string()))
        .expect("link virtual shim");

    let owner = PackageBinSource::new(
        package_dir.clone(),
        Arc::new(json!({ "name": "owner", "bin": { "tool": "cli.js" } })),
    );
    check_virtual_shim_conflicts(&[owner], &bin_dir).expect("allow the owning package");

    let unrelated = PackageBinSource::new(
        package_dir.clone(),
        Arc::new(json!({ "name": "unrelated", "bin": { "tool": "cli.js" } })),
    );
    let error = check_virtual_shim_conflicts(std::slice::from_ref(&unrelated), &bin_dir)
        .unwrap_err()
        .to_string();
    assert!(error.contains(r#"project-aware shim for "owner""#), "{error}");

    remove_native_shim(&bin_dir, "tool").expect("remove virtual shim");
    fs::write(bin_dir.join("tool"), "globally installed shim").expect("replace virtual shim");
    record_virtual_shim_state(&bin_dir, "owner", vec!["tool".to_string()])
        .expect("record restoration state");
    let error = check_virtual_shim_conflicts(&[unrelated], &bin_dir).unwrap_err().to_string();
    assert!(error.contains(r#"project-aware shim for "owner""#), "{error}");

    let owner = PackageBinSource::new(
        package_dir,
        Arc::new(json!({ "name": "owner", "bin": { "tool": "cli.js" } })),
    );
    check_virtual_shim_conflicts(&[owner], &bin_dir).expect("allow the recorded owner");
}

#[test]
fn bin_cleanup_failure_restores_package_commands() {
    let fixture = GlobalRemovalFixture::new();
    let bins_to_keep = HashSet::from(["owner".to_string()]);
    let cleanup = fixture.cleanup(&bins_to_keep);
    let transaction = fixture.transaction(&cleanup);

    let error = commit_global_removal::<BinRemovalFailure>(&transaction, || {
        install_native_shim(
            &fixture.global_bin_dir,
            "owner",
            &ShimTarget::Virtual("owner".to_string()),
        )
        .into_diagnostic()
    })
    .expect_err("the injected bin cleanup must fail removal");

    assert!(format!("{error:?}").contains("injected other-bin removal failure"));
    fixture.assert_package_commands_restored();
}

#[test]
fn hash_cleanup_failure_restores_package_commands() {
    let fixture = GlobalRemovalFixture::new();
    let bins_to_keep = HashSet::from(["owner".to_string()]);
    let cleanup = fixture.cleanup(&bins_to_keep);
    let transaction = fixture.transaction(&cleanup);

    let error = commit_global_removal::<HashRemovalFailure>(&transaction, || {
        install_native_shim(
            &fixture.global_bin_dir,
            "owner",
            &ShimTarget::Virtual("owner".to_string()),
        )
        .into_diagnostic()
    })
    .expect_err("the injected hash cleanup must fail removal");

    assert!(format!("{error:?}").contains("injected hash-link removal failure"));
    fixture.assert_package_commands_restored();
}

#[test]
fn later_hash_cleanup_failure_restores_earlier_groups() {
    let fixture = GlobalRemovalFixture::new();
    let first_group =
        fixture.seed_group(GlobalGroupSpec { alias: "first", hash: "first-hash", bin: "first" });
    let groups = vec![first_group.clone(), fixture.group.clone()];
    let affected_bin_names = fixture.affected_bin_names
        .iter()
        .cloned()
        .chain(["first".to_string()])
        .collect();
    let bins_to_keep = HashSet::new();
    let cleanup = fixture.cleanup(&bins_to_keep);
    let transaction = GlobalRemovalTransaction {
        groups: &groups,
        cleanup: &cleanup,
        affected_bin_names: &affected_bin_names,
    };

    let error = commit_global_removal::<HashRemovalFailure>(&transaction, || Ok(()))
        .expect_err("the later injected hash cleanup must fail removal");

    assert!(format!("{error:?}").contains("injected hash-link removal failure"));
    fixture.assert_package_commands_restored();
    assert_eq!(
        fs::read(fixture.global_bin_dir.join("first")).expect("read first bin"),
        b"old first\n",
    );
    assert!(pnpm_global::get_hash_link(&fixture.global_pkg_dir, &first_group.info.hash).exists());
    assert!(first_group.info.install_dir.exists());
}

#[test]
fn detects_windows_drive_paths() {
    assert!(is_windows_drive_path(r"C:\foo"));
    assert!(is_windows_drive_path("d:/bar"));
    assert!(!is_windows_drive_path("foo"));
}

#[test]
fn latest_update_uses_the_latest_tag_for_plain_npm_alias_and_runtime_dependencies() {
    let dependencies = vec![
        ("private-linked-pkg".to_string(), "link:/home/user/private-linked-pkg".to_string()),
        ("local-tarball-pkg".to_string(), "file:/home/user/local-tarball-pkg.tgz".to_string()),
        ("git-pkg".to_string(), "github:user/git-pkg".to_string()),
        ("remote-tarball-pkg".to_string(), "https://example.com/pkg.tgz".to_string()),
        ("aliased-pkg".to_string(), "npm:other-pkg@^2.0.0".to_string()),
        ("scoped-alias".to_string(), "npm:@scope/pkg@1.0.0".to_string()),
        ("same-name-npm".to_string(), "npm:^1.0.0".to_string()),
        ("same-name-exact".to_string(), "npm:1.0.0".to_string()),
        ("named-registry-pkg".to_string(), "gh:^3.0.0".to_string()),
        ("node".to_string(), "runtime:^20.0.0".to_string()),
        ("deno".to_string(), "runtime:^1.40.0".to_string()),
        ("bun".to_string(), "runtime:1.1.0".to_string()),
        ("foo".to_string(), "^1.0.0".to_string()),
        ("bar".to_string(), "next".to_string()),
    ];
    assert_eq!(
        update_selectors(&dependencies, GlobalUpdateMode::Latest, &HashMap::new()),
        vec![
            "private-linked-pkg@link:/home/user/private-linked-pkg",
            "local-tarball-pkg@file:/home/user/local-tarball-pkg.tgz",
            "git-pkg@github:user/git-pkg",
            "remote-tarball-pkg@https://example.com/pkg.tgz",
            "aliased-pkg@npm:other-pkg@latest",
            "scoped-alias@npm:@scope/pkg@latest",
            "same-name-npm@npm:same-name-npm@latest",
            "same-name-exact@npm:same-name-exact@latest",
            "named-registry-pkg@gh:^3.0.0",
            "node@runtime:latest",
            "deno@runtime:latest",
            "bun@runtime:latest",
            "foo@latest",
            "bar@latest",
        ],
    );
    assert_eq!(
        update_selectors(&dependencies, GlobalUpdateMode::DeclaredRange, &HashMap::new()),
        dependencies
            .iter()
            .map(|(alias, spec)| format!("{alias}@{spec}"))
            .collect::<Vec<String>>(),
    );
}

#[test]
fn tag_update_uses_the_tag_only_for_plain_version_dependencies() {
    let dependencies = vec![
        ("private-linked-pkg".to_string(), "link:/home/user/private-linked-pkg".to_string()),
        ("aliased-pkg".to_string(), "npm:other-pkg@^2.0.0".to_string()),
        ("named-registry-pkg".to_string(), "gh:^3.0.0".to_string()),
        ("node".to_string(), "runtime:^20.0.0".to_string()),
        ("git-shorthand-pkg".to_string(), "user/repo".to_string()),
        ("relative-path-pkg".to_string(), "../local-pkg".to_string()),
        ("foo".to_string(), "^1.0.0".to_string()),
        ("bar".to_string(), "latest".to_string()),
    ];
    assert_eq!(
        update_selectors(&dependencies, GlobalUpdateMode::Tag("next"), &HashMap::new()),
        vec![
            "private-linked-pkg@link:/home/user/private-linked-pkg",
            "aliased-pkg@npm:other-pkg@^2.0.0",
            "named-registry-pkg@gh:^3.0.0",
            "node@runtime:^20.0.0",
            "git-shorthand-pkg@user/repo",
            "relative-path-pkg@../local-pkg",
            "foo@next",
            "bar@next",
        ],
    );
    let pins = HashMap::from([("foo".to_string(), "1.5.0".to_string())]);
    assert_eq!(
        update_selectors(&dependencies[6..], GlobalUpdateMode::Tag("next"), &pins),
        vec!["foo@1.5.0", "bar@next"],
    );
}

#[test]
fn latest_update_preserves_node_prerelease_channels() {
    let dependencies = vec![("node".to_string(), "runtime:22.0.0-rc.1".to_string())];
    assert_eq!(
        update_selectors(&dependencies, GlobalUpdateMode::Latest, &HashMap::new()),
        vec!["node@runtime:rc/latest"],
    );
}

/// An update must never move a package backwards, so a pinned alias is held at
/// the version it is already on while the rest of the group still updates.
#[test]
fn a_pinned_dependency_is_held_at_its_installed_version() {
    let dependencies = vec![
        ("prerelease".to_string(), "^2.0.0".to_string()),
        ("aliased".to_string(), "npm:other-pkg@^2.0.0".to_string()),
        ("same-name-exact".to_string(), "npm:1.0.0".to_string()),
        ("node".to_string(), "runtime:^22.0.0".to_string()),
        ("stable".to_string(), "^1.0.0".to_string()),
    ];
    let pins = HashMap::from([
        ("prerelease".to_string(), "2.0.0".to_string()),
        ("aliased".to_string(), "2.5.0".to_string()),
        ("same-name-exact".to_string(), "1.5.0".to_string()),
        ("node".to_string(), "22.4.0".to_string()),
    ]);

    assert_eq!(
        update_selectors(&dependencies, GlobalUpdateMode::Latest, &pins),
        vec![
            "prerelease@2.0.0",
            "aliased@npm:other-pkg@2.5.0",
            "same-name-exact@npm:same-name-exact@1.5.0",
            "node@runtime:22.4.0",
            "stable@latest",
        ],
    );
}

#[test]
fn unnamed_local_package_uses_directory_name_as_alias() {
    let root = tempfile::tempdir().expect("create temp directory");
    let package_dir = create_local_package(root.path(), "local-package", "{}");
    let selector = format!("file:{}", package_dir.display());

    assert_eq!(
        infer_local_package_alias(&selector).expect("infer package alias"),
        format!("local-package@{selector}"),
    );
}

#[test]
fn dot_relative_file_selectors_resolve_from_the_configured_base_directory() {
    let root = tempfile::tempdir().expect("create temp directory");
    let package_dir = create_local_package(root.path(), "local-package", "{}");
    let resolved = resolve_local_param("file:.", package_dir.as_path());

    assert_eq!(
        infer_local_package_alias(&resolved).expect("infer package alias"),
        format!("local-package@{resolved}"),
    );
}

/// Parity with the TypeScript `resolveLocalParam`: non-dot `file:`/`link:`
/// selectors are left untouched. Rewriting a bare name against `base_dir`
/// would diverge from pnpm, and rewriting `file:~/…` would defeat the
/// resolver's home-directory expansion.
#[test]
fn non_dot_local_selectors_are_passed_through_unchanged() {
    let base_dir = Path::new("/base");
    for selector in ["file:local-package", "file:~/pkg", "link:~/pkg", "link:pkg"] {
        assert_eq!(resolve_local_param(selector, base_dir), selector);
    }
}

#[test]
fn parent_file_selector_uses_parent_directory_name_as_alias() {
    let root = tempfile::tempdir().expect("create temp directory");
    let package_dir = create_local_package(root.path(), "local-package", "{}");
    let child_dir = package_dir.join("child");
    std::fs::create_dir(&child_dir).expect("create local package child");
    let resolved = resolve_local_param("file:..", &child_dir);

    assert_eq!(
        infer_local_package_alias(&resolved).expect("infer package alias"),
        format!("local-package@{resolved}"),
    );
}

#[test]
fn invalid_inferred_package_name_is_rejected() {
    let root = tempfile::tempdir().expect("create temp directory");
    let package_dir =
        create_local_package(root.path(), "local-package", r#"{ "name": "Invalid Name" }"#);
    let selector = format!("file:{}", package_dir.display());

    let error = infer_local_package_alias(&selector).expect_err("reject invalid package name");

    assert!(error.to_string().contains(r#"Invalid package name "Invalid Name"."#));
}

#[test]
fn pnpm_package_aliases_replace_each_other() {
    assert_eq!(replacement_aliases(&["@pnpm/exe".to_string()]), vec!["@pnpm/exe", "pnpm"]);
    assert_eq!(replacement_aliases(&["pnpm".to_string()]), vec!["pnpm", "@pnpm/exe"]);
}

#[test]
fn unrelated_aliases_are_not_expanded() {
    assert_eq!(
        replacement_aliases(&["eslint".to_string(), "typescript".to_string()]),
        vec!["eslint", "typescript"],
    );
}

#[test]
fn pnpm_alias_equivalence_only_replaces_pnpm_cli_groups() {
    let aliases = vec!["@pnpm/exe".to_string()];
    let aliases_to_replace = replacement_aliases(&aliases);

    assert!(should_replace_existing_package(
        &global_package(&["pnpm"]),
        &aliases,
        &aliases_to_replace,
    ));
    assert!(!should_replace_existing_package(
        &global_package(&["pnpm", "eslint"]),
        &aliases,
        &aliases_to_replace,
    ));
}

#[test]
fn exact_aliases_still_replace_mixed_groups() {
    let aliases = vec!["@pnpm/exe".to_string()];
    let aliases_to_replace = replacement_aliases(&aliases);

    assert!(should_replace_existing_package(
        &global_package(&["@pnpm/exe", "eslint"]),
        &aliases,
        &aliases_to_replace,
    ));
}

#[test]
fn ownership_snapshot_preserves_manifest_diagnostic_codes() {
    struct FailingFreshInstallCleanup;

    impl FsRemoveDirAll for FailingFreshInstallCleanup {
        fn remove_dir_all(_: &Path) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }

    let root = tempfile::tempdir().expect("create ownership fixture");
    let info = GlobalPackageInfo {
        hash: "hash".to_string(),
        install_dir: root.path().to_path_buf(),
        dependencies: vec![("dependency".to_string(), "1.0.0".to_string())],
    };
    let manifest_path = root.path().join("node_modules/dependency/package.json");

    let empty =
        snapshot_global_package(info.clone()).expect("a group without node_modules owns no bins");
    assert!(empty.bin_names.is_empty());

    // A dependency directory without its manifest still fails closed.
    std::fs::create_dir_all(root.path().join("node_modules/dependency"))
        .expect("create dependency directory");

    let missing = snapshot_global_package(info.clone())
        .err()
        .expect("a missing ownership manifest must fail");
    let missing: &(dyn miette::Diagnostic + Send + Sync) = missing.as_ref();
    assert_eq!(
        miette::Diagnostic::code(missing).map(|code| code.to_string()),
        Some("ERR_PNPM_PACKAGE_MANIFEST_IO_ERROR".to_string()),
    );

    let missing = snapshot_global_package(info.clone())
        .err()
        .expect("a missing ownership manifest must fail");
    let cleanup_error = discard_install_dir_on_error_with_fs::<FailingFreshInstallCleanup, (), _>(
        root.path(),
        Err(missing),
    )
    .expect_err("a fresh install that cannot be discarded must fail");
    let cleanup_diagnostic: &(dyn miette::Diagnostic + Send + Sync) = cleanup_error.as_ref();
    let install_diagnostic = miette::Diagnostic::diagnostic_source(cleanup_diagnostic)
        .expect("cleanup failure retains the install diagnostic");
    assert_eq!(
        miette::Diagnostic::code(install_diagnostic).map(|code| code.to_string()),
        Some("ERR_PNPM_PACKAGE_MANIFEST_IO_ERROR".to_string()),
    );
    let cleanup_reports = miette::Diagnostic::related(cleanup_diagnostic)
        .expect("cleanup failure reports the remaining artifact")
        .collect::<Vec<_>>();
    assert_eq!(cleanup_reports.len(), 1);
    assert!(
        cleanup_reports[0]
            .to_string()
            .contains(&root.path().display().to_string()),
    );

    std::fs::create_dir_all(manifest_path.parent().expect("manifest parent"))
        .expect("create dependency directory");
    std::fs::write(manifest_path, "{").expect("write malformed ownership manifest");
    let malformed =
        snapshot_global_package(info).err().expect("a malformed ownership manifest must fail");
    let malformed: &(dyn miette::Diagnostic + Send + Sync) = malformed.as_ref();
    assert_eq!(
        miette::Diagnostic::code(malformed).map(|code| code.to_string()),
        Some("ERR_PNPM_PACKAGE_MANIFEST_SERIALIZATION_ERROR".to_string()),
    );
}

struct GlobalRemovalFixture {
    _root: TempDir,
    global_pkg_dir: PathBuf,
    global_bin_dir: PathBuf,
    group: GlobalPackageBinSnapshot,
    affected_bin_names: HashSet<String>,
}

#[derive(Clone, Copy)]
struct GlobalGroupSpec<'a> {
    alias: &'a str,
    hash: &'a str,
    bin: &'a str,
}

impl GlobalRemovalFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("create global removal fixture");
        let global_pkg_dir = root.path().join("global");
        let global_bin_dir = root.path().join("bin");
        let install_dir = global_pkg_dir.join("install");
        let package_dir = install_dir.join("node_modules/owner");
        fs::create_dir_all(&package_dir).expect("create installed package directory");
        fs::create_dir_all(&global_bin_dir).expect("create global bin directory");
        fs::write(
            package_dir.join("package.json"),
            serde_json::to_vec(&json!({
                "name": "owner",
                "version": "1.0.0",
                "bin": {
                    "owner": "owner.js",
                    "other": "other.js",
                },
            }))
            .expect("serialize installed package manifest"),
        )
        .expect("write installed package manifest");
        for name in ["owner", "other"] {
            fs::write(package_dir.join(format!("{name}.js")), "").expect("write bin source");
            fs::write(global_bin_dir.join(name), format!("old {name}\n"))
                .expect("write global bin");
        }
        let group = GlobalPackageInfo {
            hash: "group-hash".to_string(),
            install_dir,
            dependencies: vec![("owner".to_string(), "1.0.0".to_string())],
        };
        force_symlink_dir(
            &group.install_dir,
            &pnpm_global::get_hash_link(&global_pkg_dir, &group.hash),
        )
        .expect("seed global hash link");
        Self {
            _root: root,
            global_pkg_dir,
            global_bin_dir,
            group: snapshot_global_package(group).expect("snapshot fixture group ownership"),
            affected_bin_names: HashSet::from(["owner".to_string(), "other".to_string()]),
        }
    }

    fn cleanup<'a>(&'a self, bins_to_keep: &'a HashSet<String>) -> GlobalInstallCleanup<'a> {
        GlobalInstallCleanup {
            global_pkg_dir: &self.global_pkg_dir,
            global_bin_dir: &self.global_bin_dir,
            bins_to_keep,
            hash_to_keep: None,
            context: "global",
        }
    }

    fn transaction<'a>(
        &'a self,
        cleanup: &'a GlobalInstallCleanup<'a>,
    ) -> GlobalRemovalTransaction<'a> {
        GlobalRemovalTransaction {
            groups: std::slice::from_ref(&self.group),
            cleanup,
            affected_bin_names: &self.affected_bin_names,
        }
    }

    fn seed_group(&self, spec: GlobalGroupSpec<'_>) -> GlobalPackageBinSnapshot {
        let install_dir = self.global_pkg_dir.join(format!("install-{}", spec.alias));
        let package_dir = install_dir.join("node_modules").join(spec.alias);
        fs::create_dir_all(&package_dir).expect("create installed package directory");
        fs::write(
            package_dir.join("package.json"),
            serde_json::to_vec(&json!({
                "name": spec.alias,
                "version": "1.0.0",
                "bin": { (spec.bin): format!("{}.js", spec.bin) },
            }))
            .expect("serialize installed package manifest"),
        )
        .expect("write installed package manifest");
        fs::write(package_dir.join(format!("{}.js", spec.bin)), "").expect("write bin source");
        fs::write(self.global_bin_dir.join(spec.bin), format!("old {}\n", spec.bin))
            .expect("write global bin");
        let group = GlobalPackageInfo {
            hash: spec.hash.to_string(),
            install_dir,
            dependencies: vec![(spec.alias.to_string(), "1.0.0".to_string())],
        };
        force_symlink_dir(
            &group.install_dir,
            &pnpm_global::get_hash_link(&self.global_pkg_dir, &group.hash),
        )
        .expect("seed global hash link");
        snapshot_global_package(group).expect("snapshot seeded group ownership")
    }

    fn assert_package_commands_restored(&self) {
        assert_eq!(
            fs::read(self.global_bin_dir.join("owner")).expect("read owner bin"),
            b"old owner\n",
        );
        assert_eq!(
            fs::read(self.global_bin_dir.join("other")).expect("read other bin"),
            b"old other\n",
        );
        assert!(pnpm_global::get_hash_link(&self.global_pkg_dir, &self.group.info.hash).exists());
        assert!(self.group.info.install_dir.exists());
        let backup_count = fs::read_dir(&self.global_bin_dir)
            .expect("read global bin directory")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".pnpm-bin-backup-")
            })
            .count();
        assert_eq!(backup_count, 0);
    }
}

fn global_package(aliases: &[&str]) -> GlobalPackageInfo {
    GlobalPackageInfo {
        hash: "hash".to_string(),
        install_dir: PathBuf::from("/global/hash"),
        dependencies: aliases
            .iter()
            .map(|alias| ((*alias).to_string(), "1.0.0".to_string()))
            .collect(),
    }
}

fn create_local_package(root: &Path, directory_name: &str, manifest: &str) -> PathBuf {
    let package_dir = root.join(directory_name);
    std::fs::create_dir(&package_dir).expect("create local package");
    std::fs::write(package_dir.join("package.json"), manifest)
        .expect("write local package manifest");
    package_dir
}

#[test]
fn a_group_config_carries_the_persisted_minimum_release_age_excludes() {
    let dir = TempDir::new().expect("temp dir");
    fs::write(dir.path().join("pnpm-workspace.yaml"), "minimumReleaseAgeExclude:\n  - foo@2.0.0\n")
        .expect("write the group manifest");
    let mut base = Config::new();
    base.minimum_release_age_exclude = Some(vec!["bar@1.0.0".to_string()]);

    let config =
        global_group_config(&base, dir.path(), dir.path(), None).expect("build the group config");

    assert_eq!(
        config.minimum_release_age_exclude,
        Some(vec!["bar@1.0.0".to_string(), "foo@2.0.0".to_string()]),
    );
}

/// A group installed after an earlier group of the same command moved the
/// legacy decisions into the global `config.yaml` still sees them, although
/// the base config was loaded before the move.
#[test]
fn a_group_config_reads_the_decisions_recorded_after_the_base_config_loaded() {
    let config_dir = TempDir::new().expect("config dir");
    let global_pkg_dir = TempDir::new().expect("global packages dir");
    fs::write(
        config_dir.path().join("config.yaml"),
        "globalPackagesConfig:\n  permissions:\n    esbuild:\n      build: true\n",
    )
    .expect("write the global config");
    let mut base = Config::new();
    base.config_dir = Some(config_dir.path().to_path_buf());

    let config = global_group_config(&base, global_pkg_dir.path(), global_pkg_dir.path(), None)
        .expect("build the group config");

    assert_eq!(config.allow_builds.get("esbuild"), Some(&true));
}

/// The legacy decisions sit below every layer the loader applied, so they
/// cannot turn on what the environment turned off.
#[test]
fn a_group_config_keeps_an_explicit_build_policy_over_the_legacy_one() {
    let global_pkg_dir = TempDir::new().expect("global packages dir");
    fs::write(
        global_pkg_dir.path().join("pnpm-workspace.yaml"),
        "dangerouslyAllowAllBuilds: true\nallowBuilds:\n  esbuild: true\n",
    )
    .expect("write the legacy settings");
    let mut base = Config::new();
    base.allow_builds.insert("esbuild".to_string(), false);
    base.explicit_settings.insert(
        "dangerouslyAllowAllBuilds".to_string(),
        serde_json::Value::Bool(false),
    );

    let config = global_group_config(&base, global_pkg_dir.path(), global_pkg_dir.path(), None)
        .expect("build the group config");

    assert!(!config.dangerously_allow_all_builds);
    assert_eq!(config.allow_builds.get("esbuild"), Some(&false));
}

#[test]
fn a_group_config_resolves_hoisted_dependencies_from_its_own_install_dir() {
    let dir = TempDir::new().expect("temp dir");
    let mut base = Config::new();
    base.extra_env.insert("NODE_PATH".to_string(), "/caller/node_modules".to_string());

    let config =
        global_group_config(&base, dir.path(), dir.path(), None).expect("build the group config");

    assert!(config.enable_global_virtual_store);
    assert_eq!(config.global_virtual_store_dir, base.store_dir.links());
    let node_path = config.extra_env.get("NODE_PATH").expect("NODE_PATH is set");
    assert!(!node_path.contains("/caller/"), "{node_path}");
    assert!(
        node_path.contains(
            &dir.path()
                .join("node_modules")
                .display()
                .to_string()
        ),
        "{node_path}",
    );
}

#[test]
fn update_selectors_preserve_deno_bun_ranges_and_ignore_non_runtime_tools() {
    let deps = vec![
        ("node".to_string(), "runtime:rc/^20.0.0".to_string()),
        ("deno".to_string(), "runtime:^1.40.0".to_string()),
        ("bun".to_string(), "runtime:1.1.0".to_string()),
        ("custom".to_string(), "tool:1.0.0".to_string()),
    ];
    let initial = update_selectors(&deps, GlobalUpdateMode::Latest, &HashMap::new());
    assert_eq!(
        initial,
        vec![
            "node@runtime:rc/latest",
            "deno@runtime:latest",
            "bun@runtime:latest",
            "custom@tool:1.0.0",
        ],
    );

    let resolved = HashMap::from([
        ("node".to_string(), Version::parse("24.0.0-rc.4").expect("semver")),
        ("deno".to_string(), Version::parse("2.4.2").expect("semver")),
        ("bun".to_string(), Version::parse("1.2.19").expect("semver")),
    ]);
    let bumped = apply_runtime_range_bumps(
        &deps,
        &initial,
        &HashMap::new(),
        &resolved,
        RangeSpecStyle::Major,
    );
    assert_eq!(
        bumped,
        vec![
            "node@runtime:rc/latest",
            "deno@runtime:^2.4.2",
            "bun@runtime:1.2.19",
            "custom@tool:1.0.0",
        ],
    );

    let pins = HashMap::from([
        ("node".to_string(), "24.0.0".to_string()),
        ("deno".to_string(), "2.5.0".to_string()),
    ]);
    let pinned = update_selectors(&deps, GlobalUpdateMode::Latest, &pins);
    assert_eq!(
        pinned,
        vec![
            "node@runtime:rc/24.0.0",
            "deno@runtime:2.5.0",
            "bun@runtime:latest",
            "custom@tool:1.0.0",
        ],
    );
}

#[test]
fn has_pnpm_cli_dependency_detects_exact_npm_spec_and_malformed_union() {
    let pnpm_exact_npm = GlobalPackageInfo {
        install_dir: PathBuf::from("/global/v11/pnpm-group"),
        hash: "hash-pnpm".to_string(),
        dependencies: vec![("pnpm".to_string(), "npm:12.0.0".to_string())],
    };
    assert!(has_pnpm_cli_dependency(&pnpm_exact_npm));

    let aliased_malformed_union = GlobalPackageInfo {
        install_dir: PathBuf::from("/global/v11/pnpm-union"),
        hash: "hash-pnpm-union".to_string(),
        dependencies: vec![("foo".to_string(), "npm:pnpm@9||".to_string())],
    };
    assert!(has_pnpm_cli_dependency(&aliased_malformed_union));
}

#[test]
fn update_selectors_move_a_registry_tool_to_its_newest_release_only_with_latest() {
    let deps = vec![
        ("jq".to_string(), "aqua:jqlang/jq@^1.7.0".to_string()),
        ("kit".to_string(), "gh-release:acme/kit@2.0.0".to_string()),
    ];
    assert_eq!(
        update_selectors(&deps, GlobalUpdateMode::Latest, &HashMap::new()),
        vec!["jq@aqua:jqlang/jq", "kit@gh-release:acme/kit"],
    );
    assert_eq!(
        update_selectors(&deps, GlobalUpdateMode::DeclaredRange, &HashMap::new()),
        vec!["jq@aqua:jqlang/jq@^1.7.0", "kit@gh-release:acme/kit@2.0.0"],
    );
    assert_eq!(
        update_selectors(&deps, GlobalUpdateMode::Tag("next"), &HashMap::new()),
        vec!["jq@aqua:jqlang/jq@^1.7.0", "kit@gh-release:acme/kit@2.0.0"],
    );
}

#[test]
fn the_commands_of_a_registry_tool_are_linked_as_executables() {
    let dir = TempDir::new().expect("temp dir");
    let install_dir = dir.path().join("group");
    let global_bin_dir = dir.path().join("bin");
    let tool_dir = install_dir.join("node_modules/jq");
    fs::create_dir_all(&tool_dir).expect("create the tool dir");
    // A ZIP archive may hold the command without its executable bits.
    fs::write(tool_dir.join("jq"), "").expect("write the tool's command");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tool_dir.join("jq"), fs::Permissions::from_mode(0o644))
            .expect("drop the executable bits");
    }
    let manifest = json!({ "name": "jq", "version": "1.8.1", "bin": { "jq": "jq" } });
    let pkgs = [PackageBinSource::new(tool_dir, std::sync::Arc::new(manifest))];
    let dependencies = [("jq".to_string(), "aqua:jqlang/jq@^1.8.1".to_string())];

    link_global_bins(
        &Config::new(),
        &install_dir,
        &pkgs,
        &dependencies,
        &global_bin_dir,
        &HashSet::new(),
    )
    .expect("link the tool's commands");

    assert!(native_shim_is_installed(&global_bin_dir, "jq"));
    assert!(!global_bin_dir.join("jq.cmd").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(install_dir.join("node_modules/jq/jq"))
            .expect("read the command's mode")
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "{mode:o}");
    }
}

#[test]
fn a_registry_tool_does_not_take_a_command_another_package_wins() {
    let dir = TempDir::new().expect("temp dir");
    let install_dir = dir.path().join("group");
    let global_bin_dir = dir.path().join("bin");
    let package_dir = install_dir.join("node_modules/gh");
    let tool_dir = install_dir.join("node_modules/cli");
    fs::create_dir_all(&package_dir).expect("create the package dir");
    fs::create_dir_all(&tool_dir).expect("create the tool dir");
    fs::write(package_dir.join("gh.js"), "").expect("write the package's bin");
    fs::write(tool_dir.join("gh"), "").expect("write the tool's command");
    let package = json!({ "name": "gh", "version": "1.0.0", "bin": { "gh": "gh.js" } });
    let tool = json!({ "name": "cli", "version": "2.0.0", "bin": { "gh": "gh" } });
    let pkgs = [
        PackageBinSource::new(package_dir, std::sync::Arc::new(package)),
        PackageBinSource::new(tool_dir, std::sync::Arc::new(tool)),
    ];
    let dependencies = [
        ("gh".to_string(), "1.0.0".to_string()),
        ("cli".to_string(), "aqua:cli/cli@^2.0.0".to_string()),
    ];

    link_global_bins(
        &Config::new(),
        &install_dir,
        &pkgs,
        &dependencies,
        &global_bin_dir,
        &HashSet::new(),
    )
    .expect("link the group's commands");

    assert!(!native_shim_is_installed(&global_bin_dir, "gh"));
    assert!(global_bin_dir.join("gh").exists());
}

#[test]
fn a_held_back_registry_tool_keeps_its_source() {
    let deps = vec![("jq".to_string(), "aqua:jqlang/jq@1.9.0-rc.1".to_string())];
    let pins = HashMap::from([("jq".to_string(), "1.9.0-rc.1".to_string())]);
    assert_eq!(
        update_selectors(&deps, GlobalUpdateMode::Latest, &pins),
        vec!["jq@aqua:jqlang/jq@1.9.0-rc.1"],
    );
}

#[test]
fn resolved_direct_versions_include_a_registry_tool() {
    let dir = TempDir::new().expect("temp dir");
    fs::write(
        dir.path().join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\n\
         importers:\n\
         \x20 .:\n\
         \x20   devDependencies:\n\
         \x20     jq:\n\
         \x20       specifier: aqua:jqlang/jq@^1.8.0\n\
         \x20       version: aqua:jqlang/jq@1.8.2\n",
    )
    .expect("write the lockfile");

    let versions = resolved_direct_versions(dir.path());

    assert_eq!(versions.get("jq"), Some(&Version::parse("1.8.2").expect("semver")));
}

#[test]
fn a_global_registry_tool_is_found_at_its_tools_dir_link() {
    let dependencies = [
        ("jq".to_string(), "aqua:jqlang/jq@^1.8.1".to_string()),
        ("lodash".to_string(), "^4.17.0".to_string()),
    ];

    let dirs = super::shims::registry_tool_dirs(&dependencies);

    assert_eq!(
        dirs,
        [
            std::path::Path::new("node_modules/.pnpm-tools/jq").to_path_buf(),
            std::path::Path::new("node_modules/jq").to_path_buf(),
        ],
    );
}

#[test]
fn auto_setup_requires_the_opt_in_without_the_recursion_guard() {
    struct Enabled;
    impl EnvVarOs for Enabled {
        fn var_os(name: &str) -> Option<OsString> {
            (name == "PNPM_AUTO_SETUP").then(|| OsString::from("1"))
        }
    }

    struct Guarded;
    impl EnvVarOs for Guarded {
        fn var_os(name: &str) -> Option<OsString> {
            match name {
                "PNPM_AUTO_SETUP" | "PNPM_AUTO_SETUP_ACTIVE" => Some(OsString::from("1")),
                _ => None,
            }
        }
    }

    struct Disabled;
    impl EnvVarOs for Disabled {
        fn var_os(_: &str) -> Option<OsString> {
            None
        }
    }

    assert!(bootstrap::auto_setup_enabled_with::<Enabled>());
    assert!(!bootstrap::auto_setup_enabled_with::<Guarded>());
    assert!(!bootstrap::auto_setup_enabled_with::<Disabled>());
}

#[test]
fn off_path_warning_is_emitted_when_auto_setup_is_disabled() {
    static EVENTS: std::sync::Mutex<Vec<LogEvent>> = std::sync::Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();

    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let bin_dir = Path::new("/tmp/pnpm-off-path-disabled/bin");
    let hint = r#"Run "pnpm setup" to create it automatically."#;
    handle_off_path_with::<RecordingReporter>(
        bin_dir,
        hint,
        Some(Path::new("/tmp/pnpm-off-path-disabled/home")),
        AutoSetup::Disabled,
        |_, _| panic!("setup must not run when automatic setup is disabled"),
    );

    let captured = EVENTS.lock().unwrap();
    let expected = format!(
        r#"The configured global bin directory "{}" is not in PATH. Add it to PATH. {hint} Set PNPM_AUTO_SETUP=1 to let pnpm run setup automatically."#,
        bin_dir.display(),
    );
    assert!(
        matches!(
            captured.as_slice(),
            [LogEvent::Global(GlobalLog { level: LogLevel::Warn, message })] if *message == expected
        ),
        "unexpected event sequence: {captured:?}",
    );
}

#[test]
fn off_path_warning_is_the_only_event_when_auto_setup_is_skipped() {
    static EVENTS: std::sync::Mutex<Vec<LogEvent>> = std::sync::Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();

    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let dir = tempfile::tempdir().expect("create temp directory");
    let pnpm_home = dir.path().join("pnpm-home");
    let bin_dir = pnpm_home.join("bin");
    fs::create_dir_all(&bin_dir).expect("create global bin directory");
    fs::write(bin_dir.join("pnpm"), "").expect("create global pnpm");
    let hint = r#"Run "pnpm setup" to create it automatically."#;

    handle_off_path_with::<RecordingReporter>(
        &bin_dir,
        hint,
        Some(&pnpm_home),
        AutoSetup::Enabled,
        bootstrap::setup_global_pnpm,
    );

    let captured = EVENTS.lock().unwrap();
    let expected = format!(
        r#"The configured global bin directory "{}" is not in PATH. Add it to PATH. {hint} Set PNPM_AUTO_SETUP=1 to let pnpm run setup automatically."#,
        bin_dir.display(),
    );
    assert!(
        matches!(
            captured.as_slice(),
            [LogEvent::Global(GlobalLog { level: LogLevel::Warn, message })] if *message == expected
        ),
        "unexpected event sequence: {captured:?}",
    );
}

#[test]
fn failed_auto_setup_warns_after_the_off_path_warning() {
    static EVENTS: std::sync::Mutex<Vec<LogEvent>> = std::sync::Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();

    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let bin_dir = Path::new("/tmp/pnpm-off-path-failing/bin");
    let hint = r#"Run "pnpm setup" to create it automatically."#;
    handle_off_path_with::<RecordingReporter>(
        bin_dir,
        hint,
        None,
        AutoSetup::Enabled,
        bootstrap::setup_global_pnpm,
    );

    let captured = EVENTS.lock().unwrap();
    let expected_off_path = format!(
        r#"The configured global bin directory "{}" is not in PATH. Add it to PATH. {hint} Set PNPM_AUTO_SETUP=1 to let pnpm run setup automatically."#,
        bin_dir.display(),
    );
    let expected_setup_failure =
        r#"Cannot run "pnpm setup" automatically because the pnpm home directory is unknown."#;
    assert!(
        matches!(
            captured.as_slice(),
            [
                LogEvent::Global(GlobalLog { level: LogLevel::Warn, message: first }),
                LogEvent::Global(GlobalLog { level: LogLevel::Warn, message: second }),
            ] if *first == expected_off_path && *second == expected_setup_failure
        ),
        "unexpected event sequence: {captured:?}",
    );
}

#[test]
fn custom_global_bin_dir_skips_auto_setup_with_warning() {
    static EVENTS: std::sync::Mutex<Vec<LogEvent>> = std::sync::Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();

    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let dir = tempfile::tempdir().expect("create temp directory");
    let pnpm_home = dir.path().join("pnpm-home");
    let bin_dir = dir.path().join("custom-bin");
    let hint = r#"Run "pnpm setup" to create it automatically."#;
    handle_off_path_with::<RecordingReporter>(
        &bin_dir,
        hint,
        Some(&pnpm_home),
        AutoSetup::Enabled,
        bootstrap::setup_global_pnpm,
    );

    let captured = EVENTS.lock().unwrap();
    let expected_off_path = format!(
        r#"The configured global bin directory "{}" is not in PATH. Add it to PATH. {hint} Set PNPM_AUTO_SETUP=1 to let pnpm run setup automatically."#,
        bin_dir.display(),
    );
    let expected_skip = format!(
        r#"Skipped automatic setup because the global bin directory "{}" is not the pnpm home bin directory "{}". Add the global bin directory to PATH manually."#,
        bin_dir.display(),
        pnpm_home.join("bin").display(),
    );
    assert!(
        matches!(
            captured.as_slice(),
            [
                LogEvent::Global(GlobalLog { level: LogLevel::Warn, message: first }),
                LogEvent::Global(GlobalLog { level: LogLevel::Warn, message: second }),
            ] if *first == expected_off_path && *second == expected_skip
        ),
        "unexpected event sequence: {captured:?}",
    );
}

#[cfg(unix)]
#[test]
fn symlinked_global_bin_dir_matches_the_pnpm_home_bin_dir() {
    static EVENTS: std::sync::Mutex<Vec<LogEvent>> = std::sync::Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();

    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let dir = tempfile::tempdir().expect("create temp directory");
    let real_home = dir.path().join("real-home");
    let bin_dir = real_home.join("bin");
    fs::create_dir_all(&bin_dir).expect("create real global bin directory");
    fs::write(bin_dir.join("pnpm"), "").expect("create global pnpm");
    let linked_home = dir.path().join("linked-home");
    std::os::unix::fs::symlink(&real_home, &linked_home).expect("link pnpm home");
    let hint = r#"Run "pnpm setup" to create it automatically."#;

    handle_off_path_with::<RecordingReporter>(
        &bin_dir,
        hint,
        Some(&linked_home),
        AutoSetup::Enabled,
        bootstrap::setup_global_pnpm,
    );

    let captured = EVENTS.lock().unwrap();
    let expected = format!(
        r#"The configured global bin directory "{}" is not in PATH. Add it to PATH. {hint} Set PNPM_AUTO_SETUP=1 to let pnpm run setup automatically."#,
        bin_dir.display(),
    );
    assert!(
        matches!(
            captured.as_slice(),
            [LogEvent::Global(GlobalLog { level: LogLevel::Warn, message })] if *message == expected
        ),
        "unexpected event sequence: {captured:?}",
    );
}
